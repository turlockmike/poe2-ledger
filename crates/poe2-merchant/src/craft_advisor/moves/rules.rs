//! What the game lets an item take, and which currency fits its slot.

use super::MoveContext;
use crate::craft_advisor::synth::{
    build_catalyzed_parsed_item, catalyst_name_for_quality_kind, detect_existing_catalyst_kind,
    mod_matches_catalyst_kind, quality_kind_for_catalyst_name, set_catalyst_quality_with_db,
    strip_inline_roll_ranges, unscale_mod_numbers,
};
use poe2_craft_solver::estimates::expected_catalysts_for_quality_and_rarity;
use poe2_craft_solver::solver::CATALYST_SPECS;
use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWEL, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, SLOT_AMULET, SLOT_BELT,
    SLOT_BODY, SLOT_BOOTS, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_RING, slot_category,
    slot_key_to_id,
};
use poe2_craft_solver::{ParsedItem, ParsedMod, SolverPrices};

fn first_number(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = text[start..i].parse::<f64>() {
                return v;
            }
        }
        i += 1;
    }
    0.0
}

/// Effective modifier level for `Omen of Whittling` targeting, matching
/// `poe2-craft-solver/src/orbs/removal.rs:21-65`:
/// - Crafted modifiers with `ilvl == 0` act as effective `ilvl == 1` (Whittle-magnet).
/// - Non-crafted modifiers with `ilvl == 0` return `None` (unknown level -> bail conservatively).
pub(crate) fn whittling_effective_ilvl(m: &ParsedMod) -> Option<u8> {
    if m.ilvl == 0 {
        if m.crafted { Some(1) } else { None }
    } else {
        Some(m.ilvl)
    }
}

/// The mods an `Omen of Whittling` (optionally paired with `Omen of Sinistral / Dextral Erasure`
/// via `side_filter`) can remove: the unfractured, non-veiled modifiers on `side_filter` with the
/// lowest effective modifier level, at random.
///
/// Empty when any eligible modifier has an unknown level (`ilvl == 0 && !crafted`), matching
/// `poe2-craft-solver/src/orbs/removal.rs:21-65` so the wrong mod is never named.
pub(crate) fn whittling_targets_on_side(
    parsed: &ParsedItem,
    side_filter: Option<&str>,
) -> Vec<usize> {
    let mut open: Vec<(usize, u8)> = Vec::with_capacity(parsed.mods.len());
    let mut lowest = u8::MAX;
    for (i, m) in parsed.mods.iter().enumerate() {
        if m.fractured || is_unrevealed_desecrated_mod(m) {
            continue;
        }
        if let Some(side) = side_filter
            && !m.side.eq_ignore_ascii_case(side)
        {
            continue;
        }
        let Some(eff_il) = whittling_effective_ilvl(m) else {
            return Vec::new();
        };
        if eff_il < lowest {
            lowest = eff_il;
        }
        open.push((i, eff_il));
    }
    if lowest == u8::MAX {
        return Vec::new();
    }
    open.into_iter()
        .filter(|&(_, ilvl)| ilvl == lowest)
        .map(|(i, _)| i)
        .collect()
}

/// The mods an Omen of Whittling can remove: the unfractured ones with the lowest modifier level, at random.
/// Empty when a level is unknown, because the wrong mod could then be named.
#[allow(dead_code)]
pub(crate) fn whittling_targets(parsed: &ParsedItem) -> Vec<usize> {
    whittling_targets_on_side(parsed, None)
}

