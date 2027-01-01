//! Data-driven Rare Essence, Alloy, and `Astrid's Creativity` crafting moves:
//! - `Essence of the Breach` (same-side & cross-side Crystallisation)
//! - `Essence of Horror` (Gloves & Boots ONLY; same-side & cross-side Crystallisation)
//! - All data-driven Perfect Essences & Verisium Alloys from `poe2db_1_0.json` (same-side &
//!   cross-side Crystallisation, incl. `Perfect Essence of the Infinite` 3-way attribute split)
//! - `Astrid's Creativity` rune socketing (consumes 1 rune socket -> unlocks 2nd Crafted mod for
//!   Policy Iteration continuation!)

use super::prices::{require_price_div, round_4dp};
use super::rules::{
    detect_jewellery_catalyst_plan, has_horror_mod, has_max_quality_mod, is_unrevealed_mod,
    slot_num_label,
};
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, OutcomeAlgebra, Side,
    short_mod_snippet,
};
use crate::craft_advisor::pool_eval::{
    PoolModBaseline, estimate_mod_value_div_cached, held_groups, render_poe2db_midroll_text,
};
use crate::craft_advisor::synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, add_horror_and_project_runes, catalyst_name_for_quality_kind,
    detect_existing_catalyst_kind, remove_mod_and_add_with_side, set_catalyst_quality_with_db,
    socket_astrids_creativity,
};
use poe2_craft_solver::compute_finishing_cost;
use poe2_craft_solver::draw::shares_group;
use poe2_craft_solver::estimates::expected_catalysts_for_quality;
use poe2_craft_solver::poe2db::EssenceMod;
use poe2_craft_solver::state::{SLOT_AMULET, SLOT_BOOTS, SLOT_GLOVES, SLOT_RING};
use std::collections::{BTreeMap, HashSet};

/// One outcome for each mod of `side` the essence can remove, all equally likely, and whether the move is
/// free of risk: it can only remove one mod, and that mod adds next to nothing.
///
/// `label` gets the removed mod and the mods that stay, `text` the index of the removed mod.
fn removals(
    ctx: &MoveContext,
    side: &Side,
    extra_cost_div: f64,
    label: impl Fn(&str, &str) -> String,
    text: impl Fn(usize) -> String,
) -> (Vec<CandidateOutcome>, bool) {
    let targets = &side.unfractured;
    let snippet = |i: usize| short_mod_snippet(&ctx.parsed.mods[i].text);
    let factors: Vec<f64> = targets.iter().map(|&i| ctx.mod_factor(i)).collect();
    let is_unrev: Vec<bool> = targets
        .iter()
        .map(|&i| is_unrevealed_mod(&ctx.parsed.mods[i]))
        .collect();
    let has_unrev = is_unrev.iter().any(|&u| u);
    // Only the removal of the weakest mod is priced, the others follow from its price and their factors
    // (skip `RelativeToAnchor` on attack weapons whose targets touch local weapon DPS, since distinct
    // local Phys%/Flat/AS mods produce distinct refreshed `Weapon DPS: #` headers).
    let weakest = (0..factors.len())
        .min_by(|&a, &b| factors[a].total_cmp(&factors[b]))
        .unwrap_or(0);
    let has_multi_local_weapon = poe2_craft_solver::is_attack_weapon_slot(ctx.slot_id)
        && targets
            .iter()
            .filter(|&&i| crate::craft_advisor::synth::mod_touches_local_weapon(&ctx.parsed.mods[i].text))
            .count()
            >= 2;
    let has_multi_local_defence = (ctx.parsed.energy_shield > 0
        || ctx.parsed.evasion > 0
        || ctx.parsed.armour > 0)
        && targets
            .iter()
            .filter(|&&i| crate::craft_advisor::synth::mod_touches_local_defence(&ctx.parsed.mods[i].text))
            .count()
            >= 2;
    let use_anchor = !has_unrev
        && !has_multi_local_weapon
        && !has_multi_local_defence
        && !ctx.mod_factors.is_empty()
        && targets.len() >= 2;
    let outcomes = targets
        .iter()
        .zip(&factors)
        .enumerate()
        .map(|(pos, (&removed, &factor))| {
            let kept: Vec<String> = side
                .held
                .iter()
                .filter(|&&j| j != removed)
                .map(|&j| snippet(j))
                .collect();
            CandidateOutcome {
                label: label(&snippet(removed), &kept.join(" + ")),
                prob: 1.0 / targets.len() as f64,
                is_hit: !is_unrev[pos] && factor <= 1.25,
                synthesized_text: Some(text(removed)),
                extra_cost_div,
                fixed_value_div: None,
                algebra: (use_anchor && pos != weakest).then(|| OutcomeAlgebra::RelativeToAnchor {
                    anchor_outcome_idx: weakest,
                    anchor_removed_factor: factors[weakest],
                    this_removed_factor: factor,
                }),
            }
        })
        .collect();
    (outcomes, !has_unrev && targets.len() == 1 && factors[0] <= 1.15)
}

/// The slot an essence removes from, or `RAND_P` / `RAND_S` when it picks one of several mods.
fn removal_slot(ctx: &MoveContext, side: &Side) -> String {
    match side.unfractured[..] {
        [only] => slot_num_label(ctx.parsed, only),
        _ => format!("RAND_{}", side.letter),
    }
}

/// Such as `Removes 1 of 2 unfractured Prefixes`.
fn removes_one_of(side: &Side) -> String {
    let n = side.unfractured.len();
    format!(
        "Removes 1 of {n} unfractured {}{}",
        side.title,
        if n == 1 { "" } else { "es" }
    )
}

/// Render a `poe2db` `EssenceMod` into concrete midroll text, specializing multi-choice attribute
/// text (`Perfect Essence of the Infinite`) by its exact `poe2db` family.
fn render_essence_variant_text(entry: &EssenceMod) -> String {
    let mid = render_poe2db_midroll_text(&entry.text);
    if mid.is_empty() {
        return mid;
    }
    let attr_phrase = "Strength, Dexterity or Intelligence";
    if mid.contains(attr_phrase) {
        let fam = entry.family.to_ascii_lowercase();
        if fam.contains("strength") {
            return mid.replace(attr_phrase, "Strength");
        }
        if fam.contains("dexterity") {
            return mid.replace(attr_phrase, "Dexterity");
        }
        if fam.contains("intelligence") {
            return mid.replace(attr_phrase, "Intelligence");
        }
    }
    mid
}

