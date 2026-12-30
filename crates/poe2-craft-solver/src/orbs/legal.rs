//! Pre-resolved currency cache and legal crafting action generator (`generate_legal_actions`).

use super::*;

// =========================================================================
// Pre-Resolved Prices & Inner-Ply Action Filter (Zero HashMap Lookups in Tree)
// =========================================================================

/// Flat pre-resolved currency / omen / essence / forgemark / bone / catalyst prices built ONCE
/// per call so legal-action enumeration performs zero `HashMap<String, f64>` lookups.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedPrices {
    pub cpd: f64,
    pub transmute_g: Option<f64>,
    pub transmute_p: Option<f64>,
    pub augment_g: Option<f64>,
    pub augment_p: Option<f64>,
    pub regal_g: Option<f64>,
    pub regal_p: Option<f64>,
    pub alchemy: Option<f64>,
    pub annul: Option<f64>,
    pub sin_annul: Option<f64>,
    pub dex_annul: Option<f64>,
    pub omen_light: Option<f64>,
    pub abyssal_echoes: Option<f64>,
    pub sin_exalt: Option<f64>,
    pub dex_exalt: Option<f64>,
    pub greater_exalt_omen: Option<f64>,
    pub greater_exalt: Option<f64>,
    pub perfect_exalt: Option<f64>,
    pub catalyse_omen: Option<f64>,
    pub catalysts: [Option<f64>; 13],
    pub sin_cryst: Option<f64>,
    pub dex_cryst: Option<f64>,
    pub astrid: Option<f64>,
    pub fm1: Option<f64>,
    pub fm35: Option<f64>,
    pub fm50: Option<f64>,
    pub bloodvial: Option<f64>,
    pub sevira: Option<f64>,
    pub upgrade_fm: Option<f64>,
    pub sin_necro: Option<f64>,
    pub dex_necro: Option<f64>,
    pub bone_pres: Option<f64>,
    pub bone_anc: Option<f64>,
    pub bone_gnawed: Option<f64>,
    pub lord_omens: [Option<f64>; 3],
    pub void_flux: Option<f64>,
    pub blazing_flux: Option<f64>,
    pub chilling_flux: Option<f64>,
    pub crackling_flux: Option<f64>,
    pub chaos: Option<f64>,
    pub greater_chaos: Option<f64>,
    pub perfect_chaos: Option<f64>,
    pub whittling: Option<f64>,
    pub sin_erasure: Option<f64>,
    pub dex_erasure: Option<f64>,
    pub fracture: Option<f64>,
    /// Indexed 1:1 with `caps.essences`.
    pub essences: Vec<Option<f64>>,
    /// Indexed 1:1 with `caps.cycle_essences[side]`.
    pub cycle_essences: [Vec<Option<f64>>; 2],
}

impl ResolvedPrices {
    pub(crate) fn resolve(meta: &ItemMeta, pr: &SolverPrices, caps: &SlotCapabilities) -> Self {
        let cat = slot_category(meta.slot_id);
        let (fm35_nm, fm50_nm, bv_nm, _) = slot_forgemark_names_for_meta(meta);
        let fm1_nm = slot_scarlet_fm_name(meta.slot_id);
        let (_, upg_aliases) = slot_upgrade_fm_names(meta.slot_id);
        let (pres_nm, anc_nm, gn_nm) = slot_bone_names(meta.slot_id);

        let mut catalysts = [None; 13];
        if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET) {
            for (ci, &(_, cat_name)) in CATALYST_SPECS.iter().enumerate() {
                if ci < catalysts.len() {
                    catalysts[ci] = pr.price_chaos(cat_name);
                }
            }
        }
        let mut lord_omens = [None; 3];
        if matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY) {
            for (li, &(omen_nm, _)) in ABYSSAL_LORD_OMENS.iter().enumerate() {
                if li < lord_omens.len() {
                    lord_omens[li] = pr.price_chaos(omen_nm);
                }
            }
        }
        let essences: Vec<Option<f64>> = caps
            .essences
            .iter()
            .map(|e| pr.price_chaos(&e.name))
            .collect();
        let cycle_essences = [
            caps.cycle_essences[0]
                .iter()
                .map(|e| pr.price_chaos(&e.name))
                .collect(),
            caps.cycle_essences[1]
                .iter()
                .map(|e| pr.price_chaos(&e.name))
                .collect(),
        ];

        Self {
            cpd: pr.effective_cpd(),
            transmute_g: pr.price_chaos("Greater Orb of Transmutation"),
            transmute_p: pr.price_chaos("Perfect Orb of Transmutation"),
            augment_g: pr.price_chaos("Greater Orb of Augmentation"),
            augment_p: pr.price_chaos("Perfect Orb of Augmentation"),
            regal_g: pr.price_chaos("Greater Regal Orb"),
            regal_p: pr.price_chaos("Perfect Regal Orb"),
            alchemy: pr.price_chaos("Orb of Alchemy"),
            annul: pr.price_chaos("Orb of Annulment"),
            sin_annul: pr.price_chaos("Omen of Sinistral Annulment"),
            dex_annul: pr.price_chaos("Omen of Dextral Annulment"),
            omen_light: pr.price_chaos("Omen of Light"),
            abyssal_echoes: pr.price_chaos("Omen of Abyssal Echoes"),
            sin_exalt: pr.price_chaos("Omen of Sinistral Exaltation"),
            dex_exalt: pr.price_chaos("Omen of Dextral Exaltation"),
            greater_exalt_omen: pr.price_chaos("Omen of Greater Exaltation"),
            greater_exalt: pr.price_chaos("Greater Exalted Orb"),
            perfect_exalt: pr.price_chaos("Perfect Exalted Orb"),
            catalyse_omen: pr.price_chaos("Omen of Catalysing Exaltation"),
            catalysts,
            sin_cryst: pr.price_chaos("Omen of Sinistral Crystallisation"),
            dex_cryst: pr.price_chaos("Omen of Dextral Crystallisation"),
            astrid: pr.price_chaos("Astrid's Creativity"),
            fm1: if fm1_nm.is_empty() { None } else { pr.price_chaos(fm1_nm) },
            fm35: if fm35_nm.is_empty() { None } else { pr.price_chaos(fm35_nm) },
            fm50: if fm50_nm.is_empty() { None } else { pr.price_chaos(fm50_nm) },
            bloodvial: if bv_nm.is_empty() { None } else { pr.price_chaos(bv_nm) },
            sevira: if meta.slot_id == SLOT_AMULET {
                pr.price_chaos("Bloodvial of Sevira")
            } else {
                None
            },
            upgrade_fm: if meta.ilvl <= 35 && cat != CAT_JEWEL {
                pr.price_chaos_any(upg_aliases)
            } else {
                None
            },
            sin_necro: pr.price_chaos("Omen of Sinistral Necromancy"),
            dex_necro: pr.price_chaos("Omen of Dextral Necromancy"),
            bone_pres: if pres_nm.is_empty() { None } else { pr.price_chaos(pres_nm) },
            bone_anc: if anc_nm.is_empty() { None } else { pr.price_chaos(anc_nm) },
            bone_gnawed: if gn_nm.is_empty() { None } else { pr.price_chaos(gn_nm) },
            lord_omens,
            void_flux: pr.price_chaos("Void Flux"),
            blazing_flux: pr.price_chaos("Blazing Flux"),
            chilling_flux: pr.price_chaos("Chilling Flux"),
            crackling_flux: pr.price_chaos("Crackling Flux"),
            chaos: pr.price_chaos("Chaos Orb"),
            greater_chaos: pr.price_chaos("Greater Chaos Orb"),
            perfect_chaos: pr.price_chaos("Perfect Chaos Orb"),
            whittling: pr.price_chaos("Omen of Whittling"),
            sin_erasure: pr.price_chaos("Omen of Sinistral Erasure"),
            dex_erasure: pr.price_chaos("Omen of Dextral Erasure"),
            fracture: pr.price_chaos("Fracturing Orb"),
            essences,
            cycle_essences,
        }
    }
}

/// Action emission filter avoiding root-only / strictly pruned action generation at inner plies.
#[derive(Copy, Clone, Debug)]
pub(crate) struct ActionEmitFilter {
    pub inner_ply: bool,
    pub depth: u8,
    pub cur_eval: f64,
    pub allow_inner_hide_2x_side: Option<u8>,
    pub inner_rare_essence_mask: u128,
    pub inner_greater_essence_mask: u128,
}

