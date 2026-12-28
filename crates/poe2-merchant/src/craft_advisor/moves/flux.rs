//! Void Flux: an Elemental Resistance becomes a Chaos Resistance of the same tier.
//!
//! Economic law (PoE2 1.0 No-Arbitrage & One-Way Optionality): `Void Flux` is a cheap, one-way
//! currency that any buyer can apply themselves post-purchase. Speculatively applying it pre-sale
//! destroys buyer optionality (locking out CI and Elemental-Res buyers), so `eval.rs` enforces the
//! no-arbitrage upper bound (`E[V(after)] <= V(before) + cost_div`, `net_div <= 0.0`).

use super::prices::require_price_div;
use super::rules::{has_explicit_chaos_res, is_single_ele_res_suffix, slot_num_label};
use super::{CandidateMove, CandidateOutcome, MoveContext, short_mod_snippet};
use crate::craft_advisor::synth::{replace_ele_res_with_chaos_res, void_flux_chaos_res_pct};

pub(super) fn void_flux(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    if has_explicit_chaos_res(parsed) {
        return None;
    }
    let resistances: Vec<usize> =
        (0..parsed.mods.len()).filter(|&i| is_single_ele_res_suffix(&parsed.mods[i])).collect();
    let &first = resistances.first()?;
    let cost_div = require_price_div(ctx.prices, "Void Flux", warnings)?;
    let outcomes = resistances
        .iter()
        .map(|&i| {
            let m = &parsed.mods[i];
            let chaos_pct = void_flux_chaos_res_pct(m);
            CandidateOutcome {
                prob: 1.0 / resistances.len() as f64,
                ..CandidateOutcome::certain(
                    format!("{} -> +{chaos_pct}% Chaos Res", short_mod_snippet(&m.text)),
                    Some(replace_ele_res_with_chaos_res(ctx.item_text, parsed, i)),
                )
            }
        })
        .collect();
    Some(CandidateMove {
        move_id: "void_flux".to_string(),
        short_name: "Void Flux".to_string(),
        action_label: "Void Flux (Ele Res -> Same-Tier Chaos Res)".to_string(),
        badge: "FLUX".to_string(),
        target_slot: slot_num_label(parsed, first),
        target_mod: short_mod_snippet(&parsed.mods[first].text),
        cost_div,
        // Void Flux is one-way and destroys buyer optionality; eval.rs enforces the no-arbitrage cap.
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            "Apply Void Flux to convert an explicit Elemental Resistance to same-tier Chaos Resistance"
                .to_string(),
            format!(
                "Buyer can Void Flux for ~{cost_div:.2}d; one-way (locks out CI/Ele-Res buyers)"
            ),
        ],
        top_mod_odds: Vec::new(),
    })
}