/// `Essence of the Breach` on Rings & Amulets:
/// - Same-side (`essence_breach`): removes a Prefix (needs `Sinistral Crystallisation` iff open
///   Prefix & unfractured Suffixes exist).
/// - Cross-side (`essence_breach_cross`): when an open Prefix slot & unfractured Suffixes exist,
///   removes a Suffix at 0% risk to Prefixes (needs `Dextral Crystallisation` iff unfractured
///   Prefixes also exist).
pub(super) fn breach_with_mode(
    ctx: &MoveContext,
    _mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let (parsed, prefixes, suffixes) = (ctx.parsed, &ctx.prefixes, &ctx.suffixes);
    // Live-verified PoE2 1.0: `Essence of the Breach` is STRICTLY BLOCKED on already-fractured
    // items (`Fractured Item`), while remaining LEGAL on unfractured items holding an unrevealed
    // Forgemark/Bloodmark (which is NOT fractured until Reveal!).
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    if is_fractured
        || ctx.is_crafted_full
        || has_max_quality_mod(parsed)
        || !matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET)
    {
        return Vec::new();
    }
    let Some((catalyst, kind, target_q, target_label)) = detect_jewellery_catalyst_plan(ctx, true)
    else {
        return Vec::new();
    };
    let existing_kind = detect_existing_catalyst_kind(ctx.item_text);
    let existing_cat = existing_kind
        .as_deref()
        .and_then(catalyst_name_for_quality_kind);
    let same_kind = existing_cat == Some(catalyst)
        || existing_kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case(kind));
    let missing_q = if same_kind {
        target_q.saturating_sub(parsed.quality)
    } else {
        target_q
    };
    let cat_count = expected_catalysts_for_quality(missing_q, parsed.ilvl);
    let mut moves = Vec::new();

    // 1. Same-side (`essence_breach`): removes an unfractured Prefix.
    if !prefixes.unfractured.is_empty() {
        let needs_omen = prefixes.open_slots() > 0 && !suffixes.unfractured.is_empty();
        // Ask for every price before giving up, so that every missing one is reported.
        let breach_div = require_price_div(ctx.prices, "Essence of the Breach", warnings);
        let omen_div = if needs_omen {
            require_price_div(ctx.prices, "Omen of Sinistral Crystallisation", warnings)
        } else {
            Some(0.0)
        };
        let catalyst_div = require_price_div(ctx.prices, catalyst, warnings);
        if let (Some(breach_div), Some(omen_div), Some(catalyst_div)) =
            (breach_div, omen_div, catalyst_div)
        {
            let (outcomes, is_zero_risk) = removals(
                ctx,
                prefixes,
                round_4dp(f64::from(cat_count) * catalyst_div),
                |removed, kept| {
                    if kept.is_empty() {
                        format!("Breach deletes {removed} -> {target_label}")
                    } else {
                        format!("Breach deletes {removed} (keeps {kept} -> Q{target_q})")
                    }
                },
                |removed| {
                    let added = remove_mod_and_add_with_side(
                        ctx.item_text,
                        parsed,
                        Some(removed),
                        Some(BREACH_MAX_QUALITY_MOD_TEXT),
                        Some("prefix"),
                        true,
                        true,
                        false,
                    );
                    match poe2_craft_solver::parse_poe2_item(&added, ctx.pdb) {
                        Ok(item) => {
                            set_catalyst_quality_with_db(&added, &item, target_q, kind, Some(ctx.pdb))
                        }
                        Err(_) => added,
                    }
                },
            );
            let mp = prefixes.max;
            let (short_name, action_label, step) = if needs_omen {
                (
                    "Sinistral Cryst + Breach".to_string(),
                    "Omen of Sinistral Crystallisation + Essence of the Breach".to_string(),
                    "Activate Omen of Sinistral Crystallisation so Breach removes a Prefix (protects Suffixes)".to_string(),
                )
            } else if prefixes.open_slots() == 0 {
                (
                    "Essence of the Breach".to_string(),
                    format!("Essence of the Breach (0 Omen — {mp}/{mp} Prefixes full)"),
                    format!("Apply Essence of the Breach directly ({mp}/{mp} Prefixes full -> 0 Omen needed)"),
                )
            } else {
                (
                    "Essence of the Breach".to_string(),
                    "Essence of the Breach (0 Omen — no unfractured Suffixes)".to_string(),
                    "Apply Essence of the Breach directly (no unfractured Suffixes -> 0 Omen needed)".to_string(),
                )
            };
            let unrev_p_cnt = prefixes
                .unfractured
                .iter()
                .filter(|&&i| is_unrevealed_mod(&parsed.mods[i]))
                .count();
            let mut plan_steps = vec![
                step,
                format!("Apply ~{cat_count}x {catalyst} to reach Q{target_q}% ({target_label})"),
            ];
            if unrev_p_cnt > 0 {
                let k = prefixes.unfractured.len();
                plan_steps.push(format!(
                    "RISK: Unrevealed Forgemark/Bloodmark on Prefix is NOT fractured yet ({unrev_p_cnt}/{k} chance Essence of the Breach erases it!)"
                ));
            }
            moves.push(CandidateMove {
                move_id: "essence_breach".to_string(),
                short_name,
                action_label,
                badge: "BREACH".to_string(),
                target_slot: removal_slot(ctx, prefixes),
                target_mod: format!("{} -> +20% Max Quality", removes_one_of(prefixes)),
                cost_div: round_4dp(breach_div + omen_div),
                is_zero_risk,
                outcomes,
                plan_steps,
                top_mod_odds: Vec::new(),
                ..Default::default()
            });
        }
    }

    // 2. Cross-side (`essence_breach_cross`): open Prefix slot + unfractured Suffix -> removes a
    //    Suffix and slams Breach into open Prefix at 0% risk to existing Prefixes!
    if prefixes.open_slots() > 0 && !suffixes.unfractured.is_empty() {
        let needs_omen = !prefixes.unfractured.is_empty();
        let breach_div = ctx.prices.price_div("Essence of the Breach");
        let omen_div = if needs_omen {
            ctx.prices.price_div("Omen of Dextral Crystallisation")
        } else {
            Some(0.0)
        };
        let catalyst_div = ctx.prices.price_div(catalyst);
        if let (Some(breach_div), Some(omen_div), Some(catalyst_div)) =
            (breach_div, omen_div, catalyst_div)
        {
            let (outcomes, is_zero_risk) = removals(
                ctx,
                suffixes,
                round_4dp(f64::from(cat_count) * catalyst_div),
                |removed, kept| {
                    if kept.is_empty() {
                        format!("Cross-Breach deletes {removed} -> {target_label}")
                    } else {
                        format!("Cross-Breach deletes {removed} (keeps {kept} -> Q{target_q})")
                    }
                },
                |removed| {
                    let added = remove_mod_and_add_with_side(
                        ctx.item_text,
                        parsed,
                        Some(removed),
                        Some(BREACH_MAX_QUALITY_MOD_TEXT),
                        Some("prefix"),
                        true,
                        true,
                        false,
                    );
                    match poe2_craft_solver::parse_poe2_item(&added, ctx.pdb) {
                        Ok(item) => {
                            set_catalyst_quality_with_db(&added, &item, target_q, kind, Some(ctx.pdb))
                        }
                        Err(_) => added,
                    }
                },
            );
            let (short_name, action_label, step) = if needs_omen {
                (
                    "Dextral Cryst + Breach (Cross)",
                    "Omen of Dextral Crystallisation + Essence of the Breach (Cross-Side: removes Suffix, 0% Prefix risk)",
                    "Activate Omen of Dextral Crystallisation so Breach removes a Suffix and fills open Prefix (0% risk to Prefixes)",
                )
            } else {
                (
                    "Essence of the Breach (Cross)",
                    "Essence of the Breach (0 Omen Cross-Side — removes Suffix, fills open Prefix)",
                    "Apply Essence of the Breach directly (no unfractured Prefixes -> 100% removes Suffix, fills open Prefix)",
                )
            };
            let unrev_s_cnt = suffixes
                .unfractured
                .iter()
                .filter(|&&i| is_unrevealed_mod(&parsed.mods[i]))
                .count();
            let mut plan_steps = vec![
                step.to_string(),
                format!("Apply ~{cat_count}x {catalyst} to reach Q{target_q}% ({target_label})"),
            ];
            if unrev_s_cnt > 0 {
                let k = suffixes.unfractured.len();
                plan_steps.push(format!(
                    "RISK: Unrevealed Forgemark/Bloodmark on Suffix is NOT fractured yet ({unrev_s_cnt}/{k} chance Essence of the Breach erases it!)"
                ));
            }
            moves.push(CandidateMove {
                move_id: "essence_breach_cross".to_string(),
                short_name: short_name.to_string(),
                action_label: action_label.to_string(),
                badge: "BREACH".to_string(),
                target_slot: removal_slot(ctx, suffixes),
                target_mod: format!("{} -> +20% Max Quality (Prefix)", removes_one_of(suffixes)),
                cost_div: round_4dp(breach_div + omen_div),
                is_zero_risk,
                outcomes,
                plan_steps,
                top_mod_odds: Vec::new(),
                ..Default::default()
            });
        }
    }

    moves
}

