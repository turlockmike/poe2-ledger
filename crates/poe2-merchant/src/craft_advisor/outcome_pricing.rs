//! Stage C outcome pricing, ratio-anchor calibration, and clean Normal-base miss caps
//! (`craft_advisor::outcome_pricing`).
//!
//! Extracted from `craft_advisor/eval.rs` so Stage A (`v3_pricer.rs`) and Stage C share the exact
//! Single Source of Truth for `Q20 + Iron Runes` finishing cost (`estimate_simple_finish_cost_div`)
//! and `NormalBase` scaling/no-arbitrage guards.
//!
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::eval::canonical_state_hash;
use crate::craft_advisor::moves::{CandidateMove, CandidateOutcome};
use crate::local_model::{LocalFactorModel, ModelOverridesFile};
use crate::poe2price::{
    project_unfinished_defences_for_poe2price, projected_defences_preserving_non_iron_runes,
};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict, estimate_simple_finish_cost_div};
use poe2_craft_solver::{
    ParsedItem, Poe2Db, SolverPrices, is_attack_weapon_slot, parse_poe2_item, state_from_parsed,
};
use std::collections::HashMap;

/// Fallback `Orb of Annulment` Divine price used only when live `SolverPrices` has no entry.
pub const DEFAULT_ANNUL_FALLBACK_DIV: f64 = 0.40;

/// Resolve the live `Orb of Annulment` price in Divines (falling back to [`DEFAULT_ANNUL_FALLBACK_DIV`]).
#[inline]
pub(crate) fn resolve_annul_div(prices: &SolverPrices) -> f64 {
    prices
        .price_div("Orb of Annulment")
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DEFAULT_ANNUL_FALLBACK_DIV)
}

/// Cheapest matching-grade `Orb of Transmutation` price in Divines for an item of `min_ilvl`
/// (`Perfect >= 70`, `Greater >= 44`, else basic, falling back to any priced Transmute or `0.0`).
pub(crate) fn matching_transmute_cost_div(prices: &SolverPrices, min_ilvl: u8) -> f64 {
    let preferred: &[&str] = if min_ilvl >= 70 {
        &[
            "Perfect Orb of Transmutation",
            "Greater Orb of Transmutation",
            "Orb of Transmutation",
        ]
    } else if min_ilvl >= 44 {
        &["Greater Orb of Transmutation", "Orb of Transmutation"]
    } else {
        &["Orb of Transmutation"]
    };
    preferred
        .iter()
        .find_map(|name| prices.price_div(name).filter(|v| v.is_finite() && *v >= 0.0))
        .unwrap_or(0.0)
}

/// Fix 13A (Pure Economics): On an **unfractured** `Rarity: Magic` state originating from a
/// `NormalBase` floor `base_div`, `Orb of Annulment + Aug` is strictly dominated whenever buying a
/// fresh clean white base and clicking matching-grade `Transmute` is cheaper
/// (`annul_aug_cost_div >= base_div + transmute_cost_div`).
///
/// Fractured Magic items (`parsed.fractured_item` or any fractured mod) and expensive `NormalBase`
/// items (`0.654d < 9.40d`) are NEVER pruned.
pub fn is_dominated_normal_base_annul_aug(
    parsed: &ParsedItem,
    normal_base_floor_div: Option<f64>,
    annul_aug_cost_div: f64,
    min_ilvl: u8,
    prices: &SolverPrices,
) -> bool {
    let Some(base_div) = normal_base_floor_div else {
        return false;
    };
    if !base_div.is_finite() || base_div <= 0.0 || !annul_aug_cost_div.is_finite() {
        return false;
    }
    if parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured) {
        return false;
    }
    let transmute_div = matching_transmute_cost_div(prices, min_ilvl);
    annul_aug_cost_div >= base_div + transmute_div - 1e-6
}

/// Filter strictly dominated `magic_annul_augment*` resets from Depth-2+ continuation moves on an
/// unfractured `Magic` child originating from a `NormalBase` root (`Fix 13A`).
pub(crate) fn filter_dominated_normal_base_magic_resets(
    moves: &mut Vec<CandidateMove>,
    parsed: &ParsedItem,
    normal_base_floor_div: Option<f64>,
    prices: &SolverPrices,
) {
    if normal_base_floor_div.is_none()
        || !parsed.rarity.eq_ignore_ascii_case("Magic")
        || parsed.fractured_item
        || parsed.mods.iter().any(|m| m.fractured)
    {
        return;
    }
    moves.retain(|mv| {
        if !mv.move_id.starts_with("magic_annul_augment") {
            return true;
        }
        let min_ilvl = if mv.move_id == "magic_annul_augment" { 70 } else { 44 };
        !is_dominated_normal_base_annul_aug(
            parsed,
            normal_base_floor_div,
            mv.cost_div,
            min_ilvl,
            prices,
        )
    });
}

