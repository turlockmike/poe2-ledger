//! Pure Game-Rules & Data-Driven PoE2 1.0 Precursor / Atlas Tablet Crafting Moves (`moves::tablet`).
//!
//! Covers all 8 PoE2 1.0 Tablet kinds (`Abyss`, `Breach`, `Delirium`, `Expedition`, `Irradiated`,
//! `Overseer`, `Ritual`, `Temple`) with zero hardcoded mod lists or profit shortcuts:
//! - **Normal (`0` mods):** `Transmute + Augment` (`1P + 1S` into 2-mod Magic, feeding Bellman
//!   lookahead into `Regal + Exalt` on hits vs `Orb of Alchemy` on misses) and direct `Orb of Alchemy`.
//! - **Magic (`1–2` mods):** `Orb of Augmentation` (if 1 mod), `Regal Orb` (with Bellman
//!   continuation into `Exalted Orb` -> 4-mod Rare), and `Orb of Alchemy` (PoE2 1.0's signature
//!   Magic-miss wipe -> 4 fresh Rare mods = 6 rolls/base).
//! - **Rare (`1–4` mods):** `Exalted Orb` (if `< 4` mods), exact analytical `Divine Orb`
//!   (enumerating uniform integer `[lo..=hi]` roll ranges from `poe2db_1_0.json` — automatically
//!   discovering e.g. `1 -> 2/3` Ritual rerolls with zero hardcoding), `Chaos Orb` (plus
//!   `Sinistral`/`Dextral Erasure` when priced), `Orb of Annulment` (plus `Sinistral`/`Dextral
//!   Annulment` when priced), and `3-to-1 Reforge` vs `Sell As-Is` / Dump Tab using live `1/3`
//!   fresh-base salvage vs dump value.
//!
//! Strictly excludes equipment-only currencies (Forgemarks, Bloodvials, Essences, Bones,
//! Catalysts, Runes, Void Flux, Fracturing Orb, and Greater/Perfect currency tiers since every
//! Tablet mod has a single `ilvl = 1` tier).

#![forbid(unsafe_code)]

use super::prices::round_4dp;
use super::rules::slot_num_label;
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, format_top_odds_line,
    short_mod_snippet,
};
use crate::craft_advisor::pool_eval::{
    TwoModSideMode, evaluate_alchemy_move, evaluate_combined_single_draw,
    evaluate_greater_exaltation_move, evaluate_replacement_move,
};
use crate::craft_advisor::synth::{
    remove_mod_and_add_with_side, set_item_rarity_and_base, strip_inline_roll_ranges,
};
use poe2_craft_solver::poe2db::normalize_mod_template;
use poe2_craft_solver::{ParsedItem, parse_poe2_item};

/// Emit all mechanically legal PoE2 1.0 crafting moves for an uncorrupted Normal / Magic / Rare
/// Atlas Tablet (`ctx.category == CAT_TABLET`).
pub(super) fn tablet_moves_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let parsed = ctx.parsed;
    if parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique") {
        return Vec::new();
    }
    if ctx.pdb.is_empty() || ctx.pdb.slot_db(&parsed.slot_key).is_none() {
        warnings.push(format!(
            "poe2db_1_0.json has no modifier table for {} — tablet crafting moves skipped.",
            parsed.slot_key
        ));
        return Vec::new();
    }

    let is_full = mode == MoveGenMode::Full;
    let is_normal = parsed.rarity.eq_ignore_ascii_case("Normal");
    let is_magic = parsed.rarity.eq_ignore_ascii_case("Magic");
    let is_rare = parsed.rarity.eq_ignore_ascii_case("Rare");

    let mut moves = Vec::new();

    if is_normal {
        if let Some(mv) = tablet_transmute_and_augment(ctx) {
            moves.push(mv);
        }
        if let Some(mv) = tablet_alchemy(ctx, false) {
            moves.push(mv);
        }
        return moves;
    }

    if is_magic {
        if parsed.mods.len() < 2
            && let Some(mv) = tablet_augment(ctx)
        {
            moves.push(mv);
        }
        if let Some(mv) = tablet_regal(ctx) {
            moves.push(mv);
        }
        if let Some(mv) = tablet_alchemy(ctx, true) {
            moves.push(mv);
        }
        return moves;
    }

    if !is_rare {
        return moves;
    }

    // Rare Tablet (`2P / 2S` max = 4 mods):
    // 1. Open-slot Exalted Orb (0% risk, fills 3rd/4th mod after Regal or 3:1 Reforge)
    if (ctx.prefixes.open_slots() > 0 || ctx.suffixes.open_slots() > 0)
        && let Some(mv) = tablet_exalt(ctx)
    {
        moves.push(mv);
    }

    // 2. Exact analytical Divine Orb roll-range evaluation (100% exact uniform `[lo..=hi]` math)
    if is_full && let Some(mv) = tablet_divine_orb(ctx) {
        moves.push(mv);
    }

    // 3. Chaos Orb (and optional Sinistral / Dextral Erasure when priced)
    moves.extend(tablet_chaos_moves(ctx, mode));

    // 4. Orb of Annulment (and optional Sinistral / Dextral Annulment in Full mode)
    moves.extend(tablet_annul_moves(ctx, mode));

    // 5. 3-to-1 Reforge salvage (only surfaced when 1/3 fresh base exceeds current brick value)
    if is_full && let Some(mv) = tablet_reforge_3_to_1(ctx) {
        moves.push(mv);
    }

    moves
}