/// `Essence of Horror` on **Gloves & Boots ONLY** (`poe2db_1_0.json` — NOT Helmet!):
/// - Same-side (`essence_horror`): removes an unfractured Suffix (`Dextral Crystallisation` iff
///   open Suffix & unfractured Prefixes exist).
/// - Cross-side (`essence_horror_cross`): when an open Suffix slot & unfractured Prefixes exist,
///   removes a Prefix and slams Horror into open Suffix at 0% risk to Suffixes (`Sinistral
///   Crystallisation` iff unfractured Suffixes also exist).
pub(super) fn horror_with_mode(
    ctx: &MoveContext,
    _mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let (parsed, prefixes, suffixes) = (ctx.parsed, &ctx.prefixes, &ctx.suffixes);
    if ctx.is_crafted_full
        || has_horror_mod(parsed)
        || parsed.sockets < 2
        || !matches!(ctx.slot_id, SLOT_GLOVES | SLOT_BOOTS)
    {
        return Vec::new();
    }
    let finish_extra = round_4dp(compute_finishing_cost(&ctx.meta, ctx.prices).total_div);
    let mut moves = Vec::new();

    // 1. Same-side (`essence_horror`): removes an unfractured Suffix.
    if !suffixes.unfractured.is_empty() {
        let needs_omen = suffixes.open_slots() > 0 && !prefixes.unfractured.is_empty();
        // Ask for every price before giving up, so that every missing one is reported.
        let horror_div = require_price_div(ctx.prices, "Essence of Horror", warnings);
        let omen_div = if needs_omen {
            require_price_div(ctx.prices, "Omen of Dextral Crystallisation", warnings)
        } else {
            Some(0.0)
        };
        if let (Some(horror_div), Some(omen_div)) = (horror_div, omen_div) {
            let (outcomes, is_zero_risk) = removals(
                ctx,
                suffixes,
                finish_extra,
                |removed, kept| {
                    if kept.is_empty() {
                        format!("Horror deletes {removed} (Q20 + 2x Iron)")
                    } else {
                        format!("Horror deletes {removed} (keeps {kept})")
                    }
                },
                |removed| add_horror_and_project_runes(ctx.item_text, parsed, Some(removed)),
            );
            let ms = suffixes.max;
            let (short_name, action_label, step) = if needs_omen {
                (
                    "Dextral Cryst + Horror".to_string(),
                    "Omen of Dextral Crystallisation + Essence of Horror".to_string(),
                    "Activate Omen of Dextral Crystallisation so Horror removes a Suffix (protects Prefixes)".to_string(),
                )
            } else {
                (
                    "Essence of Horror".to_string(),
                    format!("Essence of Horror (0 Omen — {ms}/{ms} Suffixes full)"),
                    format!("Apply Essence of Horror directly ({ms}/{ms} Suffixes full -> 0 Omen needed)"),
                )
            };
            moves.push(CandidateMove {
                move_id: "essence_horror".to_string(),
                short_name,
                action_label,
                badge: "HORROR".to_string(),
                target_slot: removal_slot(ctx, suffixes),
                target_mod: format!("{} -> 60% Augment Effect", removes_one_of(suffixes)),
                cost_div: round_4dp(horror_div + omen_div),
                is_zero_risk,
                outcomes,
                plan_steps: vec![
                    step,
                    "Quality to Q20% and socket 2x Greater Iron Runes (58% ES/AR/EV)".to_string(),
                ],
                top_mod_odds: Vec::new(),
                ..Default::default()
            });
        }
    }

    // 2. Cross-side (`essence_horror_cross`): open Suffix slot + unfractured Prefix -> removes a
    //    Prefix and slams Horror into open Suffix at 0% risk to existing Suffixes!
    if suffixes.open_slots() > 0 && !prefixes.unfractured.is_empty() {
        let needs_omen = !suffixes.unfractured.is_empty();
        let horror_div = ctx.prices.price_div("Essence of Horror");
        let omen_div = if needs_omen {
            ctx.prices.price_div("Omen of Sinistral Crystallisation")
        } else {
            Some(0.0)
        };
        if let (Some(horror_div), Some(omen_div)) = (horror_div, omen_div) {
            let (outcomes, is_zero_risk) = removals(
                ctx,
                prefixes,
                finish_extra,
                |removed, kept| {
                    if kept.is_empty() {
                        format!("Cross-Horror deletes {removed} (Q20 + 2x Iron)")
                    } else {
                        format!("Cross-Horror deletes {removed} (keeps {kept})")
                    }
                },
                |removed| add_horror_and_project_runes(ctx.item_text, parsed, Some(removed)),
            );
            let (short_name, action_label, step) = if needs_omen {
                (
                    "Sinistral Cryst + Horror (Cross)",
                    "Omen of Sinistral Crystallisation + Essence of Horror (Cross-Side: removes Prefix, 0% Suffix risk)",
                    "Activate Omen of Sinistral Crystallisation so Horror removes a Prefix and fills open Suffix (0% risk to Suffixes)",
                )
            } else {
                (
                    "Essence of Horror (Cross)",
                    "Essence of Horror (0 Omen Cross-Side — removes Prefix, fills open Suffix)",
                    "Apply Essence of Horror directly (no unfractured Suffixes -> 100% removes Prefix, fills open Suffix)",
                )
            };
            moves.push(CandidateMove {
                move_id: "essence_horror_cross".to_string(),
                short_name: short_name.to_string(),
                action_label: action_label.to_string(),
                badge: "HORROR".to_string(),
                target_slot: removal_slot(ctx, prefixes),
                target_mod: format!("{} -> 60% Augment Effect (Suffix)", removes_one_of(prefixes)),
                cost_div: round_4dp(horror_div + omen_div),
                is_zero_risk,
                outcomes,
                plan_steps: vec![
                    step.to_string(),
                    "Quality to Q20% and socket 2x Greater Iron Runes (58% ES/AR/EV)".to_string(),
                ],
                top_mod_odds: Vec::new(),
                ..Default::default()
            });
        }
    }

    moves
}