/// True when a single prefix modifier line in `m` exceeds the slot's single-mod `%ES` cap
/// (`> 100%` on Gloves/Boots/Helmet/Focus, or `> 110%` on Body Armour), proving it is a merged
/// plain `Ctrl+C` hybrid+pure `%ES` line where applying a Forgemark risks removing two mods at
/// once.
///
/// On `Ctrl+Alt+C` pastes, each modifier has its own `{ Prefix Modifier ... }` header so separate
/// pure `%ES` (`59%`) and hybrid `%ES + Mana` (`39%`) prefixes stay distinct and individually
/// targetable, and Suffix lines like `% increased Energy Shield Recharge Rate` are never counted.
pub(super) fn is_merged_es_prefix_mod(m: &ParsedMod, slot_id: u8) -> bool {
    if !matches!(
        slot_id,
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_BODY | SLOT_FOCUS
    ) {
        return false;
    }
    if !m.side.eq_ignore_ascii_case("prefix") {
        return false;
    }
    let threshold = if slot_id == SLOT_BODY { 110.0 } else { 100.0 };
    for part in m.text.split(" + ").flat_map(str::lines) {
        let low = part.to_ascii_lowercase();
        if low.contains("bonded:")
            || low.contains("(rune)")
            || low.contains("minions")
            || low.contains("recharge")
        {
            continue;
        }
        if (low.contains("% increased energy shield")
            || (low.contains("increased") && low.contains("energy shield")))
            && first_number(&low) > threshold
        {
            return true;
        }
    }
    false
}

/// True when `parsed` exhibits the PoE2 Combined Hybrid `%ES` game-mechanic trap: a single
/// unsplit explicit `%ES` prefix line exceeds the slot's single-mod `%ES` cap (`> 100%` on
/// Gloves/Boots/Helmet/Focus, or `> 110%` on Body Armour), as occurs on plain `Ctrl+C` pastes
/// where PoE2 merges pure `%ES` and hybrid `%ES` into one line.
pub fn is_combined_hybrid_es_trap(parsed: &ParsedItem) -> bool {
    let slot_id = slot_key_to_id(&parsed.slot_key);
    parsed
        .mods
        .iter()
        .any(|m| is_merged_es_prefix_mod(m, slot_id))
}

/// True when a parsed modifier is an unrevealed Desecrated Prefix/Suffix placeholder
/// (not a revealed Desecrated modifier and not a Forgemark/Bloodmark veil).
pub(super) fn is_unrevealed_desecrated_mod(m: &ParsedMod) -> bool {
    let low = m.text.to_ascii_lowercase();
    let name_low = m.name.to_ascii_lowercase();
    if low.contains("forgemark") || low.contains("bloodmark") {
        return false;
    }
    low.contains("desecrated prefix")
        || low.contains("desecrated suffix")
        || low.contains("desecrated modifier")
        || low.contains("veiled prefix")
        || low.contains("veiled suffix")
        || low.contains("veiled modifier")
        || low.contains("unrevealed desecrated")
        || name_low == "veiled"
        || name_low == "of the veil"
}

/// True when a parsed modifier is ANY unrevealed veil (Desecrated, Forgemark, or Bloodmark).
/// Forgemarks, Bloodvials, and Fracturing Orbs must NEVER target or count an unrevealed modifier.
pub(super) fn is_unrevealed_mod(m: &ParsedMod) -> bool {
    if is_unrevealed_desecrated_mod(m) {
        return true;
    }
    let low = m.text.to_ascii_lowercase();
    low.contains("forgemark")
        || low.contains("bloodmark")
        || low.contains("unrevealed")
        || low.contains("incurable hide")
        || low.contains("undying hide")
        || low.contains("scarlet hide")
        || low.contains("auric gold")
        || low.contains("eternal gold")
        || low.contains("vermilion gold")
        || low.contains("sanguine iron")
        || low.contains("sovereign iron")
        || low.contains("crimson iron")
        || low.contains("raw bloodstone")
}

/// Classification of one pending unrevealed Forgemark or Bloodmark modifier on an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingMarkKind {
    /// Conquerors Bloodvial / Bloodstone (`poe2db_1_0.json` `bloodmark` table filtered by tag).
    Bloodmark {
        tag: &'static str,
        label: &'static str,
    },
    /// Ordinary Forgemark (Base `min_ilvl = 1`, Greater `min_ilvl = 35`, Perfect `min_ilvl = 50`,
    /// or Jewel `min_ilvl = 1`).
    Forgemark { min_ilvl: u8 },
}

