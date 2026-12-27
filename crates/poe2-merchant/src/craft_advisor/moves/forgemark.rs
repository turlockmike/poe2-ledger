//! One Forgemark on the weakest mod, or two stacked on the two weakest ones before a single reveal. Each mark
//! becomes one random mod of the same side (`FORGEMARK_REVEAL`).

use super::prices::{require_price_div, round_4dp};
use super::rules::{slot_forgemark_name, slot_num_label};
use super::{
    CandidateMove, CandidateOutcome, MoveContext, OutcomeAlgebra, format_top_odds_line,
    is_combined_hybrid_es_trap, short_mod_snippet,
};
use crate::craft_advisor::pool_eval::ExactPoolEval;
use crate::craft_advisor::synth::remove_two_mods_and_add;
use poe2_craft_solver::estimates::FORGEMARK_REVEAL;

/// A mod to mark, and what its reveal can bring.
struct Mark {
    idx: usize,
    factor: f64,
    slot: String,
    snippet: String,
    reveal: ExactPoolEval,
}

impl Mark {
    fn new(ctx: &MoveContext, (idx, factor): (usize, f64)) -> Option<Self> {
        let target = &ctx.parsed.mods[idx];
        Some(Self {
            idx,
            factor,
            slot: slot_num_label(ctx.parsed, idx),
            snippet: short_mod_snippet(&target.text),
            reveal: ctx.draw_one(&target.side, Some((idx, factor)), true, "Reveal")?,
        })
    }

    fn hit_chance(&self) -> f64 {
        let hits = self.reveal.outcomes.iter().filter(|o| o.is_hit);
        hits.map(|o| o.prob).sum::<f64>().clamp(0.0, 1.0)
    }

    /// The mod a miss is most like, or nothing.
    fn missed_mod(&self) -> &str {
        let miss = self.reveal.outcomes.iter().find(|o| !o.is_hit);
        miss.and_then(|o| o.label.strip_prefix("Miss ")).unwrap_or("")
    }
}

pub(super) fn one_or_two(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let parsed = ctx.parsed;
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    if is_fractured || parsed.ilvl < 65 {
        return Vec::new();
    }
    let (weak, has_keeper) = weak_mods(ctx);
    let Some(&weakest) = weak.first().filter(|_| has_keeper) else {
        return Vec::new();
    };
    let currency = slot_forgemark_name(ctx.slot_id, ctx.prices);
    let Some(unit_div) = require_price_div(ctx.prices, currency, warnings) else {
        return Vec::new();
    };
    let Some(first) = Mark::new(ctx, weakest) else {
        return Vec::new();
    };
    let second = weak.get(1).and_then(|&target| Mark::new(ctx, target));
    let two = second.and_then(|second| two_marks(ctx, currency, unit_div, &first, &second));
    let mut moves = vec![one_mark(currency, unit_div, first)];
    moves.extend(two);
    moves
}

/// The mods worth replacing with their value factors, weakest first, and whether any mod is worth keeping.
/// A merged energy shield line can hold two mods, so marking it could lose both; it is never a target.
fn weak_mods(ctx: &MoveContext) -> (Vec<(usize, f64)>, bool) {
    let mods = &ctx.parsed.mods;
    let merged_es = is_combined_hybrid_es_trap(ctx.parsed);
    let may_be_two_mods = |i: usize| {
        merged_es && mods[i].side == "prefix" && mods[i].text.to_ascii_lowercase().contains("increased energy shield")
    };
    let mut ranked: Vec<(usize, f64)> = (0..mods.len())
        .filter(|&i| !mods[i].fractured && !mods[i].crafted && !may_be_two_mods(i))
        .map(|i| (i, ctx.mod_factor(i)))
        .collect();
    ranked.sort_by(|&(a, fa), &(b, fb)| {
        fa.total_cmp(&fb)
            .then_with(|| mods[b].tier.cmp(&mods[a].tier))
            .then_with(|| mods[a].ilvl.cmp(&mods[b].ilvl))
    });
    let replaceable = ranked.len();
    ranked.retain(|&(i, f)| {
        let tier = mods[i].tier;
        f <= 1.25 && (tier == 0 || tier >= 2 || f <= 1.05)
    });
    let has_keeper = replaceable > ranked.len() || mods.iter().any(|m| m.crafted);
    (ranked, has_keeper)
}

fn one_mark(currency: &str, unit_div: f64, mark: Mark) -> CandidateMove {
    let Mark { slot, snippet, reveal, .. } = mark;
    let mut plan_steps = vec![
        format!("Apply {currency} targeting {slot} ({snippet}) — 0% risk to kept mods"),
        "Click Reveal at Reforging Bench (locks revealed mod as Fractured)".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&reveal));
    CandidateMove {
        move_id: "forgemark_1x".to_string(),
        short_name: format!("1x {currency}"),
        action_label: format!("{currency} on {slot} ({snippet})"),
        badge: "HIDE".to_string(),
        target_slot: slot,
        target_mod: snippet,
        cost_div: unit_div,
        is_zero_risk: false,
        outcomes: reveal.outcomes,
        plan_steps,
        top_mod_odds: reveal.top_mod_odds,
    }
}