#[derive(Clone)]
struct EssenceBucketWinner {
    est_net: f64,
    cost_div: f64,
    name: String,
    is_alloy: bool,
    target_is_prefix: bool,
    is_cross_side: bool,
    omen_name: Option<&'static str>,
    variants: Vec<String>,
}

/// Data-driven scan of ALL Perfect Essences & Verisium Alloys in `slot_db.perfect_essence`:
/// - Skips `"Essence of the Abyss"`, `"Essence of the Breach"`, and `"Essence of Horror"` (handled
///   by dedicated moves above).
/// - Handles multi-variant essences (`Perfect Essence of the Infinite` 3-way unblocked attribute
///   split at exact `1/M` uniform weight).
/// - Fast `<0.05ms` in-memory pre-screen via `estimate_mod_value_div` into 4 disjoint buckets
///   (`same_p`, `same_s`, `cross_p`, `cross_s`), keeping top `K=1` per bucket and pruning
///   cold-start buckets where `added_mult <= 1.02 && est_net <= 0.0`.
/// - Uses `OutcomeAlgebra::RelativeToAnchor` so all 4 buckets cost `<= 4` Stage C texts total.
pub(super) fn perfect_essences_and_alloys_with_mode(
    ctx: &MoveContext,
    _mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    if ctx.is_crafted_full || ctx.pdb.is_empty() {
        return Vec::new();
    }
    let Some(slot_db) = ctx.pdb.slot_db(&ctx.parsed.slot_key) else {
        return Vec::new();
    };
    if slot_db.perfect_essence.is_empty() {
        return Vec::new();
    }

    let held = held_groups(ctx.parsed, None, ctx.pdb);
    let mut grouped: BTreeMap<&str, Vec<&EssenceMod>> = BTreeMap::new();
    for entry in &slot_db.perfect_essence {
        if entry.name.eq_ignore_ascii_case("Essence of the Abyss")
            || entry.name.eq_ignore_ascii_case("Essence of the Breach")
            || entry.name.eq_ignore_ascii_case("Essence of Horror")
        {
            continue;
        }
        grouped.entry(entry.name.as_str()).or_default().push(entry);
    }
    if grouped.is_empty() {
        return Vec::new();
    }

    // Precompute average `1 / removed_factor` for unfractured Prefixes and Suffixes once (`O(6)`).
    let avg_rem_mult = |side: &Side| -> f64 {
        if side.unfractured.is_empty() {
            return 0.0;
        }
        let sum: f64 = side
            .unfractured
            .iter()
            .map(|&i| 1.0 / ctx.mod_factor(i).clamp(0.5, 25.0))
            .sum();
        sum / (side.unfractured.len() as f64)
    };
    let rem_mult_p = avg_rem_mult(&ctx.prefixes);
    let rem_mult_s = avg_rem_mult(&ctx.suffixes);

    // 4 disjoint buckets: 0 = same_p, 1 = same_s, 2 = cross_p, 3 = cross_s
    let mut winners: [Option<EssenceBucketWinner>; 4] = [None, None, None, None];
    let sin_cryst = ctx.prices.price_div("Omen of Sinistral Crystallisation");
    let dex_cryst = ctx.prices.price_div("Omen of Dextral Crystallisation");
    let mod_baseline = PoolModBaseline::build(ctx.parsed, ctx.model, ctx.overrides);

    for (name, entries) in grouped {
        let Some(ess_div) = ctx.prices.price_div(name) else {
            continue;
        };
        let is_alloy = entries.iter().any(|e| e.is_alloy);
        let mut target_is_prefix_opt: Option<bool> = None;
        let mut variants: Vec<String> = Vec::new();
        let mut seen_texts: HashSet<String> = HashSet::new();

        for e in &entries {
            if !e.family.is_empty() && held.iter().any(|h| shares_group(h, &e.family)) {
                continue;
            }
            let txt = render_essence_variant_text(e);
            if txt.is_empty() {
                continue;
            }
            if seen_texts.insert(txt.to_ascii_lowercase()) {
                if target_is_prefix_opt.is_none() {
                    target_is_prefix_opt = Some(e.side.eq_ignore_ascii_case("prefix"));
                }
                variants.push(txt);
            }
        }
        let Some(target_is_prefix) = target_is_prefix_opt else {
            continue;
        };
        if variants.is_empty() {
            continue;
        }

        let avg_added_mult: f64 = variants
            .iter()
            .map(|v| {
                estimate_mod_value_div_cached(
                    ctx.parsed,
                    v,
                    1,
                    ctx.root_div,
                    ctx.model,
                    ctx.overrides,
                    &mod_baseline,
                ) / ctx.root_div.max(0.01)
            })
            .sum::<f64>()
            / (variants.len() as f64);

        let (target_side, other_side, rem_same, rem_other) = if target_is_prefix {
            (&ctx.prefixes, &ctx.suffixes, rem_mult_p, rem_mult_s)
        } else {
            (&ctx.suffixes, &ctx.prefixes, rem_mult_s, rem_mult_p)
        };

        let mut consider = |bucket: usize,
                            is_cross_side: bool,
                            rem_mult: f64,
                            omen_name: Option<&'static str>,
                            omen_div: f64| {
            let cost_div = round_4dp(ess_div + omen_div);
            let est_gross = ctx.root_div * rem_mult * avg_added_mult;
            let est_net = est_gross - ctx.root_div - cost_div;
            if avg_added_mult <= 1.02 && est_net <= 0.0 {
                return;
            }
            let cand = EssenceBucketWinner {
                est_net,
                cost_div,
                name: name.to_string(),
                is_alloy,
                target_is_prefix,
                is_cross_side,
                omen_name,
                variants: variants.clone(),
            };
            let replace = match &winners[bucket] {
                None => true,
                Some(prev) => {
                    cand.est_net > prev.est_net + 1e-6
                        || ((cand.est_net - prev.est_net).abs() <= 1e-6
                            && (cand.cost_div < prev.cost_div - 1e-6
                                || ((cand.cost_div - prev.cost_div).abs() <= 1e-6
                                    && cand.name < prev.name)))
                }
            };
            if replace {
                winners[bucket] = Some(cand);
            }
        };

        // 1. Same-side (`same_p` / `same_s`)
        if !target_side.unfractured.is_empty() {
            let needs_omen = target_side.open_slots() > 0 && !other_side.unfractured.is_empty();
            let (omen_name, omen_div_opt) = if needs_omen {
                if target_is_prefix {
                    (Some("Omen of Sinistral Crystallisation"), sin_cryst)
                } else {
                    (Some("Omen of Dextral Crystallisation"), dex_cryst)
                }
            } else {
                (None, Some(0.0))
            };
            if let Some(omen_div) = omen_div_opt {
                let bucket = if target_is_prefix { 0 } else { 1 };
                consider(bucket, false, rem_same, omen_name, omen_div);
            }
        }

        // 2. Cross-side (`cross_p` / `cross_s`)
        if target_side.open_slots() > 0 && !other_side.unfractured.is_empty() {
            let needs_omen = !target_side.unfractured.is_empty();
            let (omen_name, omen_div_opt) = if needs_omen {
                if other_side.is_prefix() {
                    (Some("Omen of Sinistral Crystallisation"), sin_cryst)
                } else {
                    (Some("Omen of Dextral Crystallisation"), dex_cryst)
                }
            } else {
                (None, Some(0.0))
            };
            if let Some(omen_div) = omen_div_opt {
                let bucket = if target_is_prefix { 2 } else { 3 };
                consider(bucket, true, rem_other, omen_name, omen_div);
            }
        }
    }

    let mut moves = Vec::new();
    for winner in winners.into_iter().flatten() {
        let remove_side = if winner.is_cross_side {
            if winner.target_is_prefix {
                &ctx.suffixes
            } else {
                &ctx.prefixes
            }
        } else if winner.target_is_prefix {
            &ctx.prefixes
        } else {
            &ctx.suffixes
        };
        let target_side_title = if winner.target_is_prefix {
            "Prefix"
        } else {
            "Suffix"
        };

        let targets = &remove_side.unfractured;
        if targets.is_empty() {
            continue;
        }
        let factors: Vec<f64> = targets.iter().map(|&i| ctx.mod_factor(i)).collect();
        let has_unrev = targets.iter().any(|&i| is_unrevealed_mod(&ctx.parsed.mods[i]));
        let has_multi_local_weapon = poe2_craft_solver::is_attack_weapon_slot(ctx.slot_id)
            && targets
                .iter()
                .filter(|&&i| {
                    crate::craft_advisor::synth::mod_touches_local_weapon(&ctx.parsed.mods[i].text)
                })
                .count()
                >= 2;
        let has_multi_local_defence = (ctx.parsed.energy_shield > 0
            || ctx.parsed.evasion > 0
            || ctx.parsed.armour > 0)
            && targets
                .iter()
                .filter(|&&i| {
                    crate::craft_advisor::synth::mod_touches_local_defence(&ctx.parsed.mods[i].text)
                })
                .count()
                >= 2;
        let weakest = (0..factors.len())
            .min_by(|&a, &b| factors[a].total_cmp(&factors[b]))
            .unwrap_or(0);
        let use_anchor = !has_unrev
            && !has_multi_local_weapon
            && !has_multi_local_defence
            && !ctx.mod_factors.is_empty()
            && targets.len() >= 2;
        let snippet = |i: usize| short_mod_snippet(&ctx.parsed.mods[i].text);
        let m_count = winner.variants.len();
        let prob_each = 1.0 / ((targets.len() * m_count) as f64);

        let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(targets.len() * m_count);
        for var_text in &winner.variants {
            let var_snip = short_mod_snippet(var_text);
            let anchor_idx = outcomes.len() + weakest;
            for (pos, (&removed, &factor)) in targets.iter().zip(&factors).enumerate() {
                let rem_snip = snippet(removed);
                let label = if m_count > 1 {
                    format!("Deletes {rem_snip} -> {var_snip}")
                } else {
                    let kept: Vec<String> = remove_side
                        .held
                        .iter()
                        .filter(|&&j| j != removed)
                        .map(|&j| snippet(j))
                        .collect();
                    if kept.is_empty() {
                        format!("Deletes {rem_snip} -> {var_snip}")
                    } else {
                        format!("Deletes {rem_snip} (keeps {}) -> {var_snip}", kept.join(" + "))
                    }
                };
                outcomes.push(CandidateOutcome {
                    label,
                    prob: prob_each,
                    is_hit: factor <= 1.25,
                    synthesized_text: Some(remove_mod_and_add_with_side(
                        ctx.item_text,
                        ctx.parsed,
                        Some(removed),
                        Some(var_text),
                        Some(if winner.target_is_prefix { "prefix" } else { "suffix" }),
                        true,
                        false,
                        false,
                    )),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: (use_anchor && pos != weakest).then(|| {
                        OutcomeAlgebra::RelativeToAnchor {
                            anchor_outcome_idx: anchor_idx,
                            anchor_removed_factor: factors[weakest],
                            this_removed_factor: factor,
                        }
                    }),
                });
            }
        }

        let is_zero_risk = targets.len() == 1 && factors[0] <= 1.15;
        let move_id = match (winner.is_cross_side, winner.target_is_prefix) {
            (false, true) => "essence_perfect_p",
            (false, false) => "essence_perfect_s",
            (true, true) => "essence_cross_p",
            (true, false) => "essence_cross_s",
        };
        let badge = if winner.is_alloy { "ALLOY" } else { "ESSENCE" };
        let short_ess = winner
            .name
            .replace("Perfect Essence of ", "Perf. ")
            .replace("Essence of ", "");
        let (short_name, action_label, step) = match winner.omen_name {
            Some(omen) => {
                let omen_short = if omen.contains("Sinistral") {
                    "Sinistral Cryst"
                } else {
                    "Dextral Cryst"
                };
                if winner.is_cross_side {
                    (
                        format!("{omen_short} + {short_ess} (Cross)"),
                        format!(
                            "{omen} + {} (Cross-Side: removes {}, fills open {target_side_title})",
                            winner.name, remove_side.title
                        ),
                        format!(
                            "Activate {omen} + apply {} (removes {} at 0% risk to {target_side_title}es)",
                            winner.name, remove_side.title
                        ),
                    )
                } else {
                    (
                        format!("{omen_short} + {short_ess}"),
                        format!("{omen} + {}", winner.name),
                        format!(
                            "Activate {omen} + apply {} (removes {} only)",
                            winner.name, remove_side.title
                        ),
                    )
                }
            }
            None => {
                if winner.is_cross_side {
                    (
                        format!("{short_ess} (Cross)"),
                        format!(
                            "{} (0 Omen Cross-Side — removes {}, fills open {target_side_title})",
                            winner.name, remove_side.title
                        ),
                        format!(
                            "Apply {} directly (0 Omen: removes {}, fills open {target_side_title})",
                            winner.name, remove_side.title
                        ),
                    )
                } else {
                    (
                        short_ess,
                        format!("{} (0 Omen — {} side full)", winner.name, remove_side.title),
                        format!(
                            "Apply {} directly ({} full -> 0 Omen needed)",
                            winner.name, remove_side.title
                        ),
                    )
                }
            }
        };
        let mod_desc = if winner.variants.len() > 1 {
            format!("{} ({} variants)", winner.name, winner.variants.len())
        } else {
            short_mod_snippet(&winner.variants[0])
        };
        moves.push(CandidateMove {
            move_id: move_id.to_string(),
            short_name,
            action_label,
            badge: badge.to_string(),
            target_slot: removal_slot(ctx, remove_side),
            target_mod: format!("{} -> {mod_desc}", removes_one_of(remove_side)),
            cost_div: winner.cost_div,
            is_zero_risk,
            outcomes,
            plan_steps: vec![
                step,
                format!("Stamps {{ Crafted }} {mod_desc} (consumes Crafted mod cap)"),
            ],
            top_mod_odds: Vec::new(),
            ..Default::default()
        });
    }

    moves
}