/// Classify a parsed modifier if it is a pending unrevealed Forgemark or Bloodmark veil.
/// Never matches already-fractured revealed modifiers or unrevealed Desecrated veils.
pub(super) fn classify_pending_mark(m: &ParsedMod, category: u8) -> Option<PendingMarkKind> {
    if m.fractured || is_unrevealed_desecrated_mod(m) {
        return None;
    }
    let low = m.text.to_ascii_lowercase();
    let name_low = m.name.to_ascii_lowercase();
    if low.contains("bloodmarked by sevira") || low.contains("bloodstone of sevira") {
        let tag = if category == CAT_JEWEL {
            "conquerors_vampire_jewel_mod"
        } else {
            "conquerors_vampire_mod"
        };
        return Some(PendingMarkKind::Bloodmark {
            tag,
            label: "Bloodmark (Sevira)",
        });
    }
    if low.contains("bloodmarked by eldra") {
        return Some(PendingMarkKind::Bloodmark {
            tag: "conquerors_ezomyte_mod",
            label: "Bloodmark (Eldra)",
        });
    }
    if low.contains("bloodmarked by rithva") {
        return Some(PendingMarkKind::Bloodmark {
            tag: "conquerors_maraketh_mod",
            label: "Bloodmark (Rithva)",
        });
    }
    if low.contains("bloodmarked by komaki") {
        return Some(PendingMarkKind::Bloodmark {
            tag: "conquerors_karui_mod",
            label: "Bloodmark (Komaki)",
        });
    }
    if low.contains("bloodmark") || name_low == "bloodmarked" {
        return Some(PendingMarkKind::Bloodmark {
            tag: "",
            label: "Bloodmark",
        });
    }
    if low.contains("perfect forgemark")
        || low.contains("undying hide")
        || low.contains("eternal gold")
        || low.contains("sovereign iron")
    {
        return Some(PendingMarkKind::Forgemark { min_ilvl: 50 });
    }
    if low.contains("scarlet hide")
        || low.contains("vermilion gold")
        || low.contains("crimson iron")
        || low.contains("raw bloodstone")
    {
        return Some(PendingMarkKind::Forgemark { min_ilvl: 1 });
    }
    if low.contains("forgemark")
        || low.contains("incurable hide")
        || low.contains("auric gold")
        || low.contains("sanguine iron")
        || name_low == "forgemarked"
    {
        let min_ilvl = if category == CAT_JEWEL { 1 } else { 35 };
        return Some(PendingMarkKind::Forgemark { min_ilvl });
    }
    None
}

/// Count how many pending unrevealed Forgemark / Bloodmark modifiers the item currently holds.
pub(super) fn count_pending_forgemarks_or_bloodmarks(parsed: &ParsedItem, category: u8) -> usize {
    parsed
        .mods
        .iter()
        .filter(|m| classify_pending_mark(m, category).is_some())
        .count()
}

/// True when the item already holds a pending unrevealed Bloodmark modifier (`Bloodmarked by
/// Eldra/Rithva/Sevira/Komaki` or `Bloodstone of Sevira`). PoE2 1.0.1 caps items at **1 Bloodmark**
/// (you may still stack additional ordinary Forgemarks before Reveal, never a 2nd Bloodvial).
pub(super) fn has_pending_bloodmark(parsed: &ParsedItem, category: u8) -> bool {
    parsed.mods.iter().any(|m| {
        matches!(
            classify_pending_mark(m, category),
            Some(PendingMarkKind::Bloodmark { .. })
        )
    })
}