/// Fix 13B (No Scouring Orb in PoE2 1.0): Maximum terminal resale value for a bricked unfractured
/// `Rarity: Magic` `Transmute` miss on a `NormalBase` root `state_v0`.
///
/// Cleaning a bricked unfractured Magic item back to 0-mod Magic costs `Orb of Annulment`
/// (`annul_div`), so recovery value is `(state_v0 - annul_div).max(state_v0 * 0.35)`.
#[inline]
pub fn normal_base_magic_miss_cap(state_v0: f64, annul_div: f64) -> f64 {
    if !state_v0.is_finite() || state_v0 <= 0.0 {
        return 0.0;
    }
    let eff_annul = if annul_div.is_finite() && annul_div > 0.0 {
        annul_div
    } else {
        DEFAULT_ANNUL_FALLBACK_DIV
    };
    round_4dp((state_v0 - eff_annul).max(state_v0 * 0.35))
}

#[inline]
fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        let r = (v * 10_000.0).round() * 0.0001;
        if r == 0.0 { 0.0 } else { r }
    } else {
        0.0
    }
}

/// For a Normal crafting base anchored by `normal_base_prices.json`, when `LocalFactorModel`
/// overprices the clean Normal base relative to its live clearing floor (`as_is_ml_div > fair_div`),
/// return `(fair_div / as_is_ml_div).clamp(0.02, 1.0)`.
///
/// Applied in full to `Rarity: Normal` / `Rarity: Magic` synthesized outcomes, AND smoothly in
/// log-space to `Rarity: Rare` outcomes based on the outcome's raw model lift
/// `lift = raw_ml_div / as_is_ml_div.max(0.05)`:
/// - `lift <= 1.25`: full `normal_magic_scale` (eliminating the `Magic -> Rare` rarity-cliff
///   arbitrage where junk `Orb of Alchemy` / `Regal` bricks snapped back to `1.0x`),
/// - `lift in [1.25 .. 3.0]`: smooth log-space ramp `normal_magic_scale^(1 - t)`,
/// - `lift >= 3.0`: `1.0x` so genuine high-tier chase-mod Rare crafts are never crushed.
pub fn compute_normal_base_magic_scale(pricing: &V3PriceVerdict) -> f64 {
    if !pricing.is_normal_base_floor() {
        return 1.0;
    }
    let root_unified = pricing.fair_div;
    let root_ml = pricing.as_is_ml_div;
    if root_unified.is_finite()
        && root_unified > 0.0
        && root_ml.is_finite()
        && root_ml > root_unified
    {
        (root_unified / root_ml).clamp(0.02, 1.0)
    } else {
        1.0
    }
}

#[inline]
pub(super) fn is_normal_or_magic_item_text(txt: &str) -> bool {
    txt.lines().take(6).any(|l| {
        let t = l.trim();
        t.eq_ignore_ascii_case("Rarity: Magic") || t.eq_ignore_ascii_case("Rarity: Normal")
    })
}

#[inline]
fn is_unfractured_magic_item_text(txt: &str) -> bool {
    txt.lines()
        .take(6)
        .any(|l| l.trim().eq_ignore_ascii_case("Rarity: Magic"))
        && !txt.contains("(fractured)")
        && !txt.contains("Fractured Item")
}

/// Effective outcome calibration scale mapping raw `LocalFactorModel` Rare/Magic/Normal outcome
/// valuations onto the root `V3PriceVerdict` scale.
///
/// Guards the lift denominator with `root_ml.max(0.05)` so sub-1c normal bases (e.g. a `0.0031d`
/// `Topaz Ring`) cannot escape `normal_magic_scale` on a `0.033d` junk-Rare noise blip.
#[inline]
pub fn effective_outcome_scale(
    txt: &str,
    raw_ml_div: f64,
    pricing: &V3PriceVerdict,
    base_scale: f64,
    normal_magic_scale: f64,
) -> f64 {
    if normal_magic_scale >= 1.0 {
        return base_scale;
    }
    if is_normal_or_magic_item_text(txt) {
        return base_scale * normal_magic_scale;
    }
    let root_ml = pricing.as_is_ml_div;
    if root_ml.is_finite()
        && root_ml > 0.0
        && raw_ml_div.is_finite()
        && raw_ml_div >= 0.0
    {
        let lift = raw_ml_div / root_ml.max(0.05);
        if lift <= 1.25 {
            base_scale * normal_magic_scale
        } else if lift >= 3.0 {
            base_scale
        } else {
            let t = ((lift - 1.25) / 1.75).clamp(0.0, 1.0);
            base_scale * normal_magic_scale.powf(1.0 - t)
        }
    } else {
        base_scale
    }
}