/// `Essence of the Abyss` pre-Fracture odds boost (`1/5 -> 1/4`, or `1/6 -> 1/5`):
/// - Data-driven strictly from `slot_db.perfect_essence` (`name == "Essence of the Abyss"`,
///   `family == "EssenceAbyss"`, text `"Mark of the Abyssal Lord"`, stamps `{ Crafted }`).
/// - Because `Mark of the Abyssal Lord` CANNOT be fractured by `Fracturing Orb` (just like
///   Desecrated mods), replacing 1 weak mod on a 5- or 6-fracturable-mod unfractured Rare via
///   `Omen of Sinistral / Dextral Crystallisation + Essence of the Abyss` leaves `>= 4`
///   fracturable mods (`Fracturing Orb` stays legal!) and boosts Fracture odds (`20% -> 25%` on
///   5-mod items).
/// - Policy Iteration / Depth-2 Bellman Continuation automatically expands the resulting
///   `Mark of the Abyssal Lord` states into `fracturing_orb` (`1/4`).
pub(super) fn essence_of_the_abyss_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    if mode.is_continuation()
        || !ctx.is_rare
        || ctx.parsed.corrupted
        || ctx.has_veiled
        || ctx.is_crafted_full
        || ctx.pdb.is_empty()
    {
        return Vec::new();
    }
    let parsed = ctx.parsed;
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    if is_fractured
        || parsed
            .mods
            .iter()
            .any(|m| poe2_craft_solver::is_mark_of_the_abyssal_lord(&m.text))
    {
        return Vec::new();
    }
    let Some(slot_db) = ctx.pdb.slot_db(&parsed.slot_key) else {
        return Vec::new();
    };
    let abyss_entries: Vec<&EssenceMod> = slot_db
        .perfect_essence
        .iter()
        .filter(|e| e.name.eq_ignore_ascii_case("Essence of the Abyss"))
        .collect();
    if abyss_entries.is_empty() {
        return Vec::new();
    }
    let Some(abyss_div) = ctx.prices.price_div("Essence of the Abyss") else {
        return Vec::new();
    };
    // Only useful as a pre-Fracture setup when Fracturing Orb itself is priced.
    if ctx.prices.price_div("Fracturing Orb").is_none() {
        return Vec::new();
    }

    let fracturable: Vec<usize> = parsed
        .mods
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            !m.fractured
                && !m.desecrated
                && !is_unrevealed_mod(m)
                && !poe2_craft_solver::is_mark_of_the_abyssal_lord(&m.text)
        })
        .map(|(i, _)| i)
        .collect();
    // Need >= 5 fracturable mods so removing 1 fracturable mod leaves >= 4 (Fracturing Orb gate).
    if fracturable.len() < 5 {
        return Vec::new();
    }
    let is_keeper = |idx: usize| -> bool {
        let m = &parsed.mods[idx];
        m.tier == 1 || ctx.mod_factor(idx) >= 1.25
    };
    let is_weak = |idx: usize| -> bool {
        let (f, seen) = ctx.mod_factor_with_seen(idx);
        MoveContext::is_weak_mod_factor(parsed.mods[idx].tier, f, seen)
    };
    if !fracturable.iter().copied().any(is_keeper) || !fracturable.iter().copied().any(is_weak) {
        return Vec::new();
    }

    let n_before = fracturable.len();
    let n_after = n_before - 1;
    let snippet = |i: usize| short_mod_snippet(&parsed.mods[i].text);
    let mut moves = Vec::new();

    for (remove_side, other_side) in ctx.sides() {
        if remove_side.unfractured.is_empty() {
            continue;
        }
        let Some(entry_for_side) = abyss_entries
            .iter()
            .copied()
            .find(|e| e.side.eq_ignore_ascii_case(remove_side.key))
        else {
            continue;
        };
        let mark_text = render_essence_variant_text(entry_for_side);
        if mark_text.is_empty() {
            continue;
        }
        // Only emit on a side that actually holds at least one weak fracturable mod, and where at
        // least one keeper survives (either on `other_side` or among multiple mods on `remove_side`).
        let has_weak_fracturable_here = remove_side
            .unfractured
            .iter()
            .copied()
            .any(|i| fracturable.contains(&i) && is_weak(i));
        if !has_weak_fracturable_here {
            continue;
        }
        let has_keeper_outside_sole = fracturable.iter().copied().any(|i| {
            is_keeper(i) && (remove_side.unfractured.len() > 1 || remove_side.unfractured[0] != i)
        });
        if !has_keeper_outside_sole {
            continue;
        }

        // Because `Essence of the Abyss` has both Prefix and Suffix forms, whenever `other_side`
        // also has unfractured mods we use directional Crystallisation to protect `other_side`.
        let needs_omen = !other_side.unfractured.is_empty();
        let (omen_name, omen_div) = if needs_omen {
            let nm = if remove_side.is_prefix() {
                "Omen of Sinistral Crystallisation"
            } else {
                "Omen of Dextral Crystallisation"
            };
            let Some(od) = ctx.prices.price_div(nm) else {
                continue;
            };
            (Some(nm), od)
        } else {
            (None, 0.0)
        };

        let targets = &remove_side.unfractured;
        let prob_each = 1.0 / (targets.len() as f64);
        let outcomes: Vec<CandidateOutcome> = targets
            .iter()
            .map(|&removed| {
                let rem_snip = snippet(removed);
                let factor = ctx.mod_factor(removed);
                let kept: Vec<String> = remove_side
                    .held
                    .iter()
                    .filter(|&&j| j != removed)
                    .map(|&j| snippet(j))
                    .collect();
                let label = if kept.is_empty() {
                    format!("Abyss deletes {rem_snip} -> {mark_text} (1/{n_after} Frac)")
                } else {
                    format!(
                        "Abyss deletes {rem_snip} (keeps {}) -> {mark_text} (1/{n_after} Frac)",
                        kept.join(" + ")
                    )
                };
                CandidateOutcome {
                    label,
                    prob: prob_each,
                    is_hit: factor <= 1.25 && fracturable.contains(&removed),
                    synthesized_text: Some(remove_mod_and_add_with_side(
                        ctx.item_text,
                        parsed,
                        Some(removed),
                        Some(&mark_text),
                        Some(remove_side.key),
                        true,
                        false,
                        false,
                    )),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                }
            })
            .collect();

        let is_zero_risk = targets
            .iter()
            .all(|&i| ctx.mod_factor(i) <= 1.15 && !is_keeper(i));
        let move_id = if remove_side.is_prefix() {
            "essence_abyss_p"
        } else {
            "essence_abyss_s"
        };
        let (short_name, action_label, step) = match omen_name {
            Some(omen) => {
                let omen_short = if remove_side.is_prefix() {
                    "Sinistral Cryst"
                } else {
                    "Dextral Cryst"
                };
                (
                    format!("{omen_short} + Abyss (1/{n_before}->1/{n_after})"),
                    format!(
                        "{omen} + Essence of the Abyss (boosts Fracture odds 1/{n_before} -> 1/{n_after}; protects {}s)",
                        other_side.title
                    ),
                    format!(
                        "Activate {omen} + apply Essence of the Abyss (removes {} -> {mark_text}, non-fracturable)",
                        remove_side.title
                    ),
                )
            }
            None => (
                format!("Essence of the Abyss (1/{n_before}->1/{n_after})"),
                format!(
                    "Essence of the Abyss (0 Omen — boosts Fracture odds 1/{n_before} -> 1/{n_after})"
                ),
                format!(
                    "Apply Essence of the Abyss directly (removes {} -> {mark_text}, non-fracturable)",
                    remove_side.title
                ),
            ),
        };
        moves.push(CandidateMove {
            move_id: move_id.to_string(),
            short_name,
            action_label,
            badge: "ABYSS".to_string(),
            target_slot: removal_slot(ctx, remove_side),
            target_mod: format!(
                "{} -> {mark_text} (1/{n_before} -> 1/{n_after} Frac)",
                removes_one_of(remove_side)
            ),
            cost_div: round_4dp(abyss_div + omen_div),
            is_zero_risk,
            outcomes,
            plan_steps: vec![
                step,
                format!(
                    "Follow up with Fracturing Orb at 1/{n_after} ({:.1}% vs {:.1}% before — {mark_text} cannot be fractured)",
                    100.0 / (n_after as f64),
                    100.0 / (n_before as f64),
                ),
            ],
            top_mod_odds: Vec::new(),
            ..Default::default()
        });
    }

    moves
}