/// True when the item's post-`Item Level:` modifier text contains a pending Forgemark or Bloodmark
/// veil (which must be revealed at the Reforging Bench before further crafting).
pub(super) fn has_pending_forgemark_or_bloodmark(item_text: &str) -> bool {
    let mut after_ilvl = false;
    for raw in item_text.lines() {
        let t = raw.trim();
        if t.starts_with("Item Level:") {
            after_ilvl = true;
            continue;
        }
        if !after_ilvl || t.is_empty() {
            continue;
        }
        let low = t.to_ascii_lowercase();
        if low.contains("forgemark") || low.contains("bloodmark") {
            return true;
        }
    }
    false
}

/// True iff `m` is a revealed, unfractured Desecrated hybrid `<Fire|Cold|Lightning> and Chaos
/// Resistances` suffix (eligible for `Void Flux` -> pure Chaos Res and `Blazing`/`Chilling`/
/// `Crackling Flux` -> same-tier different element + Chaos Res in PoE2 1.0).
pub(super) fn is_hybrid_ele_chaos_res_suffix(m: &ParsedMod) -> bool {
    if m.side != "suffix" || m.fractured || m.crafted {
        return false;
    }
    let low = m.text.to_ascii_lowercase();
    if low.contains("minions") || low.contains("all elemental") {
        return false;
    }
    low.contains("to fire and chaos resistances")
        || low.contains("to cold and chaos resistances")
        || low.contains("to lightning and chaos resistances")
}

/// Game-rule check for Void Flux eligibility: explicit non-fractured, non-crafted single Elemental
/// Resistance suffix OR revealed Desecrated hybrid `<Ele> and Chaos Resistances` suffix (verified
/// live in PoE2 1.0: `Void Flux` converts T1 `Lightning and Chaos` into T1 pure `Chaos Resistance`).
pub(super) fn is_single_ele_res_suffix(m: &ParsedMod) -> bool {
    if is_hybrid_ele_chaos_res_suffix(m) {
        return true;
    }
    if m.side != "suffix" || m.fractured || m.crafted || m.desecrated {
        return false;
    }
    let low = m.text.to_ascii_lowercase();
    if low.contains("minions") || low.contains("all elemental") || low.contains("chaos") {
        return false;
    }
    low.contains("to fire resistance")
        || low.contains("to cold resistance")
        || low.contains("to lightning resistance")
}

/// Game-rule check for Void Flux: item must have zero explicit Chaos Resistance.
pub(super) fn has_explicit_chaos_res(parsed: &ParsedItem) -> bool {
    parsed.mods.iter().any(|m| {
        let low = m.text.to_ascii_lowercase();
        !low.contains("minions") && low.contains("to chaos resistance")
    })
}

pub(super) fn has_horror_mod(parsed: &ParsedItem) -> bool {
    parsed.mods.iter().any(|m| {
        let low = m.text.to_ascii_lowercase();
        low.contains("effect of socketed augment") || low.contains("effect of socketed items")
    })
}

pub(super) fn has_max_quality_mod(parsed: &ParsedItem) -> bool {
    parsed
        .mods
        .iter()
        .any(|m| m.text.to_ascii_lowercase().contains("to maximum quality"))
}

fn is_breach_ring(parsed: &ParsedItem) -> bool {
    parsed
        .base_type
        .to_ascii_lowercase()
        .contains("breach ring")
}