/// Effective outcome calibration scale for a specific candidate move & outcome.
///
/// For `NormalBase`-anchored `Orb of Alchemy` (`magic_alchemy*`) non-hit outcomes (`Mid`/`Miss` —
/// ordinary non-chase random 4-mod Rares), keep the full `normal_magic_scale` instead of letting
/// the `lift >= 3.0` chase-hit ramp turn scaling off.
#[inline]
pub(super) fn effective_outcome_scale_for_outcome(
    move_id: &str,
    is_hit: bool,
    txt: &str,
    raw_ml_div: f64,
    pricing: &V3PriceVerdict,
    scales: (f64, f64),
) -> f64 {
    let (base_scale, normal_magic_scale) = scales;
    if pricing.is_normal_base_floor()
        && move_id.starts_with("magic_alchemy")
        && !is_hit
        && normal_magic_scale < 1.0
    {
        return base_scale * normal_magic_scale;
    }
    effective_outcome_scale(txt, raw_ml_div, pricing, base_scale, normal_magic_scale)
}

/// PoE2 1.0 No-Arbitrage & One-Way Optionality helper: true for unfractured Rare -> Rare
/// deterministic `Perfect Essence` / `Verisium Alloy` / `Essence of Horror` conversions
/// (`essence_perfect_*` / `essence_cross_*` / `essence_horror` / `essence_horror_cross`, NOT
/// `Magic -> Rare` Greater Essences, NOT `BREACH`, NOT multi-variant random Essences, and NOT
/// scarce Fractured-item finishers such as `forgemark_plus_bloodvial -> Transcendent Alloy` or
/// 2-Fractured Gloves/Boots -> `Essence of Horror`).
pub(super) fn is_unfractured_rare_deterministic_essence_or_horror(cand: &CandidateMove) -> bool {
    let is_rare_essence_or_alloy = ((cand.badge.eq_ignore_ascii_case("ESSENCE")
        || cand.badge.eq_ignore_ascii_case("ALLOY"))
        && (cand.move_id.starts_with("essence_perfect_")
            || cand.move_id.starts_with("essence_cross_")))
        || (cand.badge.eq_ignore_ascii_case("HORROR")
            && (cand.move_id == "essence_horror"
                || cand.move_id == "essence_horror_cross"
                || cand.move_id.starts_with("essence_perfect_")
                || cand.move_id.starts_with("essence_cross_")));
    if !is_rare_essence_or_alloy || cand.outcomes.is_empty() {
        return false;
    }
    if cand.target_mod.contains(" variants)") {
        return false;
    }
    let has_fractured_item = cand.outcomes.iter().any(|o| {
        o.synthesized_text
            .as_deref()
            .is_some_and(|t| t.contains("(fractured)"))
    });
    !has_fractured_item
}

/// PoE2 1.0 No-Arbitrage & One-Way Optionality economic law:
/// 1. Regular single-element `Void Flux` (`move_id == "void_flux"`) is a cheap, one-way currency
///    that any buyer can apply themselves post-purchase; applying it speculatively pre-sale
///    destroys optionality for CI and Elemental-Res buyers, so `eval.rs` enforces `net_div <= 0.0`.
///    (`void_flux_hybrid` and reversible elemental swaps are NOT capped.)
/// 2. 100%-deterministic, zero-keeper-risk Rare -> Rare Perfect Essences, Verisium Alloys, and
///    `Essence of Horror` on unfractured items: when every removable mod on the removal side is
///    non-keeper (`is_zero_risk` or all outcomes `is_hit`), any buyer can purchase the base Rare
///    and click the Essence/Alloy/Horror for `cost_div` with zero keeper risk, so `eval.rs`
///    enforces `net_div <= 0.0`.
pub(super) fn is_buyer_accessible_one_way_conversion(cand: &CandidateMove) -> bool {
    if cand.move_id == "void_flux" {
        return true;
    }
    if !is_unfractured_rare_deterministic_essence_or_horror(cand) {
        return false;
    }
    cand.is_zero_risk || cand.outcomes.iter().all(|o| o.is_hit)
}

