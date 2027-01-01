//! Void Flux: an Elemental Resistance (or Desecrated hybrid `<Ele> and Chaos Resistances`) becomes
//! a pure Chaos Resistance of the same tier.
//!
//! Economic law (PoE2 1.0 No-Arbitrage & One-Way Optionality):
//! - On a regular single-element resistance (`move_id = "void_flux"`), `Void Flux` is a cheap,
//!   one-way currency that any buyer can apply post-purchase; applying it speculatively pre-sale
//!   locks out CI and Elemental-Res buyers, so `eval.rs` enforces `net_div <= 0.0`.
//! - On a Desecrated hybrid `<Ele> and Chaos Resistances` suffix (`move_id = "void_flux_hybrid"`),
//!   the item already has Chaos Resistance (no CI optionality lost) and upgrading `+(13-17)%`
//!   hybrid Chaos Res into pure T1 `+25%` Chaos Res unlocks Trade2 `>= 24% Chaos Res` buyer
//!   filters, so `eval.rs` evaluates its real model EV honestly without an artificial zero clamp.

use super::prices::require_price_div;
use super::rules::{
    has_explicit_chaos_res, is_hybrid_ele_chaos_res_suffix, is_single_ele_res_suffix,
    slot_num_label,
};
use super::{CandidateMove, CandidateOutcome, MoveContext, short_mod_snippet};
use crate::craft_advisor::synth::{
    replace_ele_res_with_chaos_res, replace_hybrid_ele_chaos_with_ele, void_flux_chaos_res_pct,
};
use poe2_craft_solver::state::{SLOT_AMULET, SLOT_RING};