/// Socket `Astrid's Creativity` permanently into 1 rune socket (consumes 1 Iron Rune slot in
/// exchange for raising the Crafted mod cap from 1 -> 2), letting Policy Iteration automatically
/// value the resulting 2nd Perfect Essence / Verisium Alloy continuation on `s'`.
pub(super) fn socket_astrid(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Option<CandidateMove> {
    if mode.is_continuation()
        || !ctx.is_rare
        || ctx.parsed.corrupted
        || ctx.has_veiled
        || ctx.parsed.has_jewel_socket_rune
        || ctx.meta.sockets < 1
        || ctx.state.eff_astrids_rune_sockets(&ctx.meta) > 0
        || ctx.crafted_cap != 1
        || ctx.pdb.is_empty()
    {
        return None;
    }
    let crafted_cnt = ctx.parsed.mods.iter().filter(|m| m.crafted).count() as u8;
    if crafted_cnt != 1 {
        return None;
    }
    let astrid_div = ctx.prices.price_div("Astrid's Creativity")?;
    let slot_db = ctx.pdb.slot_db(&ctx.parsed.slot_key)?;
    if slot_db.perfect_essence.is_empty() {
        return None;
    }

    let is_fractured =
        ctx.parsed.fractured_item || ctx.parsed.mods.iter().any(|m| m.fractured);
    let held = held_groups(ctx.parsed, None, ctx.pdb);
    let non_crafted_p: Vec<usize> = ctx
        .prefixes
        .unfractured
        .iter()
        .copied()
        .filter(|&i| !ctx.parsed.mods[i].crafted)
        .collect();
    let non_crafted_s: Vec<usize> = ctx
        .suffixes
        .unfractured
        .iter()
        .copied()
        .filter(|&i| !ctx.parsed.mods[i].crafted)
        .collect();
    if non_crafted_p.is_empty() && non_crafted_s.is_empty() {
        return None;
    }

    let avg_non_crafted_rem = |idxs: &[usize]| -> f64 {
        if idxs.is_empty() {
            return 0.0;
        }
        idxs.iter()
            .map(|&i| 1.0 / ctx.mod_factor(i).clamp(0.5, 25.0))
            .sum::<f64>()
            / (idxs.len() as f64)
    };
    let rem_p = avg_non_crafted_rem(&non_crafted_p);
    let rem_s = avg_non_crafted_rem(&non_crafted_s);

    let mut grouped: BTreeMap<&str, Vec<&EssenceMod>> = BTreeMap::new();
    for entry in &slot_db.perfect_essence {
        if entry.name.eq_ignore_ascii_case("Essence of the Abyss") {
            continue;
        }
        if entry.name.eq_ignore_ascii_case("Essence of the Breach")
            && (is_fractured || has_max_quality_mod(ctx.parsed))
        {
            continue;
        }
        if entry.name.eq_ignore_ascii_case("Essence of Horror")
            && (has_horror_mod(ctx.parsed)
                || ctx.parsed.sockets < 2
                || !matches!(ctx.slot_id, SLOT_GLOVES | SLOT_BOOTS))
        {
            continue;
        }
        grouped.entry(entry.name.as_str()).or_default().push(entry);
    }

    let mod_baseline = PoolModBaseline::build(ctx.parsed, ctx.model, ctx.overrides);
    let mut best_2nd: Option<(f64, String)> = None;
    for (name, entries) in grouped {
        let Some(ess_div) = ctx.prices.price_div(name) else {
            continue;
        };
        let mut target_is_prefix_opt: Option<bool> = None;
        let mut variants: Vec<String> = Vec::new();
        for e in &entries {
            if !e.family.is_empty() && held.iter().any(|h| shares_group(h, &e.family)) {
                continue;
            }
            let txt = render_essence_variant_text(e);
            if !txt.is_empty() {
                if target_is_prefix_opt.is_none() {
                    target_is_prefix_opt = Some(e.side.eq_ignore_ascii_case("prefix"));
                }
                variants.push(txt);
            }
        }
        let Some(target_is_prefix) = target_is_prefix_opt else {
            continue;
        };
        if variants.is_empty() {
            continue;
        }
        let (nc_same, nc_other, open_same, rem_same, rem_other) = if target_is_prefix {
            (&non_crafted_p, &non_crafted_s, ctx.prefixes.open_slots(), rem_p, rem_s)
        } else {
            (&non_crafted_s, &non_crafted_p, ctx.suffixes.open_slots(), rem_s, rem_p)
        };
        let best_rem = if !nc_same.is_empty() && open_same > 0 && !nc_other.is_empty() {
            rem_same.max(rem_other)
        } else if !nc_same.is_empty() {
            rem_same
        } else if open_same > 0 && !nc_other.is_empty() {
            rem_other
        } else {
            continue;
        };
        let avg_added_mult: f64 = variants
            .iter()
            .map(|v| {
                estimate_mod_value_div_cached(
                    ctx.parsed,
                    v,
                    1,
                    ctx.root_div,
                    ctx.model,
                    ctx.overrides,
                    &mod_baseline,
                ) / ctx.root_div.max(0.01)
            })
            .sum::<f64>()
            / (variants.len() as f64);
        let lift = ctx.root_div * best_rem * avg_added_mult - ctx.root_div - ess_div;
        if best_2nd.as_ref().is_none_or(|(b, _)| lift > *b) {
            best_2nd = Some((lift, name.to_string()));
        }
    }

    let (best_lift, best_ess_name) = best_2nd?;
    if best_lift <= 0.5 * astrid_div {
        return None;
    }

    let after_astrid = socket_astrids_creativity(ctx.item_text, ctx.parsed);
    Some(CandidateMove {
        move_id: "socket_astrid".to_string(),
        short_name: "Socket Astrid's Creativity".to_string(),
        action_label: format!(
            "Socket Astrid's Creativity (1 rune socket -> unlocks 2nd Crafted mod, e.g. {best_ess_name})"
        ),
        badge: "ASTRID".to_string(),
        target_slot: "Socket".to_string(),
        target_mod: format!("Crafted cap 1 -> 2 (enables {best_ess_name})"),
        cost_div: round_4dp(astrid_div),
        is_zero_risk: false,
        outcomes: vec![CandidateOutcome::certain(
            format!("Socket Astrid's Creativity (Crafted cap 1 -> 2; enables {best_ess_name})"),
            Some(after_astrid),
        )],
        plan_steps: vec![
            "Socket Astrid's Creativity permanently into 1 rune socket (consumes 1 Iron Rune slot)"
                .to_string(),
            format!(
                "Follow up with 2nd Crafted Essence/Alloy (e.g. {best_ess_name}) without overwriting existing Crafted mod"
            ),
        ],
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}