/// Economic No-Arbitrage predicate for plain `Orb of Alchemy` (`magic_alchemy`, ~0.003d cost) on
/// an unfractured `NormalBase`-anchored root (or its unfractured bricked `Magic` children):
/// clicking a 0.003d Alchemy Orb on a liquid white base (or wiping an unfractured Magic brick into
/// a random 4-mod Rare) cannot yield `E[Alchemy] > base_price_div` in market equilibrium.
/// Preserves fractured-base Alchemy (which keeps fractured mods) and single-hit synthetic tests.
pub(super) fn is_normal_base_alchemy_no_arb(
    cand: &CandidateMove,
    is_normal_base_root: bool,
) -> bool {
    if !is_normal_base_root || cand.move_id != "magic_alchemy" {
        return false;
    }
    if !cand.outcomes.iter().any(|o| !o.is_hit) {
        return false;
    }
    !cand.outcomes.iter().any(|o| {
        o.synthesized_text
            .as_deref()
            .is_some_and(|t| t.contains("(fractured)") || t.contains("Fractured Item"))
    })
}

/// Pure optionality cap on clean Normal bases (Fix 13B: PoE2 1.0 has no Orb of Scouring):
/// - An unfractured `Rarity: Magic` `Transmute` Miss (`!is_hit`) caps at
///   `(state_v0 - annul_div).max(state_v0 * 0.35)` (preserving real Annul recovery on multi-div
///   bases while blocking `100%` white-base refunds on cheap sub-Annul bases).
/// - On a `NormalBase`-anchored root, `Orb of Alchemy` `Miss` AND `Mid` outcomes (`!is_hit`,
///   non-chase ordinary 4-mod Rares) cannot exceed `state_v0`.
pub(super) fn cap_normal_base_miss_outcomes(
    move_id: &str,
    outcomes: &[CandidateOutcome],
    state_v0: f64,
    is_normal_base_root: bool,
    annul_div: f64,
    resolved_v0: &mut [f64],
) {
    if !state_v0.is_finite() || state_v0 <= 0.0 {
        return;
    }
    let cap = round_4dp(state_v0);
    if move_id.starts_with("magic_transmute") {
        let magic_cap = normal_base_magic_miss_cap(state_v0, annul_div);
        for (out_idx, out) in outcomes.iter().enumerate() {
            if !out.is_hit
                && let Some(txt) = out.synthesized_text.as_deref()
            {
                let eff_cap = if is_unfractured_magic_item_text(txt) {
                    magic_cap
                } else if is_normal_or_magic_item_text(txt) {
                    cap
                } else {
                    continue;
                };
                if resolved_v0[out_idx] > eff_cap {
                    resolved_v0[out_idx] = eff_cap;
                }
            }
        }
    } else if is_normal_base_root && move_id.starts_with("magic_alchemy") {
        for (out_idx, out) in outcomes.iter().enumerate() {
            if !out.is_hit
                && (out.label.starts_with("Miss") || out.label.starts_with("Mid"))
                && resolved_v0[out_idx] > cap
            {
                resolved_v0[out_idx] = cap;
            }
        }
    }
}

/// Apply the same clean-base Miss/Mid optionality cap to the Hop-1 `v0_by_canon_hash` table so
/// Bellman continuation expansion sees honest terminal values on `Transmute` misses and
/// `NormalBase` `Orb of Alchemy` `Mid`/`Miss` outcomes.
pub(super) fn cap_root_normal_base_miss_v0(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    root_unified: f64,
    annul_div: f64,
    v0_by_canon_hash: &mut HashMap<String, f64>,
) {
    if !root_unified.is_finite() || root_unified <= 0.0 {
        return;
    }
    let is_normal_base = pricing.is_normal_base_floor();
    let magic_cap = normal_base_magic_miss_cap(root_unified, annul_div);
    for cand in candidates {
        let is_transmute = cand.move_id.starts_with("magic_transmute");
        let is_alch_normal = is_normal_base && cand.move_id.starts_with("magic_alchemy");
        if !is_transmute && !is_alch_normal {
            continue;
        }
        for out in &cand.outcomes {
            if out.is_hit {
                continue;
            }
            let Some(ref txt) = out.synthesized_text else {
                continue;
            };
            let eff_cap = if is_transmute {
                if is_unfractured_magic_item_text(txt) {
                    magic_cap
                } else if is_normal_or_magic_item_text(txt) {
                    root_unified
                } else {
                    continue;
                }
            } else if out.label.starts_with("Miss") || out.label.starts_with("Mid") {
                root_unified
            } else {
                continue;
            };
            let ch = canonical_state_hash(txt);
            if let Some(v) = v0_by_canon_hash.get_mut(&ch)
                && *v > eff_cap
            {
                *v = eff_cap;
            }
        }
    }
}