/// Both marks at once, with the two reveals counted as independent.
fn two_marks(ctx: &MoveContext, currency: &str, unit_div: f64, a: &Mark, b: &Mark) -> Option<CandidateMove> {
    let mods = &ctx.parsed.mods;
    let top_a = a.reveal.top_mod_odds.first()?.mod_text.as_str();
    // Never put the same mod on one side twice.
    let same_side = mods[a.idx].side.eq_ignore_ascii_case(&mods[b.idx].side);
    let mut options_b = b.reveal.top_mod_odds.iter().map(|o| o.mod_text.as_str());
    let top_b = options_b.find(|t| !same_side || !t.eq_ignore_ascii_case(top_a))?;
    if top_a.is_empty() || top_b.is_empty() {
        return None;
    }
    let outcomes = two_mark_outcomes(ctx, a, b, top_a, top_b);
    if outcomes.is_empty() {
        return None;
    }
    let (slot_a, slot_b) = (&a.slot, &b.slot);
    Some(CandidateMove {
        move_id: "forgemark_2x".to_string(),
        short_name: format!("2x {currency}"),
        action_label: format!("2x Stacked {currency} on {slot_a} + {slot_b} before Single Reveal"),
        badge: "HIDE".to_string(),
        target_slot: format!("{slot_a}+{slot_b}"),
        target_mod: format!("{} + {}", a.snippet, b.snippet),
        cost_div: round_4dp(2.0 * unit_div),
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            format!("Apply 1st {currency} onto {slot_a} (DO NOT reveal yet!)"),
            format!("Apply 2nd {currency} onto {slot_b} before clicking Reveal"),
            "Click Reveal once to unveil & fracture both simultaneously".to_string(),
            format!(
                "Estimated odds: assumes {}, and counts the two reveals as independent",
                FORGEMARK_REVEAL.name
            ),
        ],
        top_mod_odds: a.reveal.top_mod_odds.clone(),
    })
}

/// Both hit, one hits, both miss. The outcomes with one hit are priced as the likelier of the two.
fn two_mark_outcomes(ctx: &MoveContext, a: &Mark, b: &Mark, top_a: &str, top_b: &str) -> Vec<CandidateOutcome> {
    let (hit_a, hit_b) = (a.hit_chance(), b.hit_chance());
    let (miss_a, miss_b) = ((1.0 - hit_a).max(0.0), (1.0 - hit_b).max(0.0));
    let (both, only_a, only_b, neither) =
        (hit_a * hit_b, hit_a * miss_b, miss_a * hit_b, (miss_a * miss_b).max(0.0));
    let sum = (both + only_a + only_b + neither).max(1e-9);
    let (both, only_a, only_b, neither) = (both / sum, only_a / sum, only_b / sum, neither / sum);
    let with_mods = |new_a: &str, new_b: &str| {
        Some(remove_two_mods_and_add(
            ctx.item_text,
            ctx.parsed,
            a.idx,
            Some(new_a).filter(|t| !t.is_empty()),
            b.idx,
            Some(new_b).filter(|t| !t.is_empty()),
            true,
        ))
    };

    let mut outcomes = Vec::with_capacity(3);
    if both > 1e-4 {
        let label = format!("Both hit ({} + {})", short_mod_snippet(top_a), short_mod_snippet(top_b));
        outcomes.push(CandidateOutcome {
            prob: both,
            ..CandidateOutcome::certain(label, with_mods(top_a, top_b))
        });
    }
    let one = only_a + only_b;
    if one > 1e-4 {
        let (label, text) = if only_a >= only_b {
            (
                format!("1 of 2 hit ({} + miss {})", short_mod_snippet(top_a), b.slot),
                with_mods(top_a, b.missed_mod()),
            )
        } else {
            (
                format!("1 of 2 hit (miss {} + {})", a.slot, short_mod_snippet(top_b)),
                with_mods(a.missed_mod(), top_b),
            )
        };
        outcomes.push(CandidateOutcome { prob: one, ..CandidateOutcome::certain(label, text) });
    }
    if neither > 1e-4 {
        outcomes.push(CandidateOutcome {
            prob: neither,
            is_hit: false,
            algebra: Some(OutcomeAlgebra::RemoveModFactor {
                removed_factor: (a.factor * b.factor).clamp(0.5, 25.0),
            }),
            ..CandidateOutcome::certain("Miss both reveals".to_string(), None)
        });
    }
    outcomes
}