pub(super) fn void_flux(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    if has_explicit_chaos_res(parsed) {
        return None;
    }
    let resistances: Vec<usize> =
        (0..parsed.mods.len()).filter(|&i| is_single_ele_res_suffix(&parsed.mods[i])).collect();
    let &first = resistances.first()?;
    let cost_div = require_price_div(ctx.prices, "Void Flux", warnings)?;
    let has_hybrid = resistances.iter().any(|&i| is_hybrid_ele_chaos_res_suffix(&parsed.mods[i]));
    let all_hybrid = resistances.iter().all(|&i| is_hybrid_ele_chaos_res_suffix(&parsed.mods[i]));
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
    let mut plan_steps = vec![if has_hybrid {
        "Apply Void Flux (converts Desecrated hybrid Ele+Chaos Res into pure same-tier Chaos Res)"
            .to_string()
    } else {
        "Apply Void Flux to convert an explicit Elemental Resistance to same-tier Chaos Resistance"
            .to_string()
    }];
    if has_hybrid {
        plan_steps.push(
            "Upgrades hybrid Ele+Chaos Res into pure same-tier Chaos Res (matches Trade2 >= 24% Chaos Res buyer filters)"
                .to_string(),
        );
    } else {
        plan_steps.push(format!(
            "Buyer can Void Flux for ~{cost_div:.2}d; one-way (locks out CI/Ele-Res buyers)"
        ));
    }
    let action_label = if has_hybrid {
        "Void Flux (Hybrid Ele+Chaos Res -> Same-Tier Chaos Res)".to_string()
    } else {
        "Void Flux (Ele Res -> Same-Tier Chaos Res)".to_string()
    };
    Some(CandidateMove {
        move_id: if has_hybrid {
            "void_flux_hybrid".to_string()
        } else {
            "void_flux".to_string()
        },
        short_name: "Void Flux".to_string(),
        action_label,
        badge: "FLUX".to_string(),
        target_slot: slot_num_label(parsed, first),
        target_mod: short_mod_snippet(&parsed.mods[first].text),
        cost_div,
        is_zero_risk: all_hybrid,
        outcomes,
        plan_steps,
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}

/// PoE2 1.0 Elemental Fluxes (`Blazing Flux` / `Chilling Flux` / `Crackling Flux`) on a revealed
/// Desecrated hybrid `<Ele> and Chaos Resistances` suffix: switches the elemental half at identical
/// tier (e.g. Ulaman `Lightning and Chaos` -> `Fire and Chaos` for `Xoph's Catalyst` multi-mod
/// synergy).
///
/// Restricted to Rings & Amulets (`SLOT_RING | SLOT_AMULET`) where Breach Catalysts can actually
/// be applied. On non-Catalyst slots (Armour, Focus, Belt, Weapons), swapping Fire/Cold/Lightning
/// via a cheap Elemental Flux has zero Catalyst synergy and is a buyer-accessible one-click swap
/// that otherwise manufactures sparse-sample noise arbitrage inside Bellman continuation.
pub(super) fn elemental_flux_hybrid(
    ctx: &MoveContext,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    if !matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET) {
        return Vec::new();
    }
    let parsed = ctx.parsed;
    let hybrids: Vec<usize> = (0..parsed.mods.len())
        .filter(|&i| is_hybrid_ele_chaos_res_suffix(&parsed.mods[i]))
        .collect();
    if hybrids.is_empty() {
        return Vec::new();
    }
    let mut moves = Vec::new();
    for &(flux_name, move_slug, target_ele, target_needle) in &[
        ("Blazing Flux", "blazing_flux", "Fire", "to fire"),
        ("Chilling Flux", "chilling_flux", "Cold", "to cold"),
        ("Crackling Flux", "crackling_flux", "Lightning", "to lightning"),
    ] {
        // Cannot convert to an element the item already has as an explicit resistance suffix.
        let already_has_target_res = parsed.mods.iter().any(|m| {
            let low = m.text.to_ascii_lowercase();
            !low.contains("minions")
                && (low.contains(&format!("{target_needle} resistance"))
                    || low.contains(&format!("{target_needle} and chaos resistances")))
        });
        if already_has_target_res {
            continue;
        }
        let eligible: Vec<usize> = hybrids
            .iter()
            .copied()
            .filter(|&i| !parsed.mods[i].text.to_ascii_lowercase().contains(target_needle))
            .collect();
        let Some(&first) = eligible.first() else {
            continue;
        };
        let Some(cost_div) = ctx.prices.price_div(flux_name) else {
            continue;
        };
        let outcomes = eligible
            .iter()
            .map(|&i| {
                let m = &parsed.mods[i];
                CandidateOutcome {
                    prob: 1.0 / eligible.len() as f64,
                    ..CandidateOutcome::certain(
                        format!(
                            "{} -> {target_ele} and Chaos Res",
                            short_mod_snippet(&m.text)
                        ),
                        Some(replace_hybrid_ele_chaos_with_ele(
                            ctx.item_text,
                            parsed,
                            i,
                            target_ele,
                        )),
                    )
                }
            })
            .collect();
        moves.push(CandidateMove {
            move_id: move_slug.to_string(),
            short_name: flux_name.to_string(),
            action_label: format!("{flux_name} (Hybrid Ele+Chaos -> {target_ele}+Chaos Res)"),
            badge: "FLUX".to_string(),
            target_slot: slot_num_label(parsed, first),
            target_mod: short_mod_snippet(&parsed.mods[first].text),
            cost_div,
            is_zero_risk: false,
            outcomes,
            plan_steps: vec![format!(
                "Apply {flux_name} to convert Desecrated hybrid resistance to {target_ele} and Chaos Resistances (enables matching Catalyst scaling on both stats)"
            )],
            top_mod_odds: Vec::new(),
            ..Default::default()
        });
    }
    moves
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_model::{LocalFactorModel, ModelOverridesFile};
    use crate::v3_pricer::V3PriceVerdict;
    use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};

    #[test]
    fn void_and_blazing_flux_work_on_desecrated_hybrid_lightning_chaos_ring() {
        let txt = "Item Class: Rings\nRarity: Rare\nDoom Band\nAmethyst Ring\n--------\nItem Level: 82\n--------\n+13% to Chaos Resistance (implicit)\n--------\nAdds 15 to 27 Physical Damage to Attacks\n+110 to maximum Life\n+16% to all Elemental Resistances\n18% increased Rarity of Items found\n+19% to Lightning and Chaos Resistances (desecrated)";
        let pdb = Poe2Db::empty();
        let mut parsed = parse_poe2_item(txt, &pdb).unwrap();
        // Ensure suffix side is set (plain Ctrl+C without poe2db)
        if let Some(m) = parsed.mods.last_mut() {
            m.side = "suffix".to_string();
            m.desecrated = true;
        }
        let mut prices = SolverPrices {
            cpd: 15.0,
            ex_per_div: 350.0,
            ..Default::default()
        };
        prices
            .prices_chaos
            .insert(poe2_craft_solver::normalize_price_key("Void Flux"), 5.0);
        prices
            .prices_chaos
            .insert(poe2_craft_solver::normalize_price_key("Blazing Flux"), 2.0);
        let verdict = V3PriceVerdict::default();
        let model = LocalFactorModel::default();
        let overrides = ModelOverridesFile::default();
        let ctx = MoveContext::new(&parsed, txt, &pdb, &prices, &verdict, &model, &overrides);

        let mut warnings = Vec::new();
        let vf = void_flux(&ctx, &mut warnings)
            .expect("Void Flux must be eligible on Desecrated T1 Lightning+Chaos hybrid suffix");
        assert_eq!(vf.outcomes.len(), 1);
        assert!(
            vf.outcomes[0]
                .synthesized_text
                .as_deref()
                .unwrap_or("")
                .contains("+25% to Chaos Resistance"),
            "T1 Lightning+Chaos (+19%) must Void Flux into T1 +25% Chaos Res, got {:?}",
            vf.outcomes[0].synthesized_text
        );

        let ef = elemental_flux_hybrid(&ctx, &mut warnings);
        let blazing = ef
            .iter()
            .find(|m| m.move_id == "blazing_flux")
            .expect("Blazing Flux must be offered to convert Lightning+Chaos -> Fire+Chaos");
        assert!(
            blazing.outcomes[0]
                .synthesized_text
                .as_deref()
                .unwrap_or("")
                .contains("+19% to Fire and Chaos Resistances"),
            "Blazing Flux must synthesize +19% to Fire and Chaos Resistances, got {:?}",
            blazing.outcomes[0].synthesized_text
        );
    }

    #[test]
    fn p0_1_elemental_flux_hybrid_skipped_on_non_catalyst_slots_like_focus() {
        let focus_txt = "Item Class: Foci\nRarity: Rare\nTest Focus\nLeyline Focus\n--------\nEnergy Shield: 270 (augmented)\n--------\nItem Level: 81\n--------\n+1 to Level of all Spell Skills\n78% increased Energy Shield\n+80 to maximum Energy Shield\n25% increased Cooldown Recovery Rate (fractured)\n+15% to Fire and Chaos Resistances (desecrated)\n--------\nFractured Item";
        let pdb = Poe2Db::empty();
        let mut parsed = parse_poe2_item(focus_txt, &pdb).unwrap();
        if let Some(m) = parsed.mods.last_mut() {
            m.side = "suffix".to_string();
            m.desecrated = true;
        }
        let mut prices = SolverPrices {
            cpd: 15.0,
            ex_per_div: 350.0,
            ..Default::default()
        };
        for name in ["Void Flux", "Blazing Flux", "Chilling Flux", "Crackling Flux"] {
            prices
                .prices_chaos
                .insert(poe2_craft_solver::normalize_price_key(name), 2.0);
        }
        let verdict = V3PriceVerdict::default();
        let model = LocalFactorModel::default();
        let overrides = ModelOverridesFile::default();
        let ctx = MoveContext::new(&parsed, focus_txt, &pdb, &prices, &verdict, &model, &overrides);

        let mut warnings = Vec::new();
        let ef = elemental_flux_hybrid(&ctx, &mut warnings);
        assert!(
            ef.is_empty(),
            "Non-Catalyst slot (Focus) must NOT emit Blazing/Chilling/Crackling Flux, got {:?}",
            ef.iter().map(|m| &m.move_id).collect::<Vec<_>>()
        );
        // Void Flux (hybrid Ele+Chaos -> pure Chaos Res) remains eligible on Focus!
        assert!(
            void_flux(&ctx, &mut warnings).is_some(),
            "Void Flux must remain eligible on Focus Desecrated hybrid Ele+Chaos suffix"
        );
    }
}