/// Compute the exact PoE2 1.0.1 Catalyst tag bitmask (`CAT_TAG_*`) for an explicit or implicit
/// modifier line, reading `poe2db_1_0.json` `catalyst_mask` FIRST and falling back to the 13
/// canonical `CATALYST_SPECS` kinds ONLY when the modifier is absent from the loaded database
/// (e.g. `Poe2Db::empty()` in unit tests).
fn mod_catalyst_mask_data_driven(
    ctx: &MoveContext,
    side: &str,
    name: &str,
    text: &str,
    desecrated: bool,
) -> u16 {
    let low = text.to_ascii_lowercase();
    if low.contains("to maximum quality")
        || low.contains("maximum quality is")
        || low.contains("effect of socketed")
        || low.starts_with("allocates ")
        || low.starts_with("grants skill:")
    {
        return 0;
    }
    if let Some(mask) =
        ctx.pdb
            .lookup_mod_catalyst_mask_opt(&ctx.parsed.slot_key, side, name, text, desecrated)
    {
        return mask;
    }
    let mut mask = 0u16;
    for &(tag_bit, cat_name) in CATALYST_SPECS {
        if let Some(kind) = quality_kind_for_catalyst_name(cat_name)
            && mod_matches_catalyst_kind(text, kind)
        {
            mask |= tag_bit;
        }
    }
    mask
}