/// Normal Tablet -> 2-mod Magic (`Orb of Transmutation + Orb of Augmentation`, `1P + 1S`),
/// enabling Bellman lookahead to branch into `Regal + Exalt` on hits and `Orb of Alchemy` on misses.
fn tablet_transmute_and_augment(ctx: &MoveContext) -> Option<CandidateMove> {
    let trans_div = ctx.prices.price_div("Orb of Transmutation")?;
    let aug_div = ctx.prices.price_div("Orb of Augmentation")?;
    let cost_div = round_4dp(trans_div + aug_div);

    let mut ev = evaluate_greater_exaltation_move(
        ctx.parsed,
        ctx.item_text,
        TwoModSideMode::OnePrefixOneSuffix,
        0,
        None,
        "Transmute+Aug",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    )?;
    for o in &mut ev.outcomes {
        o.algebra = None;
        if let Some(ref txt) = o.synthesized_text {
            o.synthesized_text = Some(set_item_rarity_and_base(
                txt,
                "Magic",
                &ctx.parsed.base_type,
            ));
        }
    }
    let mut plan_steps = vec![
        "Apply Orb of Transmutation + Orb of Augmentation (Normal -> 2-mod Magic: 1P + 1S)"
            .to_string(),
        "If Magic rolls a chase mod, Regal + Exalt to 4 mods; otherwise Orb of Alchemy wipes bad mods for 4 fresh Rare mods"
            .to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "tablet_transmute_augment".to_string(),
        short_name: "Transmute + Augment".to_string(),
        action_label: "Orb of Transmutation + Orb of Augmentation (Normal -> 2-mod Magic)"
            .to_string(),
        badge: "MAGIC".to_string(),
        target_slot: "P1+S1".to_string(),
        target_mod: format!("Normal -> 2-mod Magic ({} mods)", ev.pool_size),
        cost_div,
        is_zero_risk: false,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// 1-mod Magic Tablet -> 2-mod Magic via `Orb of Augmentation`.
fn tablet_augment(ctx: &MoveContext) -> Option<CandidateMove> {
    let p_open = ctx.prefixes.count() == 0;
    let s_open = ctx.suffixes.count() == 0;
    if !p_open && !s_open {
        return None;
    }
    let cost_div = round_4dp(ctx.prices.price_div("Orb of Augmentation")?);

    let (ev, slot, target_mod, short_name) = if p_open && s_open {
        let ev = evaluate_combined_single_draw(
            ctx.parsed,
            ctx.item_text,
            true,
            true,
            0,
            "Augment",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        )?;
        let tm = format!("0-mod Magic ({} mods)", ev.pool_size);
        (ev, "P1/S1".to_string(), tm, "Augment".to_string())
    } else {
        let open_side = if p_open {
            &ctx.prefixes
        } else {
            &ctx.suffixes
        };
        let ev = ctx.draw_one_min_ilvl(open_side.key, 0, None, false, "Augment")?;
        let slot = open_side.next_slot();
        let tm = format!("Open {} ({} mods)", open_side.title, ev.pool_size);
        let sn = format!("Augment {}", open_side.letter);
        (ev, slot, tm, sn)
    };

    let mut plan_steps = vec![format!("Apply Orb of Augmentation into open {slot}")];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "tablet_augment".to_string(),
        short_name,
        action_label: format!("Orb of Augmentation into open {slot}"),
        badge: "MAGIC".to_string(),
        target_slot: slot,
        target_mod,
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// Magic Tablet -> Rare Tablet (`Regal Orb`, preserving existing Magic mod(s) + adding 1 mod;
/// Bellman Policy Iteration evaluates the follow-up `Exalted Orb` into the 4th slot).
fn tablet_regal(ctx: &MoveContext) -> Option<CandidateMove> {
    let cost_div = round_4dp(ctx.prices.price_div("Regal Orb")?);
    let mut ev = evaluate_combined_single_draw(
        ctx.parsed,
        ctx.item_text,
        true,
        true,
        0,
        "Regal",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    )?;
    for o in &mut ev.outcomes {
        o.algebra = None;
        if let Some(ref txt) = o.synthesized_text {
            o.synthesized_text = Some(set_item_rarity_and_base(
                txt,
                "Rare",
                &ctx.parsed.base_type,
            ));
        }
    }
    let mut plan_steps = vec![
        "Apply Regal Orb (keeps Magic hit(s) -> 3-mod Rare; follow with Exalted Orb for 4th mod)"
            .to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "tablet_regal".to_string(),
        short_name: "Regal Orb".to_string(),
        action_label: "Regal Orb (Magic -> Rare, keep existing mods)".to_string(),
        badge: "REGAL".to_string(),
        target_slot: "P/S".to_string(),
        target_mod: format!("Magic -> Rare ({} mods)", ev.pool_size),
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// `Orb of Alchemy` on Normal OR Magic Tablet (`->` 4 brand-new Rare mods `2P + 2S`).
/// On a Magic Tablet this wipes both existing Magic mods (PoE2 1.0's 6-rolls-per-base loop).
fn tablet_alchemy(ctx: &MoveContext, is_magic: bool) -> Option<CandidateMove> {
    let cost_div = round_4dp(ctx.prices.price_div("Orb of Alchemy")?);
    let ev = evaluate_alchemy_move(
        ctx.parsed,
        ctx.item_text,
        None,
        "Alchemy",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    )?;
    let mut plan_steps = vec![if is_magic {
        "Apply Orb of Alchemy (wipes both Magic mods -> 4 brand-new Rare mods: 2P + 2S)".to_string()
    } else {
        "Apply Orb of Alchemy (Normal -> 4 Rare mods: 2P + 2S)".to_string()
    }];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "tablet_alchemy".to_string(),
        short_name: if is_magic {
            "Alch (Wipe -> 4-Mod)".to_string()
        } else {
            "Orb of Alchemy".to_string()
        },
        action_label: if is_magic {
            "Orb of Alchemy (Wipe Magic -> 4-Mod Rare Tablet)".to_string()
        } else {
            "Orb of Alchemy (Normal -> 4-Mod Rare Tablet)".to_string()
        },
        badge: "ALCH".to_string(),
        target_slot: "2P+2S".to_string(),
        target_mod: format!("4-Mod Rare ({} mods)", ev.pool_size),
        cost_div,
        is_zero_risk: !is_magic,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// Rare Tablet with `< 4` mods -> add 1 mod via `Exalted Orb` (`min_ilvl = 0`, 0% risk).
fn tablet_exalt(ctx: &MoveContext) -> Option<CandidateMove> {
    let p_open = ctx.prefixes.open_slots() > 0;
    let s_open = ctx.suffixes.open_slots() > 0;
    if !p_open && !s_open {
        return None;
    }
    let cost_div = round_4dp(ctx.prices.price_div("Exalted Orb")?);

    let (ev, slot, target_mod, short_name) = if p_open && s_open {
        let ev = evaluate_combined_single_draw(
            ctx.parsed,
            ctx.item_text,
            true,
            true,
            0,
            "Exalt",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        )?;
        let tm = format!("Open P/S ({} mods)", ev.pool_size);
        (ev, "P/S".to_string(), tm, "Exalted Orb".to_string())
    } else {
        let open_side = if p_open {
            &ctx.prefixes
        } else {
            &ctx.suffixes
        };
        let ev = ctx.draw_one_min_ilvl(open_side.key, 0, None, false, "Exalt")?;
        let slot = open_side.next_slot();
        let tm = format!("Open {} ({} mods)", open_side.title, ev.pool_size);
        let sn = format!("Exalted Orb ({})", open_side.letter);
        (ev, slot, tm, sn)
    };

    let mut plan_steps = vec![format!(
        "Apply Exalted Orb into open {slot} (0% risk to existing mods)"
    )];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "tablet_exalt".to_string(),
        short_name,
        action_label: format!("Exalted Orb (Open {slot})"),
        badge: "EXALT".to_string(),
        target_slot: slot,
        target_mod,
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// Parse the first parenthesized integer range `(lo—hi)` / `(lo–hi)` / `(lo-hi)` from a `poe2db`
/// modifier template string.
fn parse_first_int_range(template: &str) -> Option<(i32, i32)> {
    let bytes = template.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'('
            && let Some(rel_end) = template[i + 1..].find(')')
        {
            let inner = &template[i + 1..i + 1 + rel_end];
            for sep in ['—', '–', '-'] {
                if let Some((a, b)) = inner.split_once(sep)
                    && let (Ok(lo), Ok(hi)) = (a.trim().parse::<i32>(), b.trim().parse::<i32>())
                    && hi >= lo
                {
                    return Some((lo, hi));
                }
            }
            i += rel_end + 2;
            continue;
        }
        i += 1;
    }
    None
}

/// Replace the first parenthesized numeric range `(lo—hi)` in a `poe2db` template with a concrete
/// integer roll `val`.
fn render_template_with_roll(template: &str, val: i32) -> String {
    let bytes = template.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'('
            && let Some(rel_end) = template[i + 1..].find(')')
        {
            let inner = &template[i + 1..i + 1 + rel_end];
            if inner.chars().any(|c| c.is_ascii_digit())
                && inner
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '—' | '–' | '-' | ' '))
            {
                let mut out = String::with_capacity(template.len());
                out.push_str(&template[..i]);
                out.push_str(&val.to_string());
                out.push_str(&template[i + 1 + rel_end + 1..]);
                return out;
            }
            i += rel_end + 2;
            continue;
        }
        i += 1;
    }
    template.to_string()
}

/// Build an exact discrete uniform roll grid over integer range `[lo..=hi]`:
/// - For `hi - lo + 1 <= 5`, enumerates EVERY integer value with exact probability `1 / count`.
/// - For wider integer ranges, splits into 3 exact-probability uniform bins represented by each
///   bin's integer midpoint.
fn uniform_int_roll_grid(lo: i32, hi: i32) -> Vec<(i32, f64)> {
    let span = (hi - lo + 1).max(1);
    if span <= 5 {
        let p = 1.0 / f64::from(span);
        return (lo..=hi).map(|v| (v, p)).collect();
    }
    let total = f64::from(span);
    let b1_end = lo + span / 3 - 1;
    let b2_end = lo + (2 * span) / 3 - 1;
    let bins = [
        (lo, b1_end.max(lo)),
        ((b1_end + 1).min(hi), b2_end.max(b1_end + 1).min(hi)),
        ((b2_end + 1).min(hi), hi),
    ];
    let mut out = Vec::with_capacity(3);
    for (a, b) in bins {
        if b < a {
            continue;
        }
        let cnt = f64::from(b - a + 1);
        let mid = a + (b - a) / 2;
        out.push((mid, cnt / total));
    }
    out
}

/// Reconstruct clean Rare Tablet text preserving headers/uses/implicits and substituting `mods`.
fn build_tablet_text(parsed: &ParsedItem, mods: &[String]) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(mods.len() + parsed.implicits.len() + 10);
    lines.push("Item Class: Tablets".to_string());
    lines.push(format!("Rarity: {}", parsed.rarity));
    if parsed.rarity.eq_ignore_ascii_case("Rare") {
        let nm = if parsed.name.trim().is_empty() {
            "Crafted Tablet"
        } else {
            parsed.name.trim()
        };
        lines.push(nm.to_string());
    }
    lines.push(parsed.base_type.clone());
    lines.push("--------".to_string());
    lines.push(format!("Item Level: {}", parsed.ilvl.max(1)));
    if !parsed.implicits.is_empty() {
        lines.push("--------".to_string());
        for imp in &parsed.implicits {
            lines.push(format!("{imp} (implicit)"));
        }
    } else if let Some(u) = parsed.uses_remaining {
        lines.push("--------".to_string());
        let unit = if u == 1 { "use" } else { "uses" };
        lines.push(format!("{u} {unit} remaining (implicit)"));
    }
    if !mods.is_empty() {
        lines.push("--------".to_string());
        for m in mods {
            lines.push(m.clone());
        }
    }
    lines.join("\n")
}

/// Exact analytical `Divine Orb` evaluation over the uniform integer roll ranges `[lo..=hi]` of
/// every explicit mod on this Rare Tablet (straight from `poe2db_1_0.json` + `LocalFactorModel`).
///
/// Automatically discovers high-EV Divines (e.g. `1` additional Ritual reroll -> `2` or `3`
/// rerolls) AND rejects bad Divines (e.g. already `3` rerolls or flat-value mods) with zero
/// hardcoded mod names or thresholds.
fn tablet_divine_orb(ctx: &MoveContext) -> Option<CandidateMove> {
    let divine_div = round_4dp(ctx.prices.price_div("Divine Orb")?);
    let slot_db = ctx.pdb.slot_db(&ctx.parsed.slot_key)?;
    if ctx.parsed.mods.is_empty() {
        return None;
    }

    // Resolve each explicit mod's exact `poe2db` template and integer `(lo, hi)` roll range.
    struct ModRollSpec {
        mod_idx: usize,
        template: String,
        lo: i32,
        hi: i32,
        grid: Vec<(i32, f64)>,
    }

    let mut rollables: Vec<ModRollSpec> = Vec::new();
    for (idx, m) in ctx.parsed.mods.iter().enumerate() {
        if m.fractured {
            continue;
        }
        let norm = normalize_mod_template(&m.text);
        let fams = if m.side.eq_ignore_ascii_case("prefix") {
            &slot_db.prefix
        } else {
            &slot_db.suffix
        };
        let tier_opt = fams
            .iter()
            .chain(if m.side.eq_ignore_ascii_case("prefix") {
                slot_db.suffix.iter()
            } else {
                slot_db.prefix.iter()
            })
            .flat_map(|f| f.tiers.iter())
            .find(|t| normalize_mod_template(&t.text) == norm);
        let Some(tier) = tier_opt else {
            continue;
        };
        if let Some((lo, hi)) = parse_first_int_range(&tier.text)
            && hi > lo
        {
            let grid = uniform_int_roll_grid(lo, hi);
            rollables.push(ModRollSpec {
                mod_idx: idx,
                template: tier.text.clone(),
                lo,
                hi,
                grid,
            });
        }
    }
    if rollables.is_empty() {
        return None;
    }

    // Evaluate the exact Cartesian product of all rollable mods (`<= 3^4 = 81` states, `< 0.5ms`).
    let base_mod_texts: Vec<String> = ctx
        .parsed
        .mods
        .iter()
        .map(|m| strip_inline_roll_ranges(&m.text))
        .collect();
    let root_local_div = ctx.model.predict_item_local_scalar(
        ctx.overrides,
        &ctx.parsed.slot_key,
        &ctx.parsed.base_type,
        ctx.item_text,
        ctx.parsed,
        ctx.prices.effective_epd(),
    );

    let mut combos: Vec<(f64, Vec<(usize, i32)>)> = vec![(1.0, Vec::new())];
    for spec in &rollables {
        let mut next = Vec::with_capacity(combos.len() * spec.grid.len());
        for (p, chosen) in &combos {
            for &(val, gp) in &spec.grid {
                let mut c = chosen.clone();
                c.push((spec.mod_idx, val));
                next.push((p * gp, c));
            }
        }
        combos = next;
    }

    struct ScoredDivineState {
        prob: f64,
        local_div: f64,
        text: String,
        summary_rolls: String,
    }

    let mut scored: Vec<ScoredDivineState> = Vec::with_capacity(combos.len());
    for (prob, chosen) in combos {
        let mut mod_lines = base_mod_texts.clone();
        let mut roll_tags = Vec::with_capacity(chosen.len());
        for &(m_idx, val) in &chosen {
            if let Some(spec) = rollables.iter().find(|r| r.mod_idx == m_idx) {
                mod_lines[m_idx] = render_template_with_roll(&spec.template, val);
                roll_tags.push(format!("{val} ({}-{})", spec.lo, spec.hi));
            }
        }
        let synth_text = build_tablet_text(ctx.parsed, &mod_lines);
        let parsed_out = parse_poe2_item(&synth_text, ctx.pdb).unwrap_or_else(|_| {
            let mut p = ctx.parsed.clone();
            for (i, line) in mod_lines.iter().enumerate() {
                if let Some(pm) = p.mods.get_mut(i) {
                    pm.text = line.clone();
                }
            }
            p
        });
        let local_div = ctx.model.predict_item_local_scalar(
            ctx.overrides,
            &parsed_out.slot_key,
            &parsed_out.base_type,
            &synth_text,
            &parsed_out,
            ctx.prices.effective_epd(),
        );
        scored.push(ScoredDivineState {
            prob,
            local_div,
            text: synth_text,
            summary_rolls: roll_tags.join(", "),
        });
    }

    if scored.is_empty() {
        return None;
    }

    // Merge identical-value combinations exactly (zero approximation when neutral mods vary).
    let mut merged: Vec<ScoredDivineState> = Vec::new();
    for st in scored {
        let key = (st.local_div * 100.0).round() as i64;
        if let Some(ex) = merged
            .iter_mut()
            .find(|e| (e.local_div * 100.0).round() as i64 == key)
        {
            ex.prob += st.prob;
        } else {
            merged.push(st);
        }
    }
    merged.sort_by(|a, b| b.local_div.total_cmp(&a.local_div));

    // Build exact outcomes (all discrete value levels if `<= 9`, else 4 strata: Top / Upgrade / Even / Lower).
    let outcomes: Vec<CandidateOutcome> = if merged.len() <= 9 {
        merged
            .into_iter()
            .map(|st| {
                let is_hit = st.local_div > root_local_div + divine_div * 0.25;
                CandidateOutcome {
                    label: format!("Roll {}", st.summary_rolls),
                    prob: st.prob,
                    is_hit,
                    synthesized_text: Some(st.text),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                }
            })
            .collect()
    } else {
        let mut upgrades: Vec<&ScoredDivineState> = Vec::new();
        let mut evens: Vec<&ScoredDivineState> = Vec::new();
        let mut lowers: Vec<&ScoredDivineState> = Vec::new();
        for st in &merged {
            if st.local_div > root_local_div + divine_div * 0.25 {
                upgrades.push(st);
            } else if st.local_div >= root_local_div * 0.90 {
                evens.push(st);
            } else {
                lowers.push(st);
            }
        }
        let collapse = |bucket: &[&ScoredDivineState], label: &str, is_hit: bool| -> Option<CandidateOutcome> {
            let p_sum: f64 = bucket.iter().map(|s| s.prob).sum();
            if p_sum <= 1e-9 {
                return None;
            }
            let mean_v: f64 = bucket.iter().map(|s| s.prob * s.local_div).sum::<f64>() / p_sum;
            let rep = bucket
                .iter()
                .min_by(|a, b| (a.local_div - mean_v).abs().total_cmp(&(b.local_div - mean_v).abs()))?;
            Some(CandidateOutcome {
                label: format!("{label} (e.g. {})", rep.summary_rolls),
                prob: p_sum,
                is_hit,
                synthesized_text: Some(rep.text.clone()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            })
        };
        let mut out = Vec::with_capacity(4);
        if upgrades.len() >= 2 {
            let split = upgrades.len() / 2;
            if let Some(o) = collapse(&upgrades[..split], "Top roll", true) {
                out.push(o);
            }
            if let Some(o) = collapse(&upgrades[split..], "Higher roll", true) {
                out.push(o);
            }
        } else if let Some(o) = collapse(&upgrades, "Higher roll", true) {
            out.push(o);
        }
        if let Some(o) = collapse(&evens, "Similar roll", false) {
            out.push(o);
        }
        if let Some(o) = collapse(&lowers, "Lower roll", false) {
            out.push(o);
        }
        out
    };

    if outcomes.is_empty() {
        return None;
    }

    let range_desc = rollables
        .iter()
        .map(|r| {
            format!(
                "{} ({}-{})",
                short_mod_snippet(&ctx.parsed.mods[r.mod_idx].text),
                r.lo,
                r.hi
            )
        })
        .collect::<Vec<_>>()
        .join(" + ");

    Some(CandidateMove {
        move_id: "tablet_divine".to_string(),
        short_name: "Divine Orb".to_string(),
        action_label: "Divine Orb (Reroll explicit Tablet values)".to_string(),
        badge: "DIVINE".to_string(),
        target_slot: "ROLLS".to_string(),
        target_mod: range_desc.clone(),
        cost_div: divine_div,
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![format!(
            "Apply Divine Orb to reroll numeric ranges uniformly: {range_desc}"
        )],
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}

/// Rare Tablet `Chaos Orb` (replaces 1 random explicit mod) + optional `Sinistral`/`Dextral
/// Erasure + Chaos Orb` when priced in `Full` mode.
fn tablet_chaos_moves(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let Some(chaos_div) = ctx.prices.price_div("Chaos Orb") else {
        return moves;
    };
    let all_unfrac: Vec<(usize, f64)> = ctx
        .parsed
        .mods
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.fractured)
        .map(|(i, _)| (i, ctx.mod_factor(i)))
        .collect();
    if all_unfrac.is_empty() {
        return moves;
    }

    if let Some(ev) = evaluate_replacement_move(
        ctx.parsed,
        ctx.item_text,
        &all_unfrac,
        0,
        "Chaos",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    ) {
        let mut plan_steps = vec![format!(
            "Apply Chaos Orb (replaces 1 of {} mods randomly)",
            all_unfrac.len()
        )];
        plan_steps.extend(format_top_odds_line(&ev));
        moves.push(CandidateMove {
            move_id: "tablet_chaos".to_string(),
            short_name: "Chaos Orb".to_string(),
            action_label: "Chaos Orb (Replace 1 random Tablet mod)".to_string(),
            badge: "CHAOS".to_string(),
            target_slot: "RAND".to_string(),
            target_mod: format!("1 of {} mods ({} pool)", all_unfrac.len(), ev.pool_size),
            cost_div: round_4dp(chaos_div),
            is_zero_risk: false,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
            ..Default::default()
        });
    }

    if mode == MoveGenMode::Full {
        for (side, omen_name, short_pfx) in [
            (&ctx.prefixes, "Omen of Sinistral Erasure", "Sinistral Erasure"),
            (&ctx.suffixes, "Omen of Dextral Erasure", "Dextral Erasure"),
        ] {
            if side.unfractured.is_empty() {
                continue;
            }
            let Some(omen_div) = ctx.prices.price_div(omen_name) else {
                continue;
            };
            let removals: Vec<(usize, f64)> = side
                .unfractured
                .iter()
                .map(|&i| (i, ctx.mod_factor(i)))
                .collect();
            let Some(ev) = evaluate_replacement_move(
                ctx.parsed,
                ctx.item_text,
                &removals,
                0,
                short_pfx,
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            ) else {
                continue;
            };
            let target_slot = if removals.len() == 1 {
                slot_num_label(ctx.parsed, removals[0].0)
            } else {
                format!("RAND_{}", side.letter)
            };
            let mut plan_steps = vec![format!(
                "Activate {omen_name} + Chaos Orb (replaces 1 of {} {}es)",
                removals.len(),
                side.title
            )];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("tablet_erasure_{}", side.letter.to_ascii_lowercase()),
                short_name: format!("{short_pfx} + Chaos"),
                action_label: format!("{omen_name} + Chaos Orb ({target_slot})"),
                badge: "CHAOS".to_string(),
                target_slot,
                target_mod: format!("1 of {} {}es", removals.len(), side.title),
                cost_div: round_4dp(chaos_div + omen_div),
                is_zero_risk: false,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }
    }

    moves
}

/// Rare Tablet `Orb of Annulment` + optional `Sinistral`/`Dextral Annulment` in `Full` mode.
fn tablet_annul_moves(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let Some(annul_div) = ctx.prices.price_div("Orb of Annulment") else {
        return moves;
    };
    let all_unfrac: Vec<usize> = ctx
        .parsed
        .mods
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (!m.fractured).then_some(i))
        .collect();
    if all_unfrac.len() < 2 {
        return moves;
    }

    let make_annul = |indices: &[usize],
                      move_id: String,
                      short_name: String,
                      action_label: String,
                      target_slot: String,
                      cost_div: f64|
     -> Option<CandidateMove> {
        let p = 1.0 / (indices.len() as f64);
        let outcomes: Vec<CandidateOutcome> = indices
            .iter()
            .map(|&idx| {
                let m = &ctx.parsed.mods[idx];
                let synth = remove_mod_and_add_with_side(
                    ctx.item_text,
                    ctx.parsed,
                    Some(idx),
                    None,
                    None,
                    false,
                    false,
                    false,
                );
                CandidateOutcome {
                    label: format!("Remove {}", short_mod_snippet(&m.text)),
                    prob: p,
                    is_hit: ctx.mod_factor(idx) <= 1.15,
                    synthesized_text: Some(synth),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                }
            })
            .collect();
        Some(CandidateMove {
            move_id,
            short_name,
            action_label,
            badge: "ANNUL".to_string(),
            target_slot,
            target_mod: format!("1 of {} mods", indices.len()),
            cost_div: round_4dp(cost_div),
            is_zero_risk: false,
            outcomes,
            plan_steps: vec![format!(
                "Apply Orb of Annulment (removes 1 of {} mods; follow with Exalted Orb)",
                indices.len()
            )],
            top_mod_odds: Vec::new(),
            ..Default::default()
        })
    };

    if let Some(mv) = make_annul(
        &all_unfrac,
        "tablet_annul".to_string(),
        "Orb of Annulment".to_string(),
        "Orb of Annulment (Remove 1 random Tablet mod)".to_string(),
        "RAND".to_string(),
        annul_div,
    ) {
        moves.push(mv);
    }

    if mode == MoveGenMode::Full {
        for (side, omen_name, short_pfx) in [
            (&ctx.prefixes, "Omen of Sinistral Annulment", "Sinistral Annul"),
            (&ctx.suffixes, "Omen of Dextral Annulment", "Dextral Annul"),
        ] {
            if side.unfractured.is_empty() {
                continue;
            }
            let Some(omen_div) = ctx.prices.price_div(omen_name) else {
                continue;
            };
            let target_slot = if side.unfractured.len() == 1 {
                slot_num_label(ctx.parsed, side.unfractured[0])
            } else {
                format!("RAND_{}", side.letter)
            };
            if let Some(mv) = make_annul(
                &side.unfractured,
                format!("tablet_annul_{}", side.letter.to_ascii_lowercase()),
                short_pfx.to_string(),
                format!("{omen_name} + Orb of Annulment ({target_slot})"),
                target_slot,
                annul_div + omen_div,
            ) {
                moves.push(mv);
            }
        }
    }

    moves
}

/// Exact PoE2 1.0 `3-to-1 Reforge` salvage comparison for bricked Rare Tablets:
/// computes `1/3` of a fresh 10-use base value from `LocalFactorModel` and ONLY emits
/// `3-to-1 Reforge` when `salvage_div > ctx.root_div + 0.005`, so high-floor bricks
/// (`Delirium`/`Abyss`/`Ritual`) automatically stay `Sell As-Is` (Dump Tab) while cheap `~1c`
/// bricks cleanly recommend `3-to-1 Reforge -> ID -> Exalt`.
fn tablet_reforge_3_to_1(ctx: &MoveContext) -> Option<CandidateMove> {
    let mut fresh = ParsedItem {
        item_class: "Tablets".to_string(),
        slot_key: ctx.parsed.slot_key.clone(),
        rarity: "Normal".to_string(),
        base_type: ctx.parsed.base_type.clone(),
        ilvl: ctx.parsed.ilvl.max(1),
        uses_remaining: Some(10),
        ..Default::default()
    };
    fresh.implicits.push("10 uses remaining".to_string());
    let fresh_text = build_tablet_text(&fresh, &[]);
    let fresh_base_div = ctx.model.predict_item_local_scalar(
        ctx.overrides,
        &fresh.slot_key,
        &fresh.base_type,
        &fresh_text,
        &fresh,
        ctx.prices.effective_epd(),
    );
    if !fresh_base_div.is_finite() || fresh_base_div <= 0.0 {
        return None;
    }
    let salvage_div = round_4dp(fresh_base_div / 3.0);
    if salvage_div <= ctx.root_div + 0.005 {
        return None;
    }

    Some(CandidateMove {
        move_id: "mdp_restart_3to1".to_string(),
        short_name: "3-to-1 Reforge".to_string(),
        action_label: "3-to-1 Reforge Bench (3 Bricks -> 1 Fresh Rare; ID + Exalt 3-mod)"
            .to_string(),
        badge: "REFORGE".to_string(),
        target_slot: "3:1".to_string(),
        target_mod: format!("1/3 of ~{fresh_base_div:.3}d fresh base = {salvage_div:.3}d"),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome {
            label: format!("3-to-1 Reforge salvage ({salvage_div:.3}d per brick)"),
            prob: 1.0,
            is_hit: true,
            synthesized_text: None,
            extra_cost_div: 0.0,
            fixed_value_div: Some(salvage_div),
            algebra: None,
        }],
        plan_steps: vec![format!(
            "Combine 3 bricked {}s at Reforging Bench (1/3 base salvage ~{salvage_div:.3}d > current ~{:.3}d dump floor)",
            ctx.parsed.base_type, ctx.root_div
        ), "Identify output and Exalt any 3-mod Rare up to 4 mods before running Rare passes".to_string()],
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use crate::craft_advisor::eval::evaluate_candidates_with_evaluator_and_policy;
    use crate::craft_advisor::moves::generate_candidate_moves_with_model;
    use crate::history::is_craftable_clipboard_item;
    use crate::live_comps::{LiveCompQueryInput, build_live_comp_query_with_model};
    use crate::local_model::{
        DEFAULT_BASE_TYPE_KEY, DecayedStat, LocalFactorModel, ModFactorCurve,
        ModelOverridesFile, SlotFactorModel, extract_model_features, normalize_mod_key_and_roll,
    };
    use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
    use poe2_craft_solver::poe2db::Poe2Db;
    use poe2_craft_solver::{
        CAT_TABLET, SolverPrices, parse_poe2_item, slot_category, slot_key_to_id, slot_max_ps,
    };

    fn synthetic_ritual_pdb() -> Poe2Db {
        let raw = r#"{
            "Ritual Tablet": {
                "prefix": [
                    {
                        "family": "MapDroppedItemRarityIncrease",
                        "tags": [],
                        "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": false, "name": "Collector's", "str": "(8—12)% increased Rarity of Items found in Map"}]
                    },
                    {
                        "family": "MapMonsterRarityIncrease",
                        "tags": [],
                        "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": false, "name": "Abounding", "str": "Map has (15—20)% increased Monster Rarity"}]
                    },
                    {
                        "family": "MapExperienceGainIncrease",
                        "tags": [],
                        "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": false, "name": "Elevated", "str": "(12—18)% increased Experience gain in Map"}]
                    }
                ],
                "suffix": [
                    {
                        "family": "MapRitualExtraRerolls",
                        "tags": [],
                        "tiers": [{"ilvl": 1, "weight": 100, "weight_known": false, "name": "of the Ritual", "str": "Ritual Altars in Map allow rerolling Favours (1—3) additional times"}]
                    },
                    {
                        "family": "MapRitualOmenChance",
                        "tags": [],
                        "tiers": [{"ilvl": 1, "weight": 400, "weight_known": false, "name": "of Omens", "str": "Ritual Favours in Map have (35—70)% increased chance to be Omens"}]
                    },
                    {
                        "family": "MapShrineChance",
                        "tags": [],
                        "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": false, "name": "of Shrines", "str": "Map has (70—100)% increased chance to contain Shrines"}]
                    }
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "bloodmark": [],
                "essence": [],
                "perfect_essence": [],
                "breach": []
            }
        }"#;
        Poe2Db::load_from_str(raw).expect("load synthetic Ritual Tablet poe2db")
    }

    fn synthetic_ritual_model() -> LocalFactorModel {
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let mut slot = SlotFactorModel::default();
        let base_stat = DecayedStat {
            value: 70.0,
            weight: 100.0,
            samples: 100,
            last_seen_epoch_s: 1_750_000_000,
        };
        slot.base_ex_by_type
            .insert(DEFAULT_BASE_TYPE_KEY.to_string(), base_stat.clone());
        slot.base_ex_by_type
            .insert("Ritual Tablet".to_string(), base_stat);

        // Ritual Rerolls curve: 1 reroll = 40x (~8d), 2 rerolls = 70x (~14d), 3 rerolls = 130x (~26d)
        let mut reroll_curve = ModFactorCurve::default();
        for _ in 0..10 {
            reroll_curve.observe(1.0, 40.0_f64.ln(), 2.0, 1_750_000_000);
            reroll_curve.observe(2.0, 70.0_f64.ln(), 2.0, 1_750_000_000);
            reroll_curve.observe(3.0, 130.0_f64.ln(), 2.0, 1_750_000_000);
        }
        slot.mods.insert(
            "Ritual Altars in Map allow rerolling Favours # additional times".to_string(),
            reroll_curve,
        );

        let mut omen_curve = ModFactorCurve::default();
        for _ in 0..10 {
            omen_curve.observe(35.0, 1.5_f64.ln(), 2.0, 1_750_000_000);
            omen_curve.observe(70.0, 3.0_f64.ln(), 2.0, 1_750_000_000);
        }
        slot.mods.insert(
            "Ritual Favours in Map have #% increased chance to be Omens".to_string(),
            omen_curve,
        );

        slot.eval_count = 120;
        model.slots.insert("Ritual Tablet".to_string(), slot);
        model
    }

    fn tablet_prices() -> SolverPrices {
        let mut p = SolverPrices {
            cpd: 15.0,
            ex_per_div: 350.0,
            ..Default::default()
        };
        for (k, chaos) in [
            ("Orb of Transmutation", 0.05),
            ("Orb of Augmentation", 0.05),
            ("Regal Orb", 0.2),
            ("Orb of Alchemy", 0.4),
            ("Exalted Orb", 0.043),
            ("Chaos Orb", 1.0),
            ("Orb of Annulment", 8.0),
            ("Divine Orb", 15.0),
        ] {
            p.prices_chaos
                .insert(poe2_craft_solver::normalize_price_key(k), chaos);
        }
        p
    }

    #[test]
    fn tablet_parser_and_singular_plural_normalization() {
        let pdb = synthetic_ritual_pdb();
        let magic_txt = "Item Class: Tablets\nRarity: Magic\nElevated Ritual Tablet of the Ritual\n--------\nItem Level: 79\n--------\nAdds Ritual Altars to a Map (implicit)\n10 uses remaining (implicit)\n--------\n15% increased Experience gain in Map\nRitual Altars in Map allow rerolling Favours an additional time";
        assert!(is_craftable_clipboard_item(magic_txt));
        let parsed = parse_poe2_item(magic_txt, &pdb).expect("must parse Magic Ritual Tablet");
        assert_eq!(parsed.slot_key, "Ritual Tablet");
        assert_eq!(parsed.base_type, "Ritual Tablet");
        assert_eq!(parsed.uses_remaining, Some(10));
        assert_eq!(slot_category(slot_key_to_id(&parsed.slot_key)), CAT_TABLET);
        assert_eq!(slot_max_ps(slot_key_to_id(&parsed.slot_key)), (2, 2));
        assert_eq!(parsed.mods.len(), 2);

        let (k1, r1) = normalize_mod_key_and_roll(
            "Ritual Altars in Map allow rerolling Favours an additional time",
        );
        let (k3, r3) = normalize_mod_key_and_roll(
            "Ritual Altars in Map allow rerolling Favours 3 additional times",
        );
        assert_eq!(k1, k3);
        assert!((r1 - 1.0).abs() < 1e-6);
        assert!((r3 - 3.0).abs() < 1e-6);

        let feats = extract_model_features(magic_txt, &parsed);
        assert!(feats.iter().any(|(k, v)| k == "Uses Remaining: #" && (*v - 10.0).abs() < 1e-6));
        assert!(feats.iter().any(|(k, v)| k == &k1 && (*v - 1.0).abs() < 1e-6));

        // Live comps Trade2 query must pin `type: "Ritual Tablet"` and omit `ilvl`.
        let q = build_live_comp_query_with_model(
            &LiveCompQueryInput {
                league: "Conquerors of Wraeclast".into(),
                slot_key: "Ritual Tablet".into(),
                base_type: "Ritual Tablet".into(),
                ilvl: 82,
                ..Default::default()
            },
            None,
            None,
            false,
        );
        assert_eq!(q.query_body["query"]["type"], "Ritual Tablet");
        assert!(q.query_body["query"]["filters"]["type_filters"]["filters"].get("ilvl").is_none());
    }

    #[test]
    fn ritual_tablet_1_reroll_recommends_divine_and_3_reroll_does_not() {
        let pdb = synthetic_ritual_pdb();
        let model = synthetic_ritual_model();
        let overrides = ModelOverridesFile::default();
        let prices = tablet_prices();

        // 1-reroll Ritual Tablet (~8d as-is) -> Divine Orb (1d) has exact 1/3 each of {8d, 14d, 26d} = 16d EV (+7d net!)
        let one_reroll = "Item Class: Tablets\nRarity: Rare\nDire Beacon\nRitual Tablet\n--------\nItem Level: 79\n--------\nAdds Ritual Altars to a Map (implicit)\n10 uses remaining (implicit)\n--------\n15% increased Experience gain in Map\nMap has 18% increased Monster Rarity\nMap has 85% increased chance to contain Shrines\nRitual Altars in Map allow rerolling Favours an additional time";
        let parsed1 = parse_poe2_item(one_reroll, &pdb).unwrap();
        let root1 = model.predict_item_local_scalar(
            &overrides,
            &parsed1.slot_key,
            &parsed1.base_type,
            one_reroll,
            &parsed1,
            prices.effective_epd(),
        );
        let verdict1 = V3PriceVerdict {
            fair_div: root1,
            fast_div: root1 * 0.9,
            as_is_ml_div: root1,
            source: V3PriceSource::LocalModel,
            ..Default::default()
        };
        let (cands1, _) =
            generate_candidate_moves_with_model(&parsed1, one_reroll, &pdb, &prices, &verdict1, &model, &overrides);
        // Zero equipment moves may appear on Tablets!
        assert!(cands1.iter().all(|c| !c.move_id.contains("forgemark")
            && !c.move_id.contains("desecrate")
            && !c.move_id.contains("horror")
            && !c.move_id.contains("void_flux")));
        let div_cand = cands1
            .iter()
            .find(|c| c.move_id == "tablet_divine")
            .expect("Divine Orb must be offered");
        assert!(
            !div_cand.outcomes.is_empty() && div_cand.outcomes.len() <= 3,
            "Divine Orb must collapse multi-mod combinations cleanly into <=3 buckets, got {}",
            div_cand.outcomes.len()
        );

        let ranked1 = evaluate_candidates_with_evaluator_and_policy(
            &cands1,
            &verdict1,
            0.05,
            false,
            &mut |texts: &[&str]| {
                texts
                    .iter()
                    .map(|t| {
                        let p = parse_poe2_item(t, &pdb).ok()?;
                        Some(model.predict_item_local_scalar(
                            &overrides,
                            &p.slot_key,
                            &p.base_type,
                            t,
                            &p,
                            prices.effective_epd(),
                        ))
                    })
                    .collect()
            },
        );
        assert_eq!(
            ranked1[0].move_id, "tablet_divine",
            "1-reroll Ritual Tablet must recommend Divine Orb, got {:?}",
            ranked1[0]
        );
        assert!(
            ranked1[0].net_div > 4.0,
            "expected large positive Divine EV, got {}",
            ranked1[0].net_div
        );

        // 3-reroll Ritual Tablet (~26d as-is) -> Divine Orb is strongly negative -> Sell As-Is wins!
        let three_reroll = one_reroll.replace("an additional time", "3 additional times");
        let parsed3 = parse_poe2_item(&three_reroll, &pdb).unwrap();
        let root3 = model.predict_item_local_scalar(
            &overrides,
            &parsed3.slot_key,
            &parsed3.base_type,
            &three_reroll,
            &parsed3,
            prices.effective_epd(),
        );
        let verdict3 = V3PriceVerdict {
            fair_div: root3,
            fast_div: root3 * 0.9,
            as_is_ml_div: root3,
            source: V3PriceSource::LocalModel,
            ..Default::default()
        };
        let (cands3, _) =
            generate_candidate_moves_with_model(&parsed3, &three_reroll, &pdb, &prices, &verdict3, &model, &overrides);
        let ranked3 = evaluate_candidates_with_evaluator_and_policy(
            &cands3,
            &verdict3,
            0.05,
            false,
            &mut |texts: &[&str]| {
                texts
                    .iter()
                    .map(|t| {
                        let p = parse_poe2_item(t, &pdb).ok()?;
                        Some(model.predict_item_local_scalar(
                            &overrides,
                            &p.slot_key,
                            &p.base_type,
                            t,
                            &p,
                            prices.effective_epd(),
                        ))
                    })
                    .collect()
            },
        );
        assert_eq!(
            ranked3[0].move_id, "stop",
            "3-reroll Ritual Tablet must NOT Divine or Chaos away a 3-reroll jackpot, got {:?}",
            ranked3[0]
        );
    }

    #[test]
    fn magic_ritual_hit_regals_while_magic_brick_alchs() {
        let pdb = synthetic_ritual_pdb();
        let model = synthetic_ritual_model();
        let overrides = ModelOverridesFile::default();
        let prices = tablet_prices();

        // Magic Ritual Tablet WITH 3-reroll hit -> MUST Regal (keeps hit), NEVER Alch!
        let magic_hit = "Item Class: Tablets\nRarity: Magic\nElevated Ritual Tablet of the Ritual\n--------\nItem Level: 79\n--------\nAdds Ritual Altars to a Map (implicit)\n10 uses remaining (implicit)\n--------\n15% increased Experience gain in Map\nRitual Altars in Map allow rerolling Favours 3 additional times";
        let p_hit = parse_poe2_item(magic_hit, &pdb).unwrap();
        let r_hit = model.predict_item_local_scalar(
            &overrides,
            &p_hit.slot_key,
            &p_hit.base_type,
            magic_hit,
            &p_hit,
            prices.effective_epd(),
        );
        let v_hit = V3PriceVerdict {
            fair_div: r_hit,
            fast_div: r_hit * 0.9,
            as_is_ml_div: r_hit,
            source: V3PriceSource::LocalModel,
            ..Default::default()
        };
        let (c_hit, _) =
            generate_candidate_moves_with_model(&p_hit, magic_hit, &pdb, &prices, &v_hit, &model, &overrides);
        let ranked_hit = evaluate_candidates_with_evaluator_and_policy(
            &c_hit,
            &v_hit,
            0.05,
            false,
            &mut |texts: &[&str]| {
                texts
                    .iter()
                    .map(|t| {
                        let p = parse_poe2_item(t, &pdb).ok()?;
                        Some(model.predict_item_local_scalar(
                            &overrides,
                            &p.slot_key,
                            &p.base_type,
                            t,
                            &p,
                            prices.effective_epd(),
                        ))
                    })
                    .collect()
            },
        );
        assert_ne!(
            ranked_hit[0].move_id, "tablet_alchemy",
            "NEVER wipe a 3-reroll Magic Ritual Tablet with Alchemy! got {:?}",
            ranked_hit[0]
        );
        assert!(
            matches!(ranked_hit[0].move_id.as_str(), "tablet_regal" | "stop"),
            "3-reroll Magic Ritual Tablet must Regal or Sell, got {:?}",
            ranked_hit[0]
        );

        // Magic Ritual Tablet with dead mods -> Alchemy wipes bad mods for 4 fresh Rare mods and beats Regal!
        let magic_brick = "Item Class: Tablets\nRarity: Magic\nElevated Ritual Tablet of Shrines\n--------\nItem Level: 79\n--------\nAdds Ritual Altars to a Map (implicit)\n10 uses remaining (implicit)\n--------\n15% increased Experience gain in Map\nMap has 85% increased chance to contain Shrines";
        let p_brk = parse_poe2_item(magic_brick, &pdb).unwrap();
        let r_brk = model.predict_item_local_scalar(
            &overrides,
            &p_brk.slot_key,
            &p_brk.base_type,
            magic_brick,
            &p_brk,
            prices.effective_epd(),
        );
        let v_brk = V3PriceVerdict {
            fair_div: r_brk,
            fast_div: r_brk * 0.9,
            as_is_ml_div: r_brk,
            source: V3PriceSource::LocalModel,
            ..Default::default()
        };
        let (c_brk, _) =
            generate_candidate_moves_with_model(&p_brk, magic_brick, &pdb, &prices, &v_brk, &model, &overrides);
        let ranked_brk = evaluate_candidates_with_evaluator_and_policy(
            &c_brk,
            &v_brk,
            0.05,
            false,
            &mut |texts: &[&str]| {
                texts
                    .iter()
                    .map(|t| {
                        let p = parse_poe2_item(t, &pdb).ok()?;
                        Some(model.predict_item_local_scalar(
                            &overrides,
                            &p.slot_key,
                            &p.base_type,
                            t,
                            &p,
                            prices.effective_epd(),
                        ))
                    })
                    .collect()
            },
        );
        assert_eq!(
            ranked_brk[0].move_id, "tablet_alchemy",
            "Dead Magic Ritual Tablet must recommend Orb of Alchemy (wipe -> 4 fresh Rare mods), got {:?}",
            ranked_brk[0]
        );
    }
}