impl ActionEmitFilter {
    #[inline]
    pub(crate) const fn root() -> Self {
        Self {
            inner_ply: false,
            depth: 0,
            cur_eval: 0.0,
            allow_inner_hide_2x_side: None,
            inner_rare_essence_mask: u128::MAX,
            inner_greater_essence_mask: u128::MAX,
        }
    }
}

// =========================================================================
// Unified Composable Legal-Action Generator
// =========================================================================

pub fn generate_legal_actions(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: Option<&ModPools>,
    out: &mut Vec<Action>,
) {
    let caps = resolve_caps(meta, pools);
    let rpr = ResolvedPrices::resolve(meta, pr, &caps);
    generate_legal_actions_resolved(st, meta, &rpr, pools, &caps, ActionEmitFilter::root(), out);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_legal_actions_resolved(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    filter: ActionEmitFilter,
    out: &mut Vec<Action>,
) {
    out.clear();
    let mut stop_act = Action::stop();
    if let Some((cat_name, missing_q, _)) = crate::state::jewellery_catalyst_finish_step(st, meta)
        && let Some(cat_idx) = CATALYST_SPECS.iter().position(|&(_, nm)| nm == cat_name)
        && let Some(unit_c) = rpr.catalysts[cat_idx]
    {
        stop_act.cost_d = (missing_q as f64) * unit_c / rpr.cpd;
    }
    out.push(stop_act);
    if meta.corrupted || st.is_unique() || meta.is_unique_item {
        return;
    }

    let cpd = rpr.cpd;

    if st.is_normal() {
        emit_normal_actions(meta, rpr, filter, cpd, out);
    } else if st.is_magic() {
        emit_magic_actions(st, meta, rpr, caps, filter, cpd, out);
    } else {
        let flg = st.flags_union();
        let has_veiled = (flg & FLG_VEILED) != 0;
        let has_fm_veiled = (flg & FLG_FM_VEILED) != 0;
        let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
        let has_desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;

        if has_veiled {
            out.push(Action { kind: ACT_UNVEIL_NO_ECHO, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
            if let Some(echoes_c) = rpr.abyssal_echoes {
                out.push(Action { kind: ACT_UNVEIL_ECHO, grade_perfect: false, target_idx: -1, cost_d: echoes_c / cpd });
            }
            // Strict dominance: NEVER emit `Omen of Light + Annul` on an unrevealed veiled
            // Desecrated modifier. Unveiling at the Well of Souls is free (0c) and gives 3 looks
            // first; if all 3 miss, `Omen of Light + Annul` remains legal on the revealed
            // Desecrated modifier afterwards for the exact same cost.
        } else if filter.inner_ply && has_fm_veiled {
            // Fix FLG_FM_VEILED horizon mirage directly at emission time: while holding an
            // unrevealed paid Forgemark/Bloodmark veil at an inner ply, ONLY emit RevealForgemarks
            // and non-destructive Forgemark/Bloodvial stacking (skip Exalt/Essence/Chaos/Annul/etc.).
            out.push(Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
            if !fractured {
                emit_forgemarks(st, meta, rpr, pools, caps, filter, cpd, out);
            }
        } else {
            if has_fm_veiled {
                out.push(Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
            }

            let (open_p, open_s) = st.open_ps_for(meta);
            let exalt_start = out.len();
            emit_exalt_side(st, meta, rpr, pools, 0, open_p, open_s, has_fm_veiled, filter, cpd, out);
            emit_exalt_side(st, meta, rpr, pools, 1, open_s, open_p, has_fm_veiled, filter, cpd, out);
            if filter.inner_ply && out.len() > exalt_start {
                let has_greater_exalt = out[exalt_start..].iter().any(|a| {
                    !a.grade_perfect
                        && matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S | ACT_EXALT_P2 | ACT_EXALT_S2)
                });
                if has_greater_exalt {
                    let cap_c = (filter.cur_eval * 0.25).max(1.2);
                    let mut w = exalt_start;
                    for r in exalt_start..out.len() {
                        let a = out[r];
                        let drop_perf = a.grade_perfect
                            && matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S | ACT_EXALT_P2 | ACT_EXALT_S2)
                            && a.cost_d > cap_c;
                        if !drop_perf {
                            out[w] = a;
                            w += 1;
                        }
                    }
                    out.truncate(w);
                }
            }
            emit_rare_essences(
                st,
                meta,
                rpr,
                caps,
                open_p,
                open_s,
                fractured,
                filter,
                cpd,
                out,
            );
            if !has_fm_veiled {
                emit_socket_astrid(st, meta, rpr, caps, open_p, open_s, fractured, cpd, out);
            }
            if !fractured {
                emit_forgemarks(st, meta, rpr, pools, caps, filter, cpd, out);
            }
            if !has_desecrated {
                emit_desecration(st, meta, rpr, pools, caps, open_p, open_s, filter, cpd, out);
            }
            if !has_fm_veiled {
                emit_essence_desec_cycle(st, meta, rpr, pools, caps, cpd, out);
                if !(filter.inner_ply && filter.depth >= 3) {
                    emit_res_fluxes(st, meta, rpr, filter, cpd, out);
                }
            }
            if !(filter.inner_ply && st.len >= 3) {
                emit_chaos_and_omens(st, meta, rpr, fractured, has_fm_veiled, filter, cpd, out);
            }
            if !(filter.inner_ply && filter.depth >= 3) {
                emit_annul_and_omens(st, rpr, has_fm_veiled, filter, cpd, out);
            }
            if !filter.inner_ply {
                emit_fracture(st, meta, rpr, fractured, cpd, out);
            }
        }
    }

    // Hard invariant: NO paid currency move may ever be emitted with missing/zero/non-finite cost.
    out.retain(|a| {
        matches!(a.kind, ACT_STOP | ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_FM)
            || (a.cost_d.is_finite() && a.cost_d > 0.0)
    });
}

fn emit_normal_actions(
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if meta.ilvl >= 44
        && let Some(c) = rpr.transmute_g
    {
        out.push(Action { kind: ACT_TRANSMUTE, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
    if meta.ilvl >= 70
        && let Some(c) = rpr.transmute_p
    {
        out.push(Action { kind: ACT_TRANSMUTE, grade_perfect: true, target_idx: -1, cost_d: c / cpd });
    }
    if !filter.inner_ply
        && let Some(c) = rpr.alchemy
    {
        out.push(Action { kind: ACT_ALCHEMY, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
}

fn emit_magic_actions(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    caps: &SlotCapabilities,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let flg = st.flags_union();
    let has_fm_veiled = (flg & FLG_FM_VEILED) != 0;
    let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
    if has_fm_veiled {
        out.push(Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
        if filter.inner_ply {
            return;
        }
    }

    // Verified live PoE2 1.0: Greater Essences (Magic -> Rare) stamp `FLG_CRAFTED` and consume the crafted cap.
    let crafted_cap = st.eff_crafted_mod_cap(meta);
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    if crafted_cnt < crafted_cap {
        for (idx, ge) in caps.essences.iter().enumerate() {
            if !ge.is_greater || idx > i8::MAX as usize {
                continue;
            }
            if filter.inner_ply
                && filter.inner_greater_essence_mask != u128::MAX
                && (idx >= 128 || (filter.inner_greater_essence_mask & (1u128 << idx)) == 0)
            {
                continue;
            }
            let Some(ge_c) = rpr.essences.get(idx).copied().flatten() else {
                continue;
            };
            let has_fam = (0..(st.len as usize)).any(|i| {
                mod_side(st.mods[i]) == ge.side && mod_fams_collide(mod_fam(st.mods[i]), ge.fam)
            });
            if !has_fam {
                out.push(Action { kind: ACT_G_ESSENCE, grade_perfect: false, target_idx: idx as i8, cost_d: ge_c / cpd });
            }
        }
    }
    let (p_cnt, s_cnt) = st.count_ps();
    if (p_cnt + s_cnt) < 2 && (p_cnt < 1 || s_cnt < 1) {
        if meta.ilvl >= 44
            && let Some(c) = rpr.augment_g
        {
            out.push(Action { kind: ACT_AUGMENT, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
        }
        if meta.ilvl >= 70
            && let Some(c) = rpr.augment_p
        {
            out.push(Action { kind: ACT_AUGMENT, grade_perfect: true, target_idx: -1, cost_d: c / cpd });
        }
    }
    if meta.ilvl >= 35
        && let Some(c) = rpr.regal_g
    {
        out.push(Action { kind: ACT_REGAL, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
    if meta.ilvl >= 50
        && let Some(c) = rpr.regal_p
    {
        out.push(Action { kind: ACT_REGAL, grade_perfect: true, target_idx: -1, cost_d: c / cpd });
    }
    // Patch 0.5/1.0: Orb of Alchemy upgrades Normal OR Magic items to a 4-mod Rare (wiping
    // unfractured Magic mods while keeping Fractured mods).
    if !filter.inner_ply
        && !has_fm_veiled
        && let Some(c) = rpr.alchemy
    {
        out.push(Action { kind: ACT_ALCHEMY, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
    // Single-target 1x Forgemarks on unfractured Magic items (1-2 mods), matching PoE2 1.0 rules
    // (`moves/forgemark.rs`: Base i<=64, Greater i>=35 or Jewel, Perfect i>=50; no Bloodvials/2x).
    if !fractured && !has_fm_veiled && st.len > 0 {
        let cat = slot_category(meta.slot_id);
        let (fm35_nm, fm50_nm, _, _) = slot_forgemark_names_for_meta(meta);
        let has_i50 = cat != CAT_JEWEL && !fm50_nm.is_empty() && fm50_nm != fm35_nm;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) != 0 {
                continue;
            }
            let (k1, k35, k50) = if mod_side(m) == 0 {
                (ACT_HIDE_1, ACT_HIDE_35, ACT_HIDE_50)
            } else {
                (ACT_HIDE_S_1, ACT_HIDE_S_35, ACT_HIDE_S_50)
            };
            let tidx = i as i8;
            if cat != CAT_JEWEL
                && meta.ilvl <= 64
                && let Some(c1) = rpr.fm1
            {
                out.push(Action { kind: k1, grade_perfect: false, target_idx: tidx, cost_d: c1 / cpd });
            }
            if (cat == CAT_JEWEL || meta.ilvl >= 35)
                && let Some(c35) = rpr.fm35
            {
                out.push(Action { kind: k35, grade_perfect: false, target_idx: tidx, cost_d: c35 / cpd });
            }
            if has_i50
                && meta.ilvl >= 50
                && !filter.inner_ply
                && let Some(c50) = rpr.fm50
            {
                out.push(Action { kind: k50, grade_perfect: false, target_idx: tidx, cost_d: c50 / cpd });
            }
        }
    }
    if let Some(an_c) = rpr.annul {
        let (_, unfrac_any, _) =
            select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Any));
        if unfrac_any == 1 {
            if !(filter.inner_ply && filter.depth >= 3) {
                // 1-mod Magic item: plain Orb of Annulment 100% targets the sole mod without wasting an Omen!
                out.push(Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: an_c / cpd });
            }
        } else if !filter.inner_ply && unfrac_any >= 2 {
            for &(side_f, act_kind, om_opt) in &[
                (SideFilter::Prefix, ACT_ANNUL_P, rpr.sin_annul),
                (SideFilter::Suffix, ACT_ANNUL_S, rpr.dex_annul),
            ] {
                let (_, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
                if cnt > 0
                    && let Some(om_c) = om_opt
                {
                    out.push(Action { kind: act_kind, grade_perfect: false, target_idx: -1, cost_d: (om_c + an_c) / cpd });
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_exalt_side(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    side: u8,
    open_same: u8,
    open_other: u8,
    has_fm_veiled: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if open_same == 0 {
        return;
    }
    let (side_omen_opt, act1, act2, act_cat) = if side == 0 {
        (rpr.sin_exalt, ACT_EXALT_P, ACT_EXALT_P2, ACT_CATALYSE_P)
    } else {
        (rpr.dex_exalt, ACT_EXALT_S, ACT_EXALT_S2, ACT_CATALYSE_S)
    };
    let Some(side_c) = (if open_other > 0 { side_omen_opt } else { Some(0.0) }) else {
        return;
    };
    let g_ex_c = rpr.greater_exalt;
    let p_ex_c = rpr.perfect_exalt;

    if open_same >= 2
        && let Some(go) = rpr.greater_exalt_omen
    {
        if meta.ilvl >= 35
            && let Some(ge) = g_ex_c
        {
            out.push(Action { kind: act2, grade_perfect: false, target_idx: -1, cost_d: (side_c + go + ge) / cpd });
        }
        if meta.ilvl >= 50
            && let Some(pe) = p_ex_c
        {
            out.push(Action { kind: act2, grade_perfect: true, target_idx: -1, cost_d: (side_c + go + pe) / cpd });
        }
    }
    if !(filter.inner_ply && open_same >= 2) {
        if meta.ilvl >= 35
            && let Some(ge) = g_ex_c
        {
            out.push(Action { kind: act1, grade_perfect: false, target_idx: -1, cost_d: (side_c + ge) / cpd });
        }
        if meta.ilvl >= 50
            && let Some(pe) = p_ex_c
        {
            out.push(Action { kind: act1, grade_perfect: true, target_idx: -1, cost_d: (side_c + pe) / cpd });
        }
    }
    if !filter.inner_ply
        && meta.ilvl >= 35
        && matches!(meta.slot_id, SLOT_RING | SLOT_AMULET)
        && !has_fm_veiled
        && let (Some(co), Some(p)) = (rpr.catalyse_omen, pools)
    {
        let blk = if side == 0 {
            st.prefix_blocked_mask_for(meta.slot_id)
        } else {
            st.suffix_blocked_mask()
        };
        for (ci, &(bit, _)) in CATALYST_SPECS.iter().enumerate() {
            let Some(cat_unit) = rpr.catalysts.get(ci).copied().flatten() else {
                continue;
            };
            if let Some(ge) = g_ex_c
                && p.has_catalyst_target(side, 35, blk, bit)
            {
                out.push(Action {
                    kind: act_cat,
                    grade_perfect: false,
                    target_idx: ci as i8,
                    cost_d: (side_c + co + 20.0 * cat_unit + ge) / cpd,
                });
            }
            if meta.ilvl >= 50
                && let Some(pe) = p_ex_c
                && p.has_catalyst_target(side, 50, blk, bit)
            {
                out.push(Action {
                    kind: act_cat,
                    grade_perfect: true,
                    target_idx: ci as i8,
                    cost_d: (side_c + co + 20.0 * cat_unit + pe) / cpd,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_rare_essences(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    caps: &SlotCapabilities,
    open_p: u8,
    open_s: u8,
    fractured: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let crafted_cap = st.eff_crafted_mod_cap(meta);
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    if crafted_cnt >= crafted_cap || caps.essences.is_empty() {
        return;
    }
    let (_, unfrac_p, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Prefix));
    let (_, unfrac_s, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Suffix));
    let sin_c = rpr.sin_cryst;
    let dex_c = rpr.dex_cryst;

    for (idx, ess) in caps.essences.iter().enumerate() {
        if !ess.is_perfect || idx > i8::MAX as usize {
            continue;
        }
        // Live-verified PoE2 1.0: `Essence of the Breach` fractures its own modifier and is
        // STRICTLY BLOCKED on already-fractured items (`fractured == true`), while remaining
        // LEGAL on unfractured items holding an unrevealed Forgemark/Bloodmark (`FLG_FM_VEILED`,
        // not fractured until Reveal; sits in `AnyUnfrac` removal pool unless protected by
        // opposite-side Crystallisation).
        if ess.name.eq_ignore_ascii_case("Essence of the Breach") && fractured {
            continue;
        }
        if filter.inner_ply
            && filter.inner_rare_essence_mask != u128::MAX
            && (idx >= 128 || (filter.inner_rare_essence_mask & (1u128 << idx)) == 0)
        {
            continue;
        }
        let Some(ess_c) = rpr.essences.get(idx).copied().flatten() else {
            continue;
        };
        let already_has = (0..(st.len as usize)).any(|i| {
            mod_side(st.mods[i]) == ess.side && mod_fams_collide(mod_fam(st.mods[i]), ess.fam)
        });
        if already_has {
            continue;
        }
        let (unfrac_same, unfrac_other, open_same, same_cryst_opt, cross_cryst_opt, cross_act) =
            if ess.side == 0 {
                (unfrac_p, unfrac_s, open_p, sin_c, dex_c, ACT_ESSENCE_RARE_CROSS_S)
            } else {
                (unfrac_s, unfrac_p, open_s, dex_c, sin_c, ACT_ESSENCE_RARE_CROSS_P)
            };

        // 1. Same-side replacement (removes 1 random unfractured mod on `ess.side`)
        if unfrac_same > 0 {
            let need_omen = open_same > 0 && unfrac_other > 0;
            if need_omen {
                if let Some(omen_c) = same_cryst_opt {
                    out.push(Action {
                        kind: ACT_ESSENCE_RARE,
                        grade_perfect: true,
                        target_idx: idx as i8,
                        cost_d: (ess_c + omen_c) / cpd,
                    });
                }
            } else {
                out.push(Action {
                    kind: ACT_ESSENCE_RARE,
                    grade_perfect: false,
                    target_idx: idx as i8,
                    cost_d: ess_c / cpd,
                });
            }
        }

        // 2. Cross-side Crystallisation (when `open_same > 0 && unfrac_other > 0`):
        if open_same > 0 && unfrac_other > 0 {
            let need_cross_omen = unfrac_same > 0;
            if need_cross_omen {
                if let Some(omen_c) = cross_cryst_opt {
                    out.push(Action {
                        kind: cross_act,
                        grade_perfect: true,
                        target_idx: idx as i8,
                        cost_d: (ess_c + omen_c) / cpd,
                    });
                }
            } else {
                out.push(Action {
                    kind: cross_act,
                    grade_perfect: false,
                    target_idx: idx as i8,
                    cost_d: ess_c / cpd,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_socket_astrid(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    caps: &SlotCapabilities,
    open_p: u8,
    open_s: u8,
    fractured: bool,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if meta.corrupted
        || meta.sockets < 2
        || st.eff_astrids_rune_sockets(meta) > 0
        || st.eff_crafted_mod_cap(meta) != 1
        || caps.essences.is_empty()
    {
        return;
    }
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    if crafted_cnt != 1 {
        return;
    }
    let Some(astrid_c) = rpr.astrid else {
        return;
    };
    let mut unfrac_non_crafted_p = 0u8;
    let mut unfrac_non_crafted_s = 0u8;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & (FLG_FRAC | FLG_CRAFTED)) == 0 {
            if mod_side(m) == 0 {
                unfrac_non_crafted_p += 1;
            } else {
                unfrac_non_crafted_s += 1;
            }
        }
    }
    // Only emit when at least one legal, priced, non-colliding 2nd Perfect Essence / Alloy can
    // be applied WITHOUT deleting the existing Crafted mod.
    let has_second_essence = caps.essences.iter().enumerate().any(|(idx, ess)| {
        if !ess.is_perfect || rpr.essences.get(idx).copied().flatten().is_none() {
            return false;
        }
        if ess.name.eq_ignore_ascii_case("Essence of the Breach") && fractured {
            return false;
        }
        let already_has = (0..(st.len as usize)).any(|i| {
            mod_side(st.mods[i]) == ess.side && mod_fams_collide(mod_fam(st.mods[i]), ess.fam)
        });
        if already_has {
            return false;
        }
        let (unfrac_non_crafted_same, unfrac_non_crafted_other, open_same) = if ess.side == 0 {
            (unfrac_non_crafted_p, unfrac_non_crafted_s, open_p)
        } else {
            (unfrac_non_crafted_s, unfrac_non_crafted_p, open_s)
        };
        unfrac_non_crafted_same > 0 || (open_same > 0 && unfrac_non_crafted_other > 0)
    });
    if has_second_essence {
        out.push(Action {
            kind: ACT_SOCKET_ASTRID,
            grade_perfect: false,
            target_idx: -1,
            cost_d: astrid_c / cpd,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_forgemarks(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let cat = slot_category(meta.slot_id);
    let (fm35_nm, fm50_nm, bv_nm, _) = slot_forgemark_names_for_meta(meta);
    let has_i50 = cat != CAT_JEWEL && !fm50_nm.is_empty() && fm50_nm != fm35_nm;
    let bv_min_ilvl = if cat == CAT_JEWEL {
        caps.bloodmark_min_ilvl.min(1)
    } else if caps.bloodmark_min_ilvl > 0 {
        caps.bloodmark_min_ilvl
    } else {
        65
    };
    let has_bv_slot = caps.bloodmark_count > 0 && meta.ilvl >= bv_min_ilvl && !bv_nm.is_empty();
    let sevira_min_ilvl = if caps.sevira_bloodmark_min_ilvl > 0 { caps.sevira_bloodmark_min_ilvl } else { 65 };
    let has_amulet_sevira = meta.slot_id == SLOT_AMULET && caps.sevira_bloodmark_count > 0 && meta.ilvl >= sevira_min_ilvl;

    // Stack-allocated Forgemark candidate buffers (`st.len <= 6`, zero heap allocations per node!).
    // Tuple order: `(is_weak: u8, dead_prio_or_neg_tier: i16, val: u16, neg_tier: i16, idx: i8)`.
    type ForgemarkCand = (u8, i16, u16, i16, i8);
    const EMPTY_CAND: ForgemarkCand = (u8::MAX, i16::MAX, u16::MAX, i16::MAX, -1);
    let mut side_cands = [[EMPTY_CAND; 6]; 2];
    let mut side_cands_len = [0usize; 2];
    let mut t3_cands = [[EMPTY_CAND; 6]; 2];
    let mut t3_cands_len = [0usize; 2];
    let mut non_chase_all = [[EMPTY_CAND; 6]; 2];
    let mut non_chase_len = [0usize; 2];
    let mut bv_t2_fallback = [EMPTY_CAND; 6];
    let mut bv_t2_len = 0usize;
    let mut side_has_crafted_or_desec = [false; 2];
    let mut has_bv_veil = false;
    let mut has_any_fm_veil = false;

    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let mf = mod_flags(m);
        let mfam = mod_fam(m);
        let s = (mod_side(m) as usize).min(1);
        if (mf & (FLG_CRAFTED | FLG_DESEC)) != 0 {
            side_has_crafted_or_desec[s] = true;
        }
        if (mf & FLG_FM_VEILED) != 0 {
            has_any_fm_veil = true;
        }
        if mfam == FAM_ELDRA_VEIL || mfam == FAM_SEVIRA_VEIL {
            has_bv_veil = true;
        }
        if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) != 0 {
            continue;
        }
        if meta.is_good_mod(m) {
            let mt = mod_tier(m);
            if !is_chase_family(mfam) && !((mf & FLG_CRAFTED) != 0 && mod_ilvl(m) <= 1) {
                if mt >= 4 {
                    let cand = (1u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    if side_cands_len[s] < 6 {
                        side_cands[s][side_cands_len[s]] = cand;
                        side_cands_len[s] += 1;
                    }
                    if non_chase_len[s] < 6 {
                        non_chase_all[s][non_chase_len[s]] = cand;
                        non_chase_len[s] += 1;
                    }
                } else if mt == 3 {
                    let cand = (2u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    if t3_cands_len[s] < 6 {
                        t3_cands[s][t3_cands_len[s]] = cand;
                        t3_cands_len[s] += 1;
                    }
                    if non_chase_len[s] < 6 {
                        non_chase_all[s][non_chase_len[s]] = cand;
                        non_chase_len[s] += 1;
                    }
                } else if mt == 2 {
                    let cand = (3u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    if non_chase_len[s] < 6 {
                        non_chase_all[s][non_chase_len[s]] = cand;
                        non_chase_len[s] += 1;
                    }
                    if s == 1 && bv_t2_len < 6 {
                        bv_t2_fallback[bv_t2_len] = cand;
                        bv_t2_len += 1;
                    }
                } else if non_chase_len[s] < 6 {
                    non_chase_all[s][non_chase_len[s]] =
                        (4u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    non_chase_len[s] += 1;
                }
            }
            continue;
        }
        let is_pure_dead = mfam == FAM_DEAD_P || mfam == FAM_DEAD_S;
        let strip_frac = !(FLG_FRAC as u64);
        let is_root_dead = is_pure_dead
            && meta
                .root_mod_fam_hashes
                .iter()
                .any(|&(rt, _)| rt != 0 && (rt & strip_frac) == (m & strip_frac));
        let cand = (
            0u8,
            mod_dead_priority(m, meta.slot_id) as i16,
            if is_pure_dead {
                u16::from(!is_root_dead)
            } else {
                mod_val(m)
            },
            if is_pure_dead { 0i16 } else { -(mod_tier(m) as i16) },
            i as i8,
        );
        if side_cands_len[s] < 6 {
            side_cands[s][side_cands_len[s]] = cand;
            side_cands_len[s] += 1;
        }
        if non_chase_len[s] < 6 {
            non_chase_all[s][non_chase_len[s]] = cand;
            non_chase_len[s] += 1;
        }
    }
    let mut dead_idx = [-1i8; 2];
    for s in 0..2 {
        side_cands[s][..side_cands_len[s]].sort_unstable();
        non_chase_all[s][..non_chase_len[s]].sort_unstable();
        if side_cands_len[s] > 0 {
            dead_idx[s] = side_cands[s][0].4;
        } else if t3_cands_len[s] > 0 {
            t3_cands[s][..t3_cands_len[s]].sort_unstable();
            dead_idx[s] = t3_cands[s][0].4;
        }
    }
    let bv_target_idx = if dead_idx[1] >= 0 {
        dead_idx[1]
    } else if bv_t2_len >= 2 || (!filter.inner_ply && bv_t2_len >= 1) {
        bv_t2_fallback[..bv_t2_len].sort_unstable();
        bv_t2_fallback[0].4
    } else if !filter.inner_ply && non_chase_len[1] > 0 {
        non_chase_all[1][0].4
    } else if !filter.inner_ply {
        (0..(st.len as usize))
            .find(|&i| {
                let m = st.mods[i];
                mod_side(m) == 1 && (mod_flags(m) & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0
            })
            .map_or(-1, |i| i as i8)
    } else {
        -1
    };

    let (max_p, max_s) = meta.max_ps();
    let side_acts = [
        (0usize, max_p as usize, ACT_HIDE_1, ACT_HIDE_35, ACT_HIDE_50, ACT_HIDE_2X_P),
        (1usize, max_s as usize, ACT_HIDE_S_1, ACT_HIDE_S_35, ACT_HIDE_S_50, ACT_HIDE_2X_S),
    ];
    for &(s, max_side, k1, k35, k50, k2x) in &side_acts {
        let cycle_setup_ok = !has_any_fm_veil
            && !caps.cycle_essences[s].is_empty()
            && !side_has_crafted_or_desec[1 - s]
            && max_side >= 2
            && non_chase_len[s] == max_side;
        // On 2-slot sides (e.g. Lament Amulet Prefix `2P`), 1 Forgemark already sets up the Cycle.
        let tidx = if dead_idx[s] >= 0 {
            dead_idx[s]
        } else if cycle_setup_ok && max_side == 2 {
            non_chase_all[s][0].4
        } else {
            -1
        };
        if tidx < 0 && !cycle_setup_ok {
            continue;
        }
        if tidx >= 0
            && meta.ilvl <= 64
            && let Some(c1) = rpr.fm1
        {
            out.push(Action { kind: k1, grade_perfect: false, target_idx: tidx, cost_d: c1 / cpd });
        }
        let allow_2x = !filter.inner_ply || filter.allow_inner_hide_2x_side == Some(s as u8);
        let dead_only_cnt = side_cands[s][..side_cands_len[s]]
            .iter()
            .filter(|c| c.0 == 0)
            .count();
        let mut pairs: [(i8, i8); 3] = [(-1, -1); 3];
        let mut pair_cnt = 0usize;
        if allow_2x {
            if !has_any_fm_veil && dead_only_cnt >= 2 {
                // When 2+ genuinely dead mods (`!is_good_mod`) already exist on this side,
                // ALWAYS target the 2 worst dead mods — NEVER veil a good mod (e.g. +38% Ele Res
                // or +29 Int) while leaving a dead mod behind, and keep dead-vs-good Exalt
                // branches strictly monotonic!
                let (a, b) = (side_cands[s][0].4, side_cands[s][1].4);
                pairs[0] = (a.min(b), a.max(b));
                pair_cnt = 1;
            } else if cycle_setup_ok && max_side >= 3 {
                let m0 = non_chase_all[s][0].4;
                let m1 = non_chase_all[s][1].4;
                let m2 = non_chase_all[s][2].4;
                for (a, b) in [(m0, m1), (m0, m2), (m1, m2)] {
                    let norm = (a.min(b), a.max(b));
                    if !pairs[..pair_cnt].contains(&norm) {
                        pairs[pair_cnt] = norm;
                        pair_cnt += 1;
                    }
                }
            } else if !has_any_fm_veil && side_cands_len[s] >= 2 {
                let (a, b) = (side_cands[s][0].4, side_cands[s][1].4);
                pairs[0] = (a.min(b), a.max(b));
                pair_cnt = 1;
            }
        }

        if (cat == CAT_JEWEL || meta.ilvl >= 35)
            && let Some(c35) = rpr.fm35
        {
            if tidx >= 0 {
                out.push(Action { kind: k35, grade_perfect: false, target_idx: tidx, cost_d: c35 / cpd });
            }
            for &(idx1, idx2) in &pairs[..pair_cnt] {
                out.push(Action {
                    kind: k2x,
                    grade_perfect: false,
                    target_idx: (idx1 << 3) | idx2,
                    cost_d: (2.0 * c35) / cpd,
                });
            }
        }
        if has_i50
            && meta.ilvl >= 50
            && let Some(c50) = rpr.fm50
        {
            if tidx >= 0 && !filter.inner_ply {
                out.push(Action { kind: k50, grade_perfect: false, target_idx: tidx, cost_d: c50 / cpd });
            }
            for &(idx1, idx2) in &pairs[..pair_cnt] {
                out.push(Action {
                    kind: k2x,
                    grade_perfect: true,
                    target_idx: (idx1 << 3) | idx2,
                    cost_d: (2.0 * c50) / cpd,
                });
            }
        }
    }

    if bv_target_idx >= 0 && !has_bv_veil {
        if has_bv_slot
            && let Some(cbv) = rpr.bloodvial
        {
            out.push(Action { kind: ACT_ELDRA, grade_perfect: false, target_idx: bv_target_idx, cost_d: cbv / cpd });
        }
        if has_amulet_sevira
            && let Some(csev) = rpr.sevira
        {
            out.push(Action { kind: ACT_ELDRA, grade_perfect: true, target_idx: bv_target_idx, cost_d: csev / cpd });
        }
    }

    // Upgrading Forgemarks (ilvl <= 35, mod_tier >= 2)
    if meta.ilvl <= 35
        && cat != CAT_JEWEL
        && let Some(uc) = rpr.upgrade_fm
    {
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0
                && meta.is_good_mod(m)
                && mod_tier(m) >= 2
                && pools.is_none_or(|p| p.next_tier_upgrade(mod_side(m), mod_fam(m), mod_tier(m), mod_val(m)).is_some())
            {
                out.push(Action { kind: ACT_UPGRADE_FM, grade_perfect: false, target_idx: i as i8, cost_d: uc / cpd });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_desecration(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    open_p: u8,
    open_s: u8,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let cat = slot_category(meta.slot_id);
    let (_, unfrac_p, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Prefix));
    let (_, unfrac_s, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Suffix));

    let allow = [
        (!caps.from_poe2db || caps.has_desecrated_p || pools.is_some_and(|p| !p.p0.is_empty()))
            && (open_p > 0 || unfrac_p > 0),
        (!caps.from_poe2db || caps.has_desecrated_s || pools.is_some_and(|p| !p.s0.is_empty()))
            && (open_s > 0 || unfrac_s > 0),
    ];
    let side_omen = [
        if open_p > 0 && open_s == 0 { Some(0.0) } else { rpr.sin_necro },
        if open_s > 0 && open_p == 0 { Some(0.0) } else { rpr.dex_necro },
    ];

    let mut has_rib_p = false;
    let mut has_rib_s = false;
    let anc_cost_cap = (filter.cur_eval * 0.25).max(1.2);

    // Preserved Bone
    if let Some(bone_c) = rpr.bone_pres {
        if allow[1]
            && let Some(om_c) = side_omen[1]
        {
            out.push(Action { kind: ACT_RIB_S, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
            has_rib_s = true;
        }
        if allow[0]
            && let Some(om_c) = side_omen[0]
        {
            out.push(Action { kind: ACT_RIB_P, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
            has_rib_p = true;
        }
    }
    // Ancient Bone (ilvl >= 40)
    if meta.ilvl >= 40
        && let Some(bone_c) = rpr.bone_anc
    {
        if allow[1]
            && let Some(om_c) = side_omen[1]
        {
            let cost_d = (bone_c + om_c) / cpd;
            if !(filter.inner_ply && has_rib_s && cost_d > anc_cost_cap) {
                out.push(Action { kind: ACT_ANCIENT_RIB_S, grade_perfect: false, target_idx: -1, cost_d });
            }
        }
        if allow[0]
            && let Some(om_c) = side_omen[0]
        {
            let cost_d = (bone_c + om_c) / cpd;
            if !(filter.inner_ply
                && has_rib_p
                && !(st.has_horror() && open_p >= 1)
                && cost_d > anc_cost_cap)
            {
                out.push(Action { kind: ACT_ANCIENT_RIB_P, grade_perfect: false, target_idx: -1, cost_d });
            }
        }
    }
    // Gnawed Bone (ilvl <= 64)
    if meta.ilvl <= 64
        && let Some(bone_c) = rpr.bone_gnawed
    {
        if allow[1]
            && !(filter.inner_ply && has_rib_s)
            && let Some(om_c) = side_omen[1]
        {
            out.push(Action { kind: ACT_GNAWED_RIB_S, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
        }
        if allow[0]
            && !(filter.inner_ply && has_rib_p)
            && let Some(om_c) = side_omen[0]
        {
            out.push(Action { kind: ACT_GNAWED_RIB_P, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
        }
    }

    // Abyssal Lord Omens: STRICTLY Weapons, Quivers & Jewellery ONLY (root-only)!
    if !filter.inner_ply
        && matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY)
        && let Some(bone_c) = rpr.bone_pres
    {
        let known_lords = pools.filter(|p| {
            ABYSSAL_LORD_OMENS.iter().any(|(_, lord)| p.has_lord_mod(0, lord) || p.has_lord_mod(1, lord))
        });
        for (li, &lord_opt) in rpr.lord_omens.iter().enumerate() {
            let Some(lord_c) = lord_opt else {
                continue;
            };
            for s in 0..2usize {
                let has_lord = known_lords.is_none_or(|p| p.has_lord_mod(s as u8, ABYSSAL_LORD_OMENS[li].1));
                if allow[s]
                    && has_lord
                    && let Some(om_c) = side_omen[s]
                {
                    out.push(Action {
                        kind: ACT_LORD_DESEC,
                        grade_perfect: s == 1,
                        target_idx: li as i8,
                        cost_d: (bone_c + om_c + lord_c) / cpd,
                    });
                }
            }
        }
    }
}

/// Check structural PoE2 1.0 preconditions for Double-Fracture Essence-Desecration Cycle
/// ("Free Omen of Light" Loop) on `side` (`0` = Prefix, `1` = Suffix).
///
/// Returns `Some((lone_unfrac_idx, lone_is_desec))` iff:
/// - Rare, uncorrupted, non-Jewel, no pending Veiled or Forgemark-Veiled mods,
/// - `side_count(side) == max_side(side)` (3/3, or 2/2 on Lament Amulet Prefix),
/// - `fractured_count(side) == max_side(side) - 1` (exactly 1 unfractured mod on `side`),
/// - Opposite side (and fractured mods on `side`) have 0 Crafted and 0 Desecrated mods.
#[inline]
pub fn find_essence_desec_cycle_target(
    st: &CraftState,
    meta: &ItemMeta,
    side: u8,
) -> Option<(usize, bool)> {
    if !st.is_rare() || meta.corrupted || slot_category(meta.slot_id) == CAT_JEWEL {
        return None;
    }
    if (st.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
        return None;
    }
    let (max_p, max_s) = meta.max_ps();
    let max_side = if side == 0 { max_p } else { max_s };
    if max_side < 2 {
        return None;
    }
    let mut side_cnt = 0u8;
    let mut frac_cnt = 0u8;
    let mut lone_idx: Option<usize> = None;
    let mut lone_is_desec = false;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let mf = mod_flags(m);
        if mod_side(m) == side {
            side_cnt += 1;
            if (mf & FLG_FRAC) != 0 {
                if (mf & (FLG_CRAFTED | FLG_DESEC)) != 0 {
                    return None;
                }
                frac_cnt += 1;
            } else {
                lone_idx = Some(i);
                lone_is_desec = (mf & FLG_DESEC) != 0;
            }
        } else if (mf & (FLG_CRAFTED | FLG_DESEC)) != 0 {
            return None;
        }
    }
    if side_cnt == max_side && frac_cnt == max_side - 1 {
        lone_idx.map(|idx| (idx, lone_is_desec))
    } else {
        None
    }
}

/// Fast zero-HashMap variant of [`cheapest_cycle_essence`] using pre-resolved prices.
pub(crate) fn cheapest_cycle_essence_resolved<'a>(
    st: &CraftState,
    meta: &ItemMeta,
    side: u8,
    lone_idx: usize,
    lone_is_desec: bool,
    caps: &'a SlotCapabilities,
    rpr: &ResolvedPrices,
) -> Option<(&'a CycleEssenceEntry, f64)> {
    let list = caps.cycle_essences.get(side as usize)?;
    let prices = rpr.cycle_essences.get(side as usize)?;
    if list.is_empty() {
        return None;
    }
    let strip_frac = !(FLG_FRAC as u64);
    let mut best: Option<(&'a CycleEssenceEntry, f64)> = None;
    for (ci, ce) in list.iter().enumerate() {
        let Some(price_c) = prices.get(ci).copied().flatten() else {
            continue;
        };
        if ce.name.eq_ignore_ascii_case("Essence of the Breach")
            || ce.name.eq_ignore_ascii_case("Essence of the Abyss")
        {
            continue;
        }
        let ce_hash = crate::state::fnv1a_lower_hash(&ce.family_str);
        let collides = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            if mod_side(m) != side || (i == lone_idx && !lone_is_desec) {
                return false;
            }
            if ce.fam_id != FAM_DEAD_P
                && ce.fam_id != FAM_DEAD_S
                && mod_fams_collide(mod_fam(m), ce.fam_id)
            {
                return true;
            }
            if ce_hash != 0 {
                let m_nf = m & strip_frac;
                return meta.root_mod_fam_hashes.iter().any(|&(rt, rh)| {
                    rh == ce_hash && rt != 0 && (rt & strip_frac) == m_nf
                });
            }
            false
        });
        if collides {
            continue;
        }
        let better = match best {
            None => true,
            Some((prev, prev_c)) => {
                price_c < prev_c - 1e-9
                    || ((price_c - prev_c).abs() <= 1e-9 && ce.name < prev.name)
            }
        };
        if better {
            best = Some((ce, price_c));
        }
    }
    best
}

/// Pick the cheapest priced, non-Breach, non-Abyss, non-colliding `perfect_essence` / `alloy`
/// scrubber on `side` for the Double-Fracture Essence-Desecration Cycle.
pub fn cheapest_cycle_essence<'a>(
    st: &CraftState,
    meta: &ItemMeta,
    side: u8,
    lone_idx: usize,
    lone_is_desec: bool,
    caps: &'a SlotCapabilities,
    pr: &SolverPrices,
) -> Option<(&'a CycleEssenceEntry, f64)> {
    let list = caps.cycle_essences.get(side as usize)?;
    if list.is_empty() {
        return None;
    }
    let strip_frac = !(FLG_FRAC as u64);
    let mut best: Option<(&'a CycleEssenceEntry, f64)> = None;
    for ce in list {
        if ce.name.eq_ignore_ascii_case("Essence of the Breach")
            || ce.name.eq_ignore_ascii_case("Essence of the Abyss")
        {
            continue;
        }
        let ce_hash = crate::state::fnv1a_lower_hash(&ce.family_str);
        let collides = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            if mod_side(m) != side || (i == lone_idx && !lone_is_desec) {
                return false;
            }
            if ce.fam_id != FAM_DEAD_P
                && ce.fam_id != FAM_DEAD_S
                && mod_fams_collide(mod_fam(m), ce.fam_id)
            {
                return true;
            }
            if ce_hash != 0 {
                let m_nf = m & strip_frac;
                return meta.root_mod_fam_hashes.iter().any(|&(rt, rh)| {
                    rh == ce_hash && rt != 0 && (rt & strip_frac) == m_nf
                });
            }
            false
        });
        if collides {
            continue;
        }
        let Some(price_c) = pr.price_chaos(&ce.name) else {
            continue;
        };
        let better = match best {
            None => true,
            Some((prev, prev_c)) => {
                price_c < prev_c - 1e-9
                    || ((price_c - prev_c).abs() <= 1e-9 && ce.name < prev.name)
            }
        };
        if better {
            best = Some((ce, price_c));
        }
    }
    best
}

fn emit_essence_desec_cycle(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let pres_c = rpr.bone_pres;
    let anc_c = if meta.ilvl >= 40 { rpr.bone_anc } else { None };
    let (use_ancient, min_bone_c) = match (pres_c, anc_c) {
        (Some(a), Some(b)) if b < a => (true, b),
        (Some(a), _) => (false, a),
        (None, Some(b)) => (true, b),
        (None, None) => return,
    };

    for side in 0..2u8 {
        let Some((lone_idx, lone_is_desec)) = find_essence_desec_cycle_target(st, meta, side)
        else {
            continue;
        };
        let has_pool = !caps.from_poe2db
            || if side == 0 {
                caps.has_desecrated_p || pools.is_some_and(|p| !p.p0.is_empty())
            } else {
                caps.has_desecrated_s || pools.is_some_and(|p| !p.s0.is_empty())
            };
        if !has_pool {
            continue;
        }
        let Some((_, ess_c)) =
            cheapest_cycle_essence_resolved(st, meta, side, lone_idx, lone_is_desec, caps, rpr)
        else {
            continue;
        };
        let Some(necro_c) = (if side == 0 { rpr.sin_necro } else { rpr.dex_necro }) else {
            continue;
        };
        let first_c = if lone_is_desec {
            ess_c + necro_c + min_bone_c
        } else {
            necro_c + min_bone_c
        };
        out.push(Action {
            kind: if side == 0 {
                ACT_ESSENCE_DESEC_CYCLE_P
            } else {
                ACT_ESSENCE_DESEC_CYCLE_S
            },
            grade_perfect: use_ancient,
            target_idx: lone_idx as i8,
            cost_d: first_c / cpd,
        });
    }
}

fn emit_res_fluxes(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if slot_category(meta.slot_id) == CAT_JEWEL {
        return;
    }
    let mut n_ele_total = 0u8;
    let mut n_unfrac_ele = 0u8;
    let mut has_explicit_chaos = false;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let mf = mod_flags(m);
        let f = mod_fam(m);
        // Any explicit Chaos Res (including Crafted/Desecrated Chaos Res) blocks Void Flux!
        // `FAM_DESEC_S` only carries Dual Ele+Chaos Res when `mod_val(m) > 0`; a zero-value
        // non-Chaos `FAM_DESEC_S` mod must NOT falsely block Void Flux.
        if f == FAM_GOOD_CHAOS_RES || (f == FAM_DESEC_S && mod_val(m) > 0) {
            has_explicit_chaos = true;
            continue;
        }
        // Crafted Ele Res cannot be converted by Resistance Fluxes.
        if (mf & FLG_CRAFTED) != 0 {
            continue;
        }
        if matches!(f, FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1) {
            n_ele_total += 1;
            if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                n_unfrac_ele += 1;
            }
        }
    }
    if n_unfrac_ele == 0 {
        return;
    }
    if !has_explicit_chaos
        && let Some(vf_c) = rpr.void_flux
    {
        out.push(Action { kind: ACT_VOID_FLUX, grade_perfect: false, target_idx: -1, cost_d: vf_c / cpd });
    }
    if filter.inner_ply {
        return;
    }
    let (present_mask, unfrac_mask) = if meta.explicit_ele_mask != 0 {
        (meta.explicit_ele_mask & 0b111, (meta.explicit_ele_mask >> 4) & 0b111)
    } else {
        let pm = match n_ele_total { 0 => 0u8, 1 => 0b001, 2 => 0b011, _ => 0b111 };
        (pm, pm)
    };
    for &(bit, act_kind, fc_opt) in &[
        (1u8 << 0, ACT_BLAZING_FLUX, rpr.blazing_flux),
        (1u8 << 1, ACT_CHILLING_FLUX, rpr.chilling_flux),
        (1u8 << 2, ACT_CRACKLING_FLUX, rpr.crackling_flux),
    ] {
        if (present_mask & bit) == 0
            && (unfrac_mask & !bit) != 0
            && let Some(fc) = fc_opt
        {
            out.push(Action { kind: act_kind, grade_perfect: false, target_idx: -1, cost_d: fc / cpd });
        }
    }
}

/// Composable Chaos × Omen matrix:
/// - `Omen of Whittling` (+ Greater/Perfect Chaos)
/// - `Omen of Sinistral / Dextral Erasure` (+ Greater/Perfect Chaos)
/// - Stacked `Omen of Whittling + Sinistral / Dextral Erasure` (+ Greater/Perfect Chaos)
/// - Un-omened `Chaos Orb` (plus `Greater` / `Perfect` Chaos on renewal bases)
#[allow(clippy::too_many_arguments)]
fn emit_chaos_and_omens(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    fractured: bool,
    has_fm_veiled: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let cat = slot_category(meta.slot_id);
    let rc_opt = rpr.chaos;
    let gc_opt = if meta.ilvl >= 35 { rpr.greater_chaos } else { None };
    let pc_opt = if meta.ilvl >= 50 { rpr.perfect_chaos } else { None };
    let wh_opt = rpr.whittling;

    let push_chaos_grades = |out: &mut Vec<Action>, kind_g: u8, kind_p: u8, base_c: f64, idx_r: Option<i8>, idx_g: i8, idx_p: i8| {
        if let Some(ir) = idx_r
            && let Some(rc) = rc_opt
        {
            out.push(Action { kind: kind_g, grade_perfect: false, target_idx: ir, cost_d: (base_c + rc) / cpd });
        }
        if let Some(gc) = gc_opt {
            out.push(Action { kind: kind_g, grade_perfect: false, target_idx: idx_g, cost_d: (base_c + gc) / cpd });
        }
        if let Some(pc) = pc_opt {
            out.push(Action { kind: kind_p, grade_perfect: true, target_idx: idx_p, cost_d: (base_c + pc) / cpd });
        }
    };

    if !filter.inner_ply {
        let is_upgradeable_whittle = |idxs: &[usize; 6], cnt: usize| -> bool {
            let mut hits_crafted_keeper = false;
            for &i in idxs.iter().take(cnt) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_CRAFTED) != 0 && mod_ilvl(m) <= 1 {
                    hits_crafted_keeper = true;
                }
            }
            !hits_crafted_keeper
        };

        // 1. Plain Omen of Whittling (lowest-ilvl unfractured non-veiled mod across both sides)
        let (lo_idxs, lo_cnt, _lo_i) = select_remove_indices(st, RemoveSelector::LowestIlvl(SideFilter::Any));
        if !has_fm_veiled
            && lo_cnt > 0
            && let Some(wh_c) = wh_opt
            && is_upgradeable_whittle(&lo_idxs, lo_cnt)
        {
            push_chaos_grades(out, ACT_WHITTLE_G, ACT_WHITTLE_P, wh_c, Some(1), -1, -1);
        }

        // 2. Sinistral / Dextral Erasure AND stacked Whittling + Erasure
        if !has_fm_veiled && cat != CAT_JEWEL {
            for &(side_f, opp_f, er_opt, era_act, wh_era_act) in &[
                (SideFilter::Prefix, SideFilter::Suffix, rpr.sin_erasure, ACT_ERASURE_P, ACT_WHITTLE_ERASURE_P),
                (SideFilter::Suffix, SideFilter::Prefix, rpr.dex_erasure, ACT_ERASURE_S, ACT_WHITTLE_ERASURE_S),
            ] {
                let Some(er_c) = er_opt else {
                    continue;
                };
                let (s_idxs, s_cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
                let mut s_dead = 0u8;
                let mut s_good = 0u8;
                for &i in s_idxs.iter().take(s_cnt) {
                    let m = st.mods[i];
                    if (mod_flags(m) & FLG_FM_VEILED) != 0 {
                        continue;
                    }
                    if meta.is_good_mod(m) { s_good += 1; } else { s_dead += 1; }
                }
                if s_dead > 0 && s_good <= 2 {
                    push_chaos_grades(out, era_act, era_act, er_c, Some(1), -1, -1);
                }
                if let Some(wh_c) = wh_opt {
                    let (ls_idxs, ls_cnt, ls_i) = select_remove_indices(st, RemoveSelector::LowestIlvl(side_f));
                    let (_, _, lo_opp_i) = select_remove_indices(st, RemoveSelector::LowestIlvl(opp_f));
                    if ls_cnt > 0 && lo_opp_i <= ls_i && is_upgradeable_whittle(&ls_idxs, ls_cnt) {
                        push_chaos_grades(out, wh_era_act, wh_era_act, wh_c + er_c, Some(1), -1, -1);
                    }
                }
            }
        }
    }

    // 3. Un-omened Chaos Orb
    if !has_fm_veiled && st.len >= 1 {
        let (u_idxs, unfrac_cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Any));
        if unfrac_cnt >= 1 {
            let strong_unfrac_cnt = u_idxs
                .iter()
                .take(unfrac_cnt)
                .filter(|&&i| {
                    let m = st.mods[i];
                    let mt = mod_tier(m);
                    (mod_flags(m) & FLG_FM_VEILED) == 0
                        && meta.is_good_mod(m)
                        && mt > 0
                        && mt <= 2
                })
                .count();
            let has_strong_prefix_or_chase = u_idxs.iter().take(unfrac_cnt).any(|&i| {
                let m = st.mods[i];
                let mt = mod_tier(m);
                (mod_flags(m) & FLG_FM_VEILED) == 0
                    && meta.is_good_mod(m)
                    && mt > 0
                    && mt <= 2
                    && (mod_side(m) == 0 || is_chase_family(mod_fam(m)))
            });
            let has_strong_unfrac = has_strong_prefix_or_chase || strong_unfrac_cnt >= 2;
            let has_scrubbable_desec = u_idxs.iter().take(unfrac_cnt).any(|&i| {
                let m = st.mods[i];
                (mod_flags(m) & (FLG_DESEC | FLG_VEILED)) != 0
                    && (!meta.is_good_mod(m)
                        || (!is_chase_family(mod_fam(m)) && mod_tier(m) >= 2))
            });
            let strong_non_desec_cnt = u_idxs
                .iter()
                .take(unfrac_cnt)
                .filter(|&&i| {
                    let m = st.mods[i];
                    let mt = mod_tier(m);
                    (mod_flags(m) & (FLG_FM_VEILED | FLG_DESEC | FLG_VEILED)) == 0
                        && meta.is_good_mod(m)
                        && mt > 0
                        && mt <= 2
                })
                .count();
            let has_strong_non_desec_prefix_or_chase = u_idxs.iter().take(unfrac_cnt).any(|&i| {
                let m = st.mods[i];
                let mt = mod_tier(m);
                (mod_flags(m) & (FLG_FM_VEILED | FLG_DESEC | FLG_VEILED)) == 0
                    && meta.is_good_mod(m)
                    && mt > 0
                    && mt <= 2
                    && (mod_side(m) == 0 || is_chase_family(mod_fam(m)))
            });
            let allow_chaos = unfrac_cnt == 1
                || (has_scrubbable_desec
                    && ((!fractured && strong_unfrac_cnt <= 2)
                        || (fractured
                            && !has_strong_non_desec_prefix_or_chase
                            && strong_non_desec_cnt <= 1)))
                || !has_strong_unfrac;
            let mut emitted_reg = false;
            if allow_chaos && let Some(ch_c) = rc_opt {
                out.push(Action { kind: ACT_CHAOS_1C, grade_perfect: false, target_idx: -1, cost_d: ch_c / cpd });
                emitted_reg = true;
            }
            if !(filter.inner_ply && emitted_reg)
                && (unfrac_cnt == 1 || (fractured && !has_strong_unfrac && unfrac_cnt <= 2))
            {
                push_chaos_grades(out, ACT_CHAOS_1C, ACT_CHAOS_1C, 0.0, None, 1, 2);
            }
        }
    }
}

fn emit_annul_and_omens(
    st: &CraftState,
    rpr: &ResolvedPrices,
    has_fm_veiled: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let Some(an_c) = rpr.annul else {
        return;
    };
    if !filter.inner_ply && !has_fm_veiled {
        let (_, desec_cnt, _) = select_remove_indices(st, RemoveSelector::Desecrated);
        if desec_cnt > 0
            && let Some(ol_c) = rpr.omen_light
        {
            out.push(Action { kind: ACT_OMEN_LIGHT, grade_perfect: false, target_idx: -1, cost_d: (ol_c + an_c) / cpd });
        }
    }
    let (_, unfrac_cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Any));
    if unfrac_cnt >= 2 || (unfrac_cnt == 1 && st.len >= 2) {
        out.push(Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: an_c / cpd });
    }
    if !filter.inner_ply {
        for &(side_f, act_kind, om_opt) in &[
            (SideFilter::Prefix, ACT_ANNUL_P, rpr.sin_annul),
            (SideFilter::Suffix, ACT_ANNUL_S, rpr.dex_annul),
        ] {
            let (_, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
            if cnt > 0
                && let Some(om_c) = om_opt
            {
                out.push(Action { kind: act_kind, grade_perfect: false, target_idx: -1, cost_d: (om_c + an_c) / cpd });
            }
        }
    }
}

fn emit_fracture(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    fractured: bool,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if fractured || slot_category(meta.slot_id) == CAT_JEWEL {
        return;
    }
    // Live-verified PoE2 1.0.1 (k43): unrevealed Forgemark/Bloodmark mods (`FLG_FM_VEILED`) are
    // NOT fractured yet and do NOT count toward `Fracturing Orb`'s `>= 4` fracturable modifier
    // gate (handled directly by `is_mod_flags_fracturable`). A 6-mod Rare with 2 unrevealed
    // Forgemarks has 4 fracturable explicit mods -> LEGAL at 1/4 odds!
    let fracturable_cnt = (0..(st.len as usize))
        .filter(|&i| crate::state::is_mod_flags_fracturable(mod_flags(st.mods[i])))
        .count();
    if fracturable_cnt >= 4
        && let Some(fr_c) = rpr.fracture
    {
        out.push(Action { kind: ACT_FRACTURE, grade_perfect: false, target_idx: -1, cost_d: fr_c / cpd });
    }
}

/// Pure, slot-agnostic stationary-renewal check for `chaos_spam_bellman_ev`:
/// Returns `true` iff repeating an un-omened Chaos Orb on a miss lands back in an
/// equivalent re-clickable base state (never risking a strong T1/T2 unfractured keeper!).
pub fn is_repeatable_chaos_base(root: &CraftState, meta: &ItemMeta) -> bool {
    let rflg = root.flags_union();
    if (rflg & (FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) != 0 || root.len == 0 {
        return false;
    }
    let (u_idxs, unfrac_cnt, _) = select_remove_indices(root, RemoveSelector::AnyUnfrac(SideFilter::Any));
    if unfrac_cnt == 0 {
        return false;
    }
    let fractured = meta.fractured_item || (rflg & FLG_FRAC) != 0;
    // Case A: Fractured item with exactly 1 unfractured mod -> exact 1-state Markov renewal!
    if fractured && unfrac_cnt == 1 {
        return true;
    }
    // Case B: Any item (Fractured or Clean) with `unfrac_cnt > 1` MUST have 0 strong
    // unfractured T1/T2 keeper mods — even ONE unfractured keeper (e.g. T1 Chaos Res)
    // is destroyed on a random Chaos miss and breaks Markov renewal stationarity!
    // On fractured items, a non-chase T2+ Desecrated mod is itself scrubbable filler rather than a keeper.
    let is_unfrac_keeper = |m: u64| -> bool {
        let mt = mod_tier(m);
        if !meta.is_good_mod(m) || mt == 0 || mt > 2 {
            return false;
        }
        if fractured
            && (mod_flags(m) & FLG_DESEC) != 0
            && !is_chase_family(mod_fam(m))
            && mt >= 2
        {
            return false;
        }
        true
    };
    let strong_unfrac_cnt = u_idxs
        .iter()
        .take(unfrac_cnt)
        .filter(|&&i| is_unfrac_keeper(root.mods[i]))
        .count();
    strong_unfrac_cnt == 0
}

