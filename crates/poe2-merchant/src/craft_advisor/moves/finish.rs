//! Moves without chance: sell the item, reveal a hidden mod, or finish it with quality and runes.

use super::prices::{require_price_div, round_4dp};
use super::rules::{detect_jewellery_catalyst_plan, has_max_quality_mod};
use super::{CandidateMove, CandidateOutcome, MoveContext};
use crate::craft_advisor::synth::{
    catalyst_name_for_quality_kind, detect_existing_catalyst_kind, set_catalyst_quality,
};
use crate::poe2price::project_unfinished_defences_for_poe2price;
use poe2_craft_solver::compute_finishing_cost;

/// The baseline every other move is compared with.
pub(super) fn sell_as_is() -> CandidateMove {
    CandidateMove {
        move_id: "stop".to_string(),
        short_name: "Sell As-Is".to_string(),
        action_label: "STOP & Sell As-Is".to_string(),
        badge: "STOP".to_string(),
        target_slot: String::new(),
        target_mod: String::new(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain("Sell item as-is".to_string(), None)],
        plan_steps: vec!["List item directly at fair/fast Trade2 price".to_string()],
        top_mod_odds: Vec::new(),
    }
}

/// Reveal the item's veiled mod or Forgemark.
pub(super) fn reveal_first(ctx: &MoveContext) -> CandidateMove {
    let text = ctx.item_text.to_ascii_lowercase();
    let (short_name, action_label, step) = if text.contains("forgemark") || text.contains("bloodmark") {
        (
            "Reveal Forgemark",
            "Reveal Forgemark at Reforging Bench",
            "Take item to Reforging Bench and reveal Forgemark before further crafting",
        )
    } else {
        (
            "Unveil at Well (F8)",
            "Unveil at Well of Souls (press F8 to rank choices)",
            "Open Well of Souls and press F8 to rank the 3 unveil options",
        )
    };
    CandidateMove {
        move_id: "unveil_required".to_string(),
        short_name: short_name.to_string(),
        action_label: action_label.to_string(),
        badge: "UNVEIL".to_string(),
        target_slot: "Veiled".to_string(),
        target_mod: "Unrevealed modifier".to_string(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain(action_label.to_string(), None)],
        plan_steps: vec![step.to_string()],
        top_mod_odds: Vec::new(),
    }
}

/// Q20 and Greater Iron Runes, only if quality or a socket is still open and it pays.
pub(super) fn quality_and_iron_runes(ctx: &MoveContext) -> Option<CandidateMove> {
    let (parsed, pricing) = (ctx.parsed, ctx.pricing);
    let finished = project_unfinished_defences_for_poe2price(ctx.item_text, parsed)?;
    let cost = compute_finishing_cost(&ctx.meta, ctx.prices).total_div;
    if !cost.is_finite() || cost <= 0.0 {
        return None;
    }
    let cost_div = round_4dp(cost);
    let pays = pricing.projected_ml_div.is_none_or(|ml| ml > pricing.as_is_ml_div + cost_div);
    if !pays && pricing.as_is_ml_div > 0.0 {
        return None;
    }
    let observed = parsed.energy_shield.max(parsed.evasion).max(parsed.armour);
    let projected_es = pricing.projected_es.unwrap_or(observed);
    let label = if projected_es > parsed.energy_shield && parsed.energy_shield > 0 {
        format!("Q20 + Greater Iron Runes ({} -> {projected_es} ES)", parsed.energy_shield)
    } else {
        "Q20 + Greater Iron Runes".to_string()
    };
    Some(CandidateMove {
        move_id: "finish_q20_iron".to_string(),
        short_name: "Q20 + Iron Runes".to_string(),
        action_label: format!("Finish: {label}"),
        badge: "FINISH".to_string(),
        target_slot: "Header".to_string(),
        target_mod: label.clone(),
        cost_div,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain(label, Some(finished))],
        plan_steps: vec![
            "Apply Armourer's Scraps / Whetstones to Q20%".to_string(),
            "Socket Greater Iron Runes into empty sockets and list".to_string(),
        ],
        top_mod_odds: Vec::new(),
    })
}

/// Raise a Ring or Amulet to full quality with the Catalyst that fits its mods.
pub(super) fn catalyse(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    if !ctx.is_rare || ctx.has_veiled {
        return None;
    }
    let (catalyst, kind, target_q, label) =
        detect_jewellery_catalyst_plan(parsed, ctx.slot_id, has_max_quality_mod(parsed))?;
    let existing_kind = detect_existing_catalyst_kind(ctx.item_text);
    let existing_cat = existing_kind
        .as_deref()
        .and_then(catalyst_name_for_quality_kind);
    let same_kind = existing_cat == Some(catalyst)
        || existing_kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case(kind));
    if same_kind && parsed.quality >= target_q {
        return None;
    }
    let unit_div = require_price_div(ctx.prices, catalyst, warnings)?;
    // Switching catalyst kinds resets existing quality to 0%, so budget all `target_q` catalysts.
    let missing_q = if same_kind {
        target_q.saturating_sub(parsed.quality)
    } else {
        target_q
    };
    if missing_q == 0 {
        return None;
    }
    let finished = set_catalyst_quality(ctx.item_text, parsed, target_q, kind);
    let cat_short = catalyst.strip_suffix(" Catalyst").unwrap_or(catalyst);
    Some(CandidateMove {
        move_id: "finish_catalyse".to_string(),
        short_name: format!("{cat_short} Catalyst Q{target_q}%"),
        action_label: format!("Finish: {label}"),
        badge: "FINISH".to_string(),
        target_slot: "Quality".to_string(),
        target_mod: label.clone(),
        cost_div: round_4dp(f64::from(missing_q) * unit_div),
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain(label, Some(finished))],
        plan_steps: vec![
            format!("Apply ~{missing_q}x {catalyst} to reach Q{target_q}%"),
            "List catalyzed finished item on Trade2".to_string(),
        ],
        top_mod_odds: Vec::new(),
    })
}