/// Compute `(min_q_for_max_scaling, has_low_int_breakpoint)` for a single unscaled base modifier
/// line at quality ceiling `max_q` under PoE2's exact `floor(v * (100 + q) / 100)` rule.
///
/// Returns `None` when `max_q` fails to increase a single numeric roll on the modifier (for
/// example `+3 to Level of all ... Skills` at `Q20%`, where `floor(3 * 120 / 100) == 3`).
fn minimal_quality_for_mod_line(base_line: &str, max_q: u8) -> Option<(u8, bool)> {
    if max_q == 0 {
        return None;
    }
    let clean = strip_inline_roll_ranges(base_line);
    let bytes = clean.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut req_q = 0u8;
    let mut has_low_int_jump = false;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n && (bytes[i].is_ascii_digit() || (!has_dot && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    has_dot = true;
                }
                i += 1;
            }
            let num_str = &clean[start..i];
            if has_dot {
                if let Ok(v) = num_str.parse::<f64>()
                    && v > 0.0
                {
                    let base_tenths = (v * 10.0 + 1e-9).floor() as i64;
                    let max_tenths =
                        ((v * (1.0 + f64::from(max_q) * 0.01)) * 10.0 + 1e-9).floor() as i64;
                    if max_tenths > base_tenths {
                        req_q = max_q;
                    }
                }
            } else if let Ok(v) = num_str.parse::<i64>()
                && v > 0
            {
                let s_max = (v * (100 + i64::from(max_q))) / 100;
                if s_max > v {
                    let q_needed = ((s_max * 100 + v - 1) / v - 100)
                        .clamp(1, i64::from(max_q)) as u8;
                    req_q = req_q.max(q_needed);
                    if v <= 5 {
                        has_low_int_jump = true;
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    (req_q > 0).then_some((req_q, has_low_int_jump))
}

/// Pure data-driven PoE2 1.0.1 Jewellery Catalyst selector across ALL 13 canonical `CATALYST_SPECS`:
/// - Determines matching explicit & implicit modifiers directly from `poe2db_1_0.json` `catalyst_mask`.
/// - Derives exact integer-floor quality breakpoints (e.g. `Q34%` for `+3 -> +4` at `max_q >= 40`)
///   purely from `floor(v * (100 + q) / 100)` arithmetic.
/// - Evaluates every priced matching catalyst via `ctx.model.predict_item_local_scalar(...)` minus
///   exact live catalyst cost (with pure data-driven tie-breaking when the model is cold-start),
///   returning `(catalyst_name, catalyst_quality_kind, target_q, label)`.
pub(super) fn detect_jewellery_catalyst_plan(
    ctx: &MoveContext,
    will_have_max_q20: bool,
) -> Option<(&'static str, &'static str, u8, String)> {
    let parsed = ctx.parsed;
    if !matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET) {
        return None;
    }
    let breach_base = is_breach_ring(parsed);
    let max_q: u8 = if breach_base && will_have_max_q20 {
        60
    } else if breach_base || will_have_max_q20 {
        40
    } else {
        20
    };

    let existing_kind = detect_existing_catalyst_kind(ctx.item_text);
    let existing_cat = existing_kind
        .as_deref()
        .and_then(catalyst_name_for_quality_kind);
    let existing_tag = existing_kind
        .as_deref()
        .map_or(0, crate::craft_advisor::synth::catalyst_tag_for_quality_kind);

    let mut all_mask = 0u16;
    let mut mod_masks: Vec<(usize, u16)> = Vec::with_capacity(parsed.mods.len());
    for (idx, m) in parsed.mods.iter().enumerate() {
        if is_unrevealed_mod(m) {
            continue;
        }
        let mask = mod_catalyst_mask_data_driven(ctx, &m.side, &m.name, &m.text, m.desecrated);
        if mask != 0 {
            all_mask |= mask;
            mod_masks.push((idx, mask));
        }
    }
    let mut imp_masks: Vec<(usize, u16)> = Vec::with_capacity(parsed.implicits.len());
    for (idx, imp) in parsed.implicits.iter().enumerate() {
        let mask = mod_catalyst_mask_data_driven(ctx, "", "", imp, false);
        if mask != 0 {
            all_mask |= mask;
            imp_masks.push((idx, mask));
        }
    }
    if all_mask == 0 {
        return None;
    }

    let epd = ctx.prices.effective_epd();
    let needs_text_for_synergy = !ctx.overrides.synergy_rules.is_empty();
    let base_text_ref = if needs_text_for_synergy { ctx.item_text } else { "" };
    let base_pred = ctx.model.predict_item_local_scalar(
        ctx.overrides,
        &parsed.slot_key,
        &parsed.base_type,
        base_text_ref,
        parsed,
        epd,
    );
    let has_trained_model = base_pred.is_finite() && base_pred > 0.0;

    let mut best: Option<(f64, f64, usize, f64, &'static str, &'static str, u8)> = None;

    for &(tag_bit, cat_name) in CATALYST_SPECS {
        if (all_mask & tag_bit) == 0 {
            continue;
        }
        let Some(unit_div) = ctx.prices.price_div(cat_name) else {
            continue;
        };
        let Some(kind) = quality_kind_for_catalyst_name(cat_name) else {
            continue;
        };

        let same_kind = existing_cat == Some(cat_name)
            || existing_kind
                .as_deref()
                .is_some_and(|k| k.eq_ignore_ascii_case(kind));

        // Compute exact PoE2 integer-floor minimal quality & data-driven matching statistics.
        let mut max_req_q = 0u8;
        let mut low_int_req_q = 0u8;
        let mut any_explicit_gain = false;
        let mut match_count = 0usize;
        let mut cold_score = 0.0_f64;

        for &(mod_idx, mask) in &mod_masks {
            if (mask & tag_bit) == 0 {
                continue;
            }
            let m = &parsed.mods[mod_idx];
            let base_line = if m.quality_inc_pct == 0
                && m.quality_dec_pct == 0
                && parsed.quality > 0
                && existing_tag != 0
                && (mask & existing_tag) != 0
            {
                unscale_mod_numbers(&m.text, parsed.quality)
            } else {
                m.text.clone()
            };
            if let Some((q_req, low_int)) = minimal_quality_for_mod_line(&base_line, max_q) {
                any_explicit_gain = true;
                max_req_q = max_req_q.max(q_req);
                if low_int {
                    low_int_req_q = low_int_req_q.max(q_req);
                }
                match_count += 1;
                let factor = ctx.mod_factor(mod_idx).clamp(0.5, 25.0);
                let tier_bonus = if m.tier == 1 { 0.20 } else { 0.0 };
                let int_jump_bonus = if low_int { 1.50 } else { 0.0 };
                cold_score += factor + tier_bonus + int_jump_bonus;
            }
        }
        let mut imp_gain_count = 0usize;
        for &(imp_idx, mask) in &imp_masks {
            if (mask & tag_bit) == 0 {
                continue;
            }
            let imp_text = &parsed.implicits[imp_idx];
            let base_imp = if parsed.quality > 0
                && existing_tag != 0
                && (mask & existing_tag) != 0
            {
                unscale_mod_numbers(imp_text, parsed.quality)
            } else {
                imp_text.clone()
            };
            if let Some((q_req, low_int)) = minimal_quality_for_mod_line(&base_imp, max_q) {
                imp_gain_count += 1;
                max_req_q = max_req_q.max(q_req);
                if low_int {
                    low_int_req_q = low_int_req_q.max(q_req);
                }
                cold_score += 0.50;
            }
        }

        if !any_explicit_gain && imp_gain_count == 0 {
            continue;
        }
        let total_matches = match_count + imp_gain_count;
        // Pure integer-floor breakpoint selection:
        // - When a low-integer breakpoint (`+3 -> +4` at Q34%) saturates below `max_q` and saves
        //   at least 1 expected catalyst (`expected_catalysts(low_int_req_q) < expected_catalysts(max_q)`),
        //   evaluate `low_int_req_q` (and also `max_q` if another matching mod still scales above
        //   `low_int_req_q`) so exact net EV decides between Q34% and Q40%.
        // - Otherwise target `max_q` (while `finish::catalyse`'s zero-stat-change guard prevents
        //   topping up an already-catalyzed item when no scaled integer roll improves).
        let mut q_candidates: [u8; 2] = [max_q, 0];
        let mut q_cand_len = 1usize;
        if low_int_req_q > 0
            && expected_catalysts_for_quality_and_rarity(low_int_req_q, &parsed.rarity)
                < expected_catalysts_for_quality_and_rarity(max_q, &parsed.rarity)
        {
            if max_req_q <= low_int_req_q {
                q_candidates[0] = low_int_req_q;
            } else {
                q_candidates[0] = low_int_req_q;
                q_candidates[1] = max_q;
                q_cand_len = 2;
            }
        }
        let adding_breach = will_have_max_q20 && !has_max_quality_mod(parsed);

        for &target_q in &q_candidates[..q_cand_len] {
            let missing_q = if same_kind {
                target_q.saturating_sub(parsed.quality)
            } else {
                target_q
            };
            let cat_count = expected_catalysts_for_quality_and_rarity(missing_q, &parsed.rarity);
            let cat_cost_div = f64::from(cat_count) * unit_div;

            let primary_score = if has_trained_model {
                if same_kind && parsed.quality >= target_q && !adding_breach {
                    0.0
                } else {
                    let cat_parsed = build_catalyzed_parsed_item(
                        ctx.item_text,
                        parsed,
                        target_q,
                        kind,
                        tag_bit,
                        ctx.pdb,
                    );
                    let cat_text_owned = if needs_text_for_synergy {
                        Some(set_catalyst_quality_with_db(
                            ctx.item_text,
                            parsed,
                            target_q,
                            kind,
                            Some(ctx.pdb),
                        ))
                    } else {
                        None
                    };
                    let cat_text_ref = cat_text_owned.as_deref().unwrap_or("");
                    let cat_pred = ctx.model.predict_item_local_scalar(
                        ctx.overrides,
                        &parsed.slot_key,
                        &parsed.base_type,
                        cat_text_ref,
                        &cat_parsed,
                        epd,
                    );
                    (cat_pred - base_pred) - cat_cost_div
                }
            } else {
                cold_score - 0.001 * cat_cost_div
            };

            let replace = match best {
                None => true,
                Some((b_prim, b_cold, b_cnt, b_cost, b_name, _, _)) => {
                    primary_score > b_prim + 1e-6
                        || ((primary_score - b_prim).abs() <= 1e-6
                            && (cold_score > b_cold + 1e-6
                                || ((cold_score - b_cold).abs() <= 1e-6
                                    && (total_matches > b_cnt
                                        || (total_matches == b_cnt
                                            && (cat_cost_div < b_cost - 1e-6
                                                || ((cat_cost_div - b_cost).abs() <= 1e-6
                                                    && cat_name < b_name)))))))
                }
            };
            if replace {
                best = Some((
                    primary_score,
                    cold_score,
                    total_matches,
                    cat_cost_div,
                    cat_name,
                    kind,
                    target_q,
                ));
            }
        }
    }

    best.map(|(_, _, _, _, cat_name, kind, target_q)| {
        (cat_name, kind, target_q, format!("Q{target_q}% {cat_name}"))
    })
}

pub(super) fn slot_bone_name(cat: u8) -> &'static str {
    match cat {
        CAT_ARMOUR => "Preserved Rib",
        CAT_JEWELLERY => "Preserved Collarbone",
        CAT_WEAPON | CAT_QUIVER => "Preserved Jawbone",
        _ => "Preserved Cranium",
    }
}

pub(super) fn slot_ancient_bone_name(cat: u8) -> Option<&'static str> {
    match cat {
        CAT_ARMOUR => Some("Ancient Rib"),
        CAT_JEWELLERY => Some("Ancient Collarbone"),
        CAT_WEAPON | CAT_QUIVER => Some("Ancient Jawbone"),
        _ => None,
    }
}