/// Compute the bounded ratio-anchor calibration factor mapping `poe2price -m` outcome estimates
/// onto the V3 Unified Live Pricer's scale (`[0.01, 4.0]`).
///
/// Using a deep lower bound (`0.01`) guarantees that even when `poe2price -m` severely overprices
/// a low-value item compared to live Trade2 comps (e.g., `5.0d` ML vs `0.064d` live floor on
/// `Torment Rook`), an unchanged/identity outcome still anchors strictly to `root_unified`
/// instead of inventing a fake `+2.3d` jackpot.
pub fn compute_ratio_anchor_scale(pricing: &V3PriceVerdict) -> f64 {
    let root_unified = pricing.fair_div;
    let root_ml = if pricing.as_is_ml_div >= 0.02 {
        pricing.as_is_ml_div
    } else {
        pricing.projected_ml_div.unwrap_or(0.0)
    };
    let has_live_anchor = pricing
        .live_comps
        .as_ref()
        .is_some_and(|lc| lc.comp_count > 0)
        && matches!(
            pricing.source,
            V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique
        );
    if has_live_anchor && root_ml >= 0.02 && root_unified.is_finite() && root_unified > 0.0 {
        (root_unified / root_ml).clamp(0.01, 4.0)
    } else {
        1.0
    }
}

/// Adapter allowing [`crate::craft_advisor::eval::compute_policy_continuations`] to accept
/// either plain `Option<f64>` prices (backwards-compatible test oracles) or `Option<(f64, u8)>`
/// `(price_div, confidence)` pairs returned for free by [`price_outcome_texts_with_conf_and_cpd`].
pub trait BatchPriceItem: Copy {
    fn price_and_conf(self) -> Option<(f64, Option<u8>)>;
}

impl BatchPriceItem for Option<f64> {
    #[inline]
    fn price_and_conf(self) -> Option<(f64, Option<u8>)> {
        self.map(|v| (v, None))
    }
}

impl BatchPriceItem for Option<(f64, u8)> {
    #[inline]
    fn price_and_conf(self) -> Option<(f64, Option<u8>)> {
        self.map(|(v, c)| (v, Some(c.min(95))))
    }
}

impl BatchPriceItem for Option<(f64, Option<u8>)> {
    #[inline]
    fn price_and_conf(self) -> Option<(f64, Option<u8>)> {
        self.map(|(v, c)| (v, c.map(|x| x.min(95))))
    }
}