pub(super) fn slot_base_forgemark_name(slot_id: u8, prices: &SolverPrices) -> Option<&'static str> {
    match slot_category(slot_id) {
        CAT_ARMOUR => Some("Scarlet Hide"),
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices.price_chaos("Scarlet Hide").unwrap_or(f64::INFINITY);
                let gold = prices.price_chaos("Vermilion Gold").unwrap_or(f64::INFINITY);
                Some(if hide <= gold {
                    "Scarlet Hide"
                } else {
                    "Vermilion Gold"
                })
            } else {
                Some("Vermilion Gold")
            }
        }
        CAT_WEAPON | CAT_QUIVER => Some("Crimson Iron"),
        _ => None,
    }
}

pub(super) fn slot_forgemark_name(slot_id: u8, prices: &SolverPrices) -> &'static str {
    match slot_category(slot_id) {
        CAT_ARMOUR => "Incurable Hide",
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices
                    .price_chaos("Incurable Hide")
                    .unwrap_or(f64::INFINITY);
                let gold = prices.price_chaos("Auric Gold").unwrap_or(f64::INFINITY);
                if hide <= gold {
                    "Incurable Hide"
                } else {
                    "Auric Gold"
                }
            } else {
                "Auric Gold"
            }
        }
        CAT_WEAPON | CAT_QUIVER => "Sanguine Iron",
        _ => "Raw Bloodstone",
    }
}

pub(super) fn slot_perfect_forgemark_name(slot_id: u8, prices: &SolverPrices) -> Option<&'static str> {
    match slot_category(slot_id) {
        CAT_ARMOUR => Some("Undying Hide"),
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices
                    .price_chaos("Undying Hide")
                    .unwrap_or(f64::INFINITY);
                let gold = prices
                    .price_chaos("Eternal Gold")
                    .unwrap_or(f64::INFINITY);
                Some(if hide <= gold { "Undying Hide" } else { "Eternal Gold" })
            } else {
                Some("Eternal Gold")
            }
        }
        CAT_WEAPON | CAT_QUIVER => Some("Sovereign Iron"),
        _ => None,
    }
}

pub(super) fn slot_num_label(parsed: &ParsedItem, mod_idx: usize) -> String {
    let Some(target) = parsed.mods.get(mod_idx) else {
        return String::new();
    };
    let mut ordinal = 0u8;
    for (i, m) in parsed.mods.iter().enumerate() {
        if m.side == target.side {
            ordinal += 1;
            if i == mod_idx {
                let prefix = if target.side == "prefix" { "P" } else { "S" };
                return format!("{prefix}{ordinal}");
            }
        }
    }
    String::new()
}