/// Score synthesized Stage C / Depth-2+ outcome texts purely with an already-loaded
/// [`LocalFactorModel`] + [`ModelOverridesFile`] using fast scalar inference
/// (`predict_item_local_fast`), returning `(price_div, confidence)` together with zero extra
/// model evaluations, projecting unfinished `Q0`/empty-socket defences apples-to-apples with
/// Stage A (`v3_pricer.rs`) AND subtracting [`estimate_simple_finish_cost_div`] before comparing
/// `net_proj > as_is_div`.
pub fn price_outcome_texts_with_conf_and_cpd(
    texts: &[&str],
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
    chaos_per_div: f64,
    pdb: &Poe2Db,
) -> Vec<Option<(f64, u8)>> {
    if texts.is_empty() {
        return Vec::new();
    }

    let score_one = |txt: &str| -> Option<(f64, u8)> {
        let parsed = parse_poe2_item(txt, pdb).ok()?;
        if parsed.rarity.eq_ignore_ascii_case("Unique") {
            return None;
        }
        let as_is_pred = model.predict_item_local_fast(
            overrides,
            &parsed.slot_key,
            &parsed.base_type,
            txt,
            &parsed,
            ex_per_div,
        );
        let mut best_div = as_is_pred.price_div;
        let mut best_conf = as_is_pred.confidence.min(95) as u8;
        // Project unfinished Q0/empty-socket defences apples-to-apples with Stage A (`v3_pricer.rs`),
        // subtracting the exact `Q20 + Iron Runes` finishing cost before comparing `net_proj > best_div`.
        if let Some(proj_txt) = project_unfinished_defences_for_poe2price(txt, &parsed) {
            let (_st, meta) = state_from_parsed(&parsed);
            let finish_cost_div = estimate_simple_finish_cost_div(&parsed, &meta, chaos_per_div);
            let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
            let (proj_a, proj_b, proj_c, _) =
                projected_defences_preserving_non_iron_runes(&parsed, false);
            let mut pp = parsed.clone();
            pp.quality = pp.quality.max(20);
            pp.sockets = pp.sockets.max(meta.sockets);
            if is_atk_weapon {
                if proj_a > 0 {
                    pp.total_dps = f64::from(proj_a).max(pp.total_dps);
                }
                if proj_b > 0 {
                    pp.phys_dps = f64::from(proj_b).max(pp.phys_dps);
                }
            } else {
                if pp.energy_shield > 0 || meta.base_es > 0 {
                    pp.energy_shield = proj_a.max(pp.energy_shield);
                }
                if pp.evasion > 0 || meta.base_ev > 0 {
                    pp.evasion = proj_b.max(pp.evasion);
                }
                if pp.armour > 0 || meta.base_ar > 0 {
                    pp.armour = proj_c.max(pp.armour);
                }
            }
            let proj_pred = model.predict_item_local_fast(
                overrides,
                &pp.slot_key,
                &pp.base_type,
                &proj_txt,
                &pp,
                ex_per_div,
            );
            let proj_div = proj_pred.price_div;
            let net_proj = round_4dp((proj_div - finish_cost_div).max(0.0));
            if proj_div.is_finite() && net_proj > best_div {
                best_div = net_proj;
                best_conf = proj_pred.confidence.min(95) as u8;
            }
        }
        (best_div.is_finite() && best_div > 0.0).then_some((best_div, best_conf))
    };

    let n_threads = if texts.len() >= 16 {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(4)
            .min(texts.len() / 8)
            .max(1)
    } else {
        1
    };
    if n_threads <= 1 {
        return texts.iter().map(|&txt| score_one(txt)).collect();
    }
    let chunk_size = texts.len().div_ceil(n_threads);
    let mut chunks_iter = texts.chunks(chunk_size);
    let first_chunk = chunks_iter.next().unwrap_or(&[]);
    let mut results: Vec<Option<(f64, u8)>> = Vec::with_capacity(texts.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = chunks_iter
            .map(|chunk| scope.spawn(move || chunk.iter().map(|&txt| score_one(txt)).collect::<Vec<_>>()))
            .collect();
        // Run chunk 0 on the calling thread to eliminate 1 thread spawn and reuse warm caches.
        results.extend(first_chunk.iter().map(|&txt| score_one(txt)));
        for h in handles {
            if let Ok(part) = h.join() {
                results.extend(part);
            }
        }
    });
    results
}

/// Score synthesized Stage C / Depth-2 outcome texts purely with an already-loaded
/// [`LocalFactorModel`] + [`ModelOverridesFile`] using fast scalar inference
/// (`predict_item_local_fast`), projecting unfinished `Q0`/empty-socket defences apples-to-apples
/// with Stage A (`v3_pricer.rs`) AND subtracting [`estimate_simple_finish_cost_div`] before
/// comparing `net_proj > as_is_div`.
pub fn price_outcome_texts_with_loaded_model_and_cpd(
    texts: &[&str],
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
    chaos_per_div: f64,
    pdb: &Poe2Db,
) -> Vec<Option<f64>> {
    price_outcome_texts_with_conf_and_cpd(texts, model, overrides, ex_per_div, chaos_per_div, pdb)
        .into_iter()
        .map(|opt| opt.map(|(v, _)| v))
        .collect()
}

/// Score synthesized Stage C / Depth-2 outcome texts purely with an already-loaded
/// [`LocalFactorModel`] + [`ModelOverridesFile`], using the default `chaos_per_div` fallback
/// (`25.0`, matching [`estimate_simple_finish_cost_div`]) when live currency rates are unavailable.
pub fn price_outcome_texts_with_loaded_model(
    texts: &[&str],
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
    pdb: &Poe2Db,
) -> Vec<Option<f64>> {
    price_outcome_texts_with_loaded_model_and_cpd(texts, model, overrides, ex_per_div, 0.0, pdb)
}
