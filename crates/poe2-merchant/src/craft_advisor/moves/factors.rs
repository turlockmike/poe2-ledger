//! What a mod multiplies an item's price by: the root item's price factors first, learned curves second.

use super::MoveContext;
use crate::local_model::normalize_mod_key_and_roll;
use crate::poe2price::Poe2PriceModFactor;
use poe2_craft_solver::{
    ParsedItem, base_items_db, projected_defences, state_from_parsed,
};

/// Normalize a PoE2 modifier text into a number-agnostic lowercase template for matching against
/// Stage A `poe2price -m` `mod_factors`.
fn normalize_mod_for_factor_match(raw: &str) -> String {
    let stripped = crate::craft_advisor::synth::strip_inline_roll_ranges(raw);
    let mut low = stripped.to_ascii_lowercase();
    for tag in [
        "(fractured)",
        "(crafted)",
        "(desecrated)",
        "(implicit)",
        "(local)",
        "(rune)",
        "(enchant)",
        "— unscalable value",
        "– unscalable value",
        "- unscalable value",
        "(unscalable value)",
    ] {
        if low.contains(tag) {
            low = low.replace(tag, "");
        }
    }
    let mut out = String::with_capacity(low.len());
    let bytes = low.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            || ((bytes[i] == b'+' || bytes[i] == b'-')
                && i + 1 < bytes.len()
                && bytes[i + 1].is_ascii_digit())
        {
            if bytes[i] == b'+' || bytes[i] == b'-' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            out.push('#');
        } else if let Some(ch) = low[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Look up the multiplicative price factor for `mod_text` from Stage A `poe2price -m`
/// `mod_factors` (clamped to `[0.5, 25.0]`). Handles semicolon-duplicated factor lines emitted by
/// `poe2price -m` (e.g. `"+44 to Spirit; +44 to Spirit"`). Returns `None` if no match exists.
pub fn lookup_mod_factor(mod_text: &str, factors: &[Poe2PriceModFactor]) -> Option<f64> {
    if factors.is_empty() || mod_text.trim().is_empty() {
        return None;
    }
    let target_tmpl = normalize_mod_for_factor_match(mod_text);
    if target_tmpl.is_empty() {
        return None;
    }

    let mut concrete_prod = 1.0f64;
    let mut concrete_hits = 0u32;
    for f in factors {
        if !f.factor.is_finite() || f.factor <= 0.0 || f.text.trim().is_empty() {
            continue;
        }
        if f.text.trim().starts_with("pseudo_") {
            continue;
        }
        let matches = f
            .text
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .any(|seg| normalize_mod_for_factor_match(seg) == target_tmpl);
        if matches {
            concrete_prod *= f.factor;
            concrete_hits += 1;
        }
    }
    if concrete_hits > 0 {
        return Some(concrete_prod.clamp(0.5, 25.0));
    }

    let pseudo_key: Option<&str> =
        if target_tmpl.contains("to fire resistance") && !target_tmpl.contains("minions") {
            Some("pseudo_total_fire_resistance")
        } else if target_tmpl.contains("to cold resistance") && !target_tmpl.contains("minions") {
            Some("pseudo_total_cold_resistance")
        } else if target_tmpl.contains("to lightning resistance")
            && !target_tmpl.contains("minions")
        {
            Some("pseudo_total_lightning_resistance")
        } else if target_tmpl.contains("to chaos resistance") && !target_tmpl.contains("minions") {
            Some("pseudo_total_chaos_resistance")
        } else if target_tmpl.contains("all elemental resistances")
            && !target_tmpl.contains("minions")
        {
            Some("pseudo_total_elemental_resistance")
        } else if target_tmpl.contains("to maximum life") && !target_tmpl.contains("minions") {
            Some("pseudo_total_life")
        } else if target_tmpl.contains("increased movement speed")
            && !target_tmpl.contains("minions")
        {
            Some("pseudo_increased_movement_speed")
        } else {
            None
        };

    if let Some(pk) = pseudo_key {
        for f in factors {
            if f.factor.is_finite() && f.factor > 0.0 && f.text.trim().eq_ignore_ascii_case(pk) {
                return Some(f.factor.clamp(0.5, 25.0));
            }
        }
    }
    None
}

/// A header stat that the price model reads from the item's header rather than from local mods.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HeaderDefence {
    EnergyShield,
    Armour,
    Evasion,
    WeaponDps,
}

/// The header stats a local mod raises. Empty for non-local mods such as recharge rate, global
/// flat attack mods on jewellery (`to Attacks`), or minion defences.
fn header_defences(mod_key: &str) -> Vec<HeaderDefence> {
    let low = mod_key.to_ascii_lowercase();
    if ["minions", "recharge", "delay"].iter().any(|word| low.contains(word)) {
        return Vec::new();
    }
    let mut raised = Vec::new();
    if low == "+# to maximum energy shield"
        || low == "#% increased energy shield"
        || low.contains("increased armour and energy shield")
        || low.contains("increased evasion and energy shield")
    {
        raised.push(HeaderDefence::EnergyShield);
    }
    if low == "+# to armour" || low == "#% increased armour" || low.contains("increased armour and evasion") {
        raised.push(HeaderDefence::Armour);
    }
    if low == "+# to evasion rating" || low == "#% increased evasion rating" {
        raised.push(HeaderDefence::Evasion);
    }
    if low == "#% increased physical damage"
        || (low.starts_with("adds # to # ")
            && low.ends_with(" damage")
            && !low.contains("to attacks")
            && !low.contains("to spells"))
    {
        raised.push(HeaderDefence::WeaponDps);
    }
    raised
}

fn header_stat_positive(item: &ParsedItem, stat: HeaderDefence) -> bool {
    match stat {
        HeaderDefence::EnergyShield => item.energy_shield > 0,
        HeaderDefence::Armour => item.armour > 0,
        HeaderDefence::Evasion => item.evasion > 0,
        HeaderDefence::WeaponDps => item.total_dps.is_finite() && item.total_dps > 0.0,
    }
}

/// Compute the counterfactual header stats after removing local defence / weapon-DPS modifier
/// `mod_idx` using exact PoE2 1.0 projection math (`projected_defences` + `base_items_1_0.json`
/// base values, zero arbitrary `0.50` heuristics).
fn apply_counterfactual_local_removal(
    full_item: &ParsedItem,
    reduced: &mut ParsedItem,
    raised: &[HeaderDefence],
    mod_idx: usize,
    is_atk_weapon: bool,
) {
    let mut with_uncorrupted = full_item.clone();
    with_uncorrupted.corrupted = false;
    let (with_state, mut with_meta) = state_from_parsed(&with_uncorrupted);
    with_meta.actual_es = 0.0;
    with_meta.actual_ev = 0.0;
    with_meta.actual_ar = 0.0;
    let (with_a, with_b, with_c) = projected_defences(&with_state, &with_meta, false);

    let mut without_parsed = with_uncorrupted;
    if mod_idx < without_parsed.mods.len() {
        without_parsed.mods.remove(mod_idx);
    }
    let (without_state, mut without_meta) = state_from_parsed(&without_parsed);
    without_meta.actual_es = 0.0;
    without_meta.actual_ev = 0.0;
    without_meta.actual_ar = 0.0;
    let (wo_a, wo_b, wo_c) = projected_defences(&without_state, &without_meta, false);

    let base_spec = base_items_db().lookup(&full_item.base_type);

    for &stat in raised {
        match stat {
            HeaderDefence::EnergyShield if !is_atk_weapon => {
                if with_a > 0 && wo_a > 0 && wo_a < with_a {
                    let ratio = f64::from(wo_a) / f64::from(with_a);
                    reduced.energy_shield = (f64::from(full_item.energy_shield) * ratio)
                        .round()
                        .max(1.0) as i32;
                } else if let Some(spec) = base_spec
                    && spec.es > 0.0
                {
                    let base_q20 = (spec.es * 1.20).round() as i32;
                    reduced.energy_shield = base_q20.min(full_item.energy_shield).max(1);
                }
            }
            HeaderDefence::Evasion if !is_atk_weapon => {
                if with_b > 0 && wo_b > 0 && wo_b < with_b {
                    let ratio = f64::from(wo_b) / f64::from(with_b);
                    reduced.evasion = (f64::from(full_item.evasion) * ratio)
                        .round()
                        .max(1.0) as i32;
                } else if let Some(spec) = base_spec
                    && spec.ev > 0.0
                {
                    let base_q20 = (spec.ev * 1.20).round() as i32;
                    reduced.evasion = base_q20.min(full_item.evasion).max(1);
                }
            }
            HeaderDefence::Armour if !is_atk_weapon => {
                if with_c > 0 && wo_c > 0 && wo_c < with_c {
                    let ratio = f64::from(wo_c) / f64::from(with_c);
                    reduced.armour = (f64::from(full_item.armour) * ratio)
                        .round()
                        .max(1.0) as i32;
                } else if let Some(spec) = base_spec
                    && spec.ar > 0.0
                {
                    let base_q20 = (spec.ar * 1.20).round() as i32;
                    reduced.armour = base_q20.min(full_item.armour).max(1);
                }
            }
            HeaderDefence::WeaponDps if is_atk_weapon => {
                if with_a > 0 && wo_a > 0 && wo_a < with_a {
                    let ratio = f64::from(wo_a) / f64::from(with_a);
                    reduced.total_dps = (full_item.total_dps * ratio).round().max(1.0);
                } else if let Some(spec) = base_spec {
                    let base_dps = spec.base_phys_dps();
                    if base_dps > 0.0 {
                        reduced.total_dps =
                            (base_dps * 1.20).round().min(full_item.total_dps).max(1.0);
                    }
                }
            }
            _ => {}
        }
    }
}

fn explicit_local_defence_inc_pct(
    st: &poe2_craft_solver::CraftState,
    meta: &poe2_craft_solver::ItemMeta,
) -> (i32, i32, i32) {
    use poe2_craft_solver::state::*;
    let mut inc_es = meta.extra_inc_es;
    let mut inc_ev = meta.extra_inc_ev;
    let mut inc_ar = meta.extra_inc_ar;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if mod_side(m) != 0 {
            continue;
        }
        let v = mod_val(m) as i32;
        match mod_fam(m) {
            FAM_PCT_ES => inc_es += v,
            FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA | FAM_HYB_ES_FLAT => {
                if meta.base_es > 0 || (meta.base_ev == 0 && meta.base_ar == 0) {
                    inc_es += v;
                }
                if meta.base_ev > 0 {
                    inc_ev += v;
                }
                if meta.base_ar > 0 {
                    inc_ar += v;
                }
            }
            FAM_PCT_EV => inc_ev += v,
            FAM_PCT_AR => inc_ar += v,
            FAM_PCT_AR_ES => {
                inc_ar += v;
                inc_es += v;
            }
            FAM_PCT_EV_ES => {
                inc_ev += v;
                inc_es += v;
            }
            FAM_PCT_AR_EV => {
                inc_ar += v;
                inc_ev += v;
            }
            FAM_PCT_AR_EV_ES => {
                inc_ar += v;
                inc_ev += v;
                inc_es += v;
            }
            _ => {}
        }
    }
    (inc_es, inc_ev, inc_ar)
}

fn is_horror_augment_key(mod_key: &str) -> bool {
    let low = mod_key.to_ascii_lowercase();
    low.contains("effect of socketed augment") || low.contains("effect of socketed items")
}

impl MoveContext<'_> {
    /// What the item's mod at `idx` multiplies its value by, and whether that factor is backed by
    /// observed model data (`true`) vs neutral fallback (`false` when completely unseen):
    /// 1. The root item's per-mod price factor (when available),
    /// 2. For a local defence or local weapon DPS mod, what the model says the item's total
    ///    header defence / Weapon DPS is worth,
    /// 3. The learned curve or override for `(slot, mod_key, roll)`,
    /// 4. Neutral `(1.0, false)` when unseen.
    pub(super) fn mod_factor_with_seen(&self, idx: usize) -> (f64, bool) {
        if let Some(Some(cached)) = self.mod_factor_cache.borrow().get(idx) {
            return *cached;
        }
        let text = &self.parsed.mods[idx].text;
        let res = if let Some(f) = lookup_mod_factor(text, self.mod_factors) {
            (f, true)
        } else {
            let mut prod = 1.0_f64;
            let mut hits = 0u32;
            for part in text.split(" + ") {
                let (mk, roll) = normalize_mod_key_and_roll(part);
                if mk.is_empty() {
                    continue;
                }
                let learned = if is_horror_augment_key(&mk) {
                    let def_f = self.local_defence_factor(idx, &mk);
                    let curve_f = self.model.lookup_learned_mod_mult(
                        self.overrides,
                        &self.parsed.slot_key,
                        &mk,
                        roll,
                    );
                    match (def_f, curve_f) {
                        (Some(a), Some(b)) => Some(a * b),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    }
                } else {
                    self.local_defence_factor(idx, &mk).or_else(|| {
                        self.model.lookup_learned_mod_mult(
                            self.overrides,
                            &self.parsed.slot_key,
                            &mk,
                            roll,
                        )
                    })
                };
                if let Some(factor) = learned {
                    prod *= factor;
                    hits += 1;
                }
            }
            if hits > 0 { (prod.clamp(0.5, 25.0), true) } else { (1.0, false) }
        };
        if let Some(slot) = self.mod_factor_cache.borrow_mut().get_mut(idx) {
            *slot = Some(res);
        }
        res
    }

    /// What the item's mod at `idx` multiplies its value by (neutral `1.0` when unseen).
    pub(super) fn mod_factor(&self, idx: usize) -> f64 {
        self.mod_factor_with_seen(idx).0
    }

    /// True when a modifier is weak enough to consider replacing (Forgemark / Bloodvial /
    /// Full-Side Desecrate / Omen of Light).
    ///
    /// Never treats an *unseen* Tier 1 mod (`!seen`, neutral `1.0` by ignorance) as weak —
    /// protecting rare chase T1 mods and local defence/DPS mods on flat header curves. When
    /// learned market data *has* observed a Tier 1 mod (`seen`), it uses the exact same `<= 1.25`
    /// weak-mod ceiling as lower tiers so real observed T1 junk (e.g. `35% reduced Attribute
    /// Requirements` at `1.20x` or `T1 Light Radius` at `1.16x`) is evaluated honestly against
    /// the replacement pool rather than silently skipped.
    pub(super) fn is_weak_mod_factor(tier: u8, factor: f64, seen: bool) -> bool {
        factor <= 1.25 && (tier == 0 || tier >= 2 || seen)
    }

    /// The model prices armour, evasion, energy shield, and attack weapon DPS by the item's total
    /// header stat, so a local defence, `Essence of Horror` augment-effect, or local weapon damage
    /// mod has no curve of its own. Its worth is the price with the full total against the price
    /// without that mod's header contribution.
    fn local_defence_factor(&self, mod_idx: usize, mod_key: &str) -> Option<f64> {
        let is_horror = is_horror_augment_key(mod_key);
        let raised: Vec<HeaderDefence> = if is_horror {
            Vec::new()
        } else {
            let r: Vec<_> = header_defences(mod_key)
                .into_iter()
                .filter(|&d| header_stat_positive(self.parsed, d))
                .collect();
            if r.is_empty() {
                return None;
            }
            r
        };
        let slot_overrides = self.overrides.mod_mult_overrides.get(&self.parsed.slot_key);
        if slot_overrides.is_some_and(|mods| mods.contains_key(mod_key)) {
            return None;
        }

        let is_atk_weapon = poe2_craft_solver::is_attack_weapon_slot(self.meta.slot_id);
        let (proj_a, proj_b, proj_c) = projected_defences(&self.state, &self.meta, false);

        if is_horror {
            if is_atk_weapon {
                return None;
            }
            let (proj_es, proj_ev, proj_ar) = (proj_a, proj_b, proj_c);
            let mut item = self.parsed.clone();
            item.energy_shield = proj_es.max(item.energy_shield);
            item.evasion = proj_ev.max(item.evasion);
            item.armour = proj_ar.max(item.armour);
            if item.energy_shield <= 0 && item.evasion <= 0 && item.armour <= 0 {
                return None;
            }
            let (inc_es_pct, inc_ev_pct, inc_ar_pct) =
                explicit_local_defence_inc_pct(&self.state, &self.meta);
            let sockets = self.parsed.sockets.max(self.meta.sockets).max(2);
            let fallback_horror_rune_pct = (f64::from(sockets) * 18.0 * 1.60).round() as i32;
            let scale_unhorror = |val: i32, inc_pct: i32, actual_rune_pct: i32, projected_higher: bool| -> i32 {
                if val <= 0 {
                    return 0;
                }
                let rune_pct = if actual_rune_pct > 0 && !projected_higher {
                    actual_rune_pct
                } else if actual_rune_pct > 0 {
                    actual_rune_pct.max(fallback_horror_rune_pct)
                } else {
                    fallback_horror_rune_pct
                };
                let inc = f64::from(inc_pct.max(0)) * 0.01;
                let rune = f64::from(rune_pct.max(1)) * 0.01;
                let ratio = ((1.0 + inc + rune / 1.60) / (1.0 + inc + rune)).clamp(0.50, 0.99);
                (f64::from(val) * ratio).round().max(1.0) as i32
            };
            let mut reduced = item.clone();
            reduced.energy_shield = scale_unhorror(
                item.energy_shield,
                inc_es_pct,
                self.parsed.rune_es_inc,
                proj_es > self.parsed.energy_shield,
            );
            reduced.evasion = scale_unhorror(
                item.evasion,
                inc_ev_pct,
                self.parsed.rune_ev_inc,
                proj_ev > self.parsed.evasion,
            );
            reduced.armour = scale_unhorror(
                item.armour,
                inc_ar_pct,
                self.parsed.rune_ar_inc,
                proj_ar > self.parsed.armour,
            );
            let full = *self.full_def_price_ex.get_or_init(|| {
                self.model
                    .predict_item_local_fast(self.overrides, &item.slot_key, &item.base_type, "", &item, 300.0)
                    .price_ex
            });
            let less = self
                .model
                .predict_item_local_fast(
                    self.overrides,
                    &reduced.slot_key,
                    &reduced.base_type,
                    "",
                    &reduced,
                    300.0,
                )
                .price_ex;
            return (full > 0.0 && less > 0.0 && full / less > 1.05)
                .then(|| (full / less).clamp(1.0, 25.0));
        }

        let mut item = self.parsed.clone();
        if is_atk_weapon {
            if proj_a > 0 {
                item.total_dps = f64::from(proj_a).max(item.total_dps);
            }
        } else {
            item.energy_shield = proj_a.max(item.energy_shield);
            item.evasion = proj_b.max(item.evasion);
            item.armour = proj_c.max(item.armour);
        }
        let mut reduced = item.clone();
        apply_counterfactual_local_removal(&item, &mut reduced, &raised, mod_idx, is_atk_weapon);
        let full = *self.full_def_price_ex.get_or_init(|| {
            self.model
                .predict_item_local_fast(self.overrides, &item.slot_key, &item.base_type, "", &item, 300.0)
                .price_ex
        });
        let less = self
            .model
            .predict_item_local_fast(
                self.overrides,
                &reduced.slot_key,
                &reduced.base_type,
                "",
                &reduced,
                300.0,
            )
            .price_ex;
        // If the learned header curve is flat around this item's current unfinished total
        // (`full / less <= 1.05`), return `None` rather than `Some(1.0)` so downstream Forgemark
        // targeting treats the local defence/DPS mod as unseen instead of proven neutral junk.
        (full > 0.0 && less > 0.0 && full / less > 1.05).then(|| (full / less).clamp(1.0, 25.0))
    }
}

#[cfg(test)]
mod tests {
    use super::HeaderDefence::{self, Armour, EnergyShield, Evasion};
    use super::{MoveContext, header_defences};
    use crate::local_model::{LocalFactorModel, ModelOverridesFile, SlotTrainingExample};
    use crate::v3_pricer::V3PriceVerdict;
    use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};

    const GLOVES: &str = "\
Item Class: Gloves
Rarity: Rare
Test Hold
Sirenscale Gloves
--------
Energy Shield: 200 (augmented)
--------
Item Level: 80
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) }
+59(48-60) to maximum Energy Shield
{ Suffix Modifier \"of the Jaguar\" (Tier: 3) }
+29(28-30) to Dexterity
";

    fn listing(feature: &str, roll: f64, price_ex: f64) -> SlotTrainingExample {
        SlotTrainingExample {
            base_type: "Sirenscale Gloves".into(),
            price_ex,
            features: vec![(feature.into(), roll)],
            sample_weight: 1.0,
            timestamp_s: 1_800_000_000,
        }
    }

    /// Rings list flat energy shield as a mod, gloves only as a total. Gloves must not borrow the ring's worth.
    #[test]
    fn a_local_defence_mod_is_worth_what_the_item_total_is_worth() {
        let (pdb, prices, pricing) = (Poe2Db::empty(), SolverPrices::test_fixture(), V3PriceVerdict::default());
        let parsed = parse_poe2_item(GLOVES, &pdb).expect("gloves parse");
        let none = ModelOverridesFile::default();
        let mut model = LocalFactorModel::new("Test");
        let by_total: Vec<_> = (0..24)
            .map(|i| f64::from(i) * 15.0 + 90.0)
            .map(|es| listing("Energy Shield: #", es, 300.0 * (es / 90.0).powi(3)))
            .collect();
        assert!(model.fit_slot_from_examples(&none, &parsed.slot_key, &by_total, 1_800_000_000) > 0);
        let factor = |overrides: &ModelOverridesFile, idx| {
            MoveContext::new(&parsed, GLOVES, &pdb, &prices, &pricing, &model, overrides).mod_factor(idx)
        };
        assert!(factor(&none, 0) > 1.2, "energy shield sells these gloves: {}", factor(&none, 0));
        assert_eq!(factor(&none, 1), 1.0, "Dexterity was never seen");

        // A price the user set for the mod wins.
        let mut mine = ModelOverridesFile::default();
        let mods = mine.mod_mult_overrides.entry(parsed.slot_key.clone()).or_default();
        mods.insert("+# to maximum Energy Shield".into(), 1.1);
        assert!((factor(&mine, 0) - 1.1).abs() < 1e-9, "{}", factor(&mine, 0));
    }

    #[test]
    fn horror_augment_mod_reflects_armour_header_es_lift_without_stage_a_factors() {
        let horror_gloves = "\
Item Class: Gloves
Rarity: Rare
Behemoth Grasp
Vaal Gloves
--------
Quality: +21% (augmented)
Energy Shield: 304 (augmented)
--------
Sockets: S S
--------
Item Level: 81
--------
64% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
98(92-100)% increased Energy Shield
{ Prefix Modifier \"Pulsing\" (Tier: 2) }
+45(42-47) to maximum Energy Shield
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items
";
        let (pdb, prices, pricing) =
            (Poe2Db::empty(), SolverPrices::test_fixture(), V3PriceVerdict::default());
        let parsed = parse_poe2_item(horror_gloves, &pdb).expect("horror gloves parse");
        let none = ModelOverridesFile::default();
        let mut model = LocalFactorModel::new("Test");
        let by_total: Vec<_> = (0..24)
            .map(|i| f64::from(i) * 10.0 + 180.0)
            .map(|es| listing("Energy Shield: #", es, 300.0 * (es / 180.0).powi(4)))
            .collect();
        assert!(model.fit_slot_from_examples(&none, &parsed.slot_key, &by_total, 1_800_000_000) > 0);
        let ctx = MoveContext::new(&parsed, horror_gloves, &pdb, &prices, &pricing, &model, &none);
        let horror_idx = parsed
            .mods
            .iter()
            .position(|m| m.text.to_ascii_lowercase().contains("effect of socketed augment"))
            .expect("horror mod");
        let (f, seen) = ctx.mod_factor_with_seen(horror_idx);
        assert!(seen, "horror augment mod must be backed by header ES lift");
        assert!(
            f > 1.15,
            "horror ES lift (304 vs ~276 ES on steep ES curve) must produce factor > 1.15, got {f}"
        );

        // Regression: Ctrl+Alt+C `— Unscalable Value` suffix must still match Stage A mod_factors!
        let stage_a_factors = [crate::poe2price::Poe2PriceModFactor {
            factor: 4.19,
            text: "60% increased effect of Socketed Augment Items".into(),
        }];
        let matched = super::lookup_mod_factor(
            "60% increased effect of Socketed Augment Items — Unscalable Value",
            &stage_a_factors,
        );
        assert!(
            matched.is_some_and(|v| (v - 4.19).abs() < 1e-6),
            "lookup_mod_factor must strip '— Unscalable Value' to match Stage A Horror factor, got {matched:?}"
        );
    }

    #[test]
    fn local_defence_mods_name_the_header_total_they_raise() {
        assert_eq!(header_defences("+# to maximum Energy Shield"), [EnergyShield]);
        assert_eq!(header_defences("#% increased Armour and Energy Shield"), [EnergyShield]);
        assert_eq!(header_defences("#% increased Armour"), [Armour]);
        assert_eq!(header_defences("+# to Evasion Rating"), [Evasion]);
        assert_eq!(header_defences("#% increased Physical Damage"), [HeaderDefence::WeaponDps]);
        assert_eq!(header_defences("Adds # to # Physical Damage"), [HeaderDefence::WeaponDps]);
        assert_eq!(header_defences("Adds # to # Lightning Damage"), [HeaderDefence::WeaponDps]);
        assert_eq!(header_defences("Adds # to # Fire Damage to Attacks"), []);
        assert_eq!(header_defences("#% faster start of Energy Shield Recharge"), []);
        assert_eq!(header_defences("Minions have #% increased Armour"), []);
        assert_eq!(header_defences("+# to maximum Life"), []);
    }

    #[test]
    fn counterfactual_local_defence_removal_scales_with_actual_mod_magnitude_not_flat_half() {
        // Removing a huge T1 +70 flat ES mod on Sirenscale Gloves must drop ES strictly further
        // (and yield a strictly higher factor) than removing a weak +12 flat ES mod, proving we
        // use exact `projected_defences` + `base_items_1_0.json` math rather than a flat `* 0.50`.
        let small_es_gloves = "\
Item Class: Gloves
Rarity: Rare
Small Hold
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 190 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Glimmering\" (Tier: 7) }
+12(10-14) to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
95(92-100)% increased Energy Shield
";
        let big_es_gloves = "\
Item Class: Gloves
Rarity: Rare
Big Hold
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 280 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+70(61-75) to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
95(92-100)% increased Energy Shield
";
        let (pdb, prices, pricing) =
            (Poe2Db::empty(), SolverPrices::test_fixture(), V3PriceVerdict::default());
        let p_small = parse_poe2_item(small_es_gloves, &pdb).expect("parse small");
        let p_big = parse_poe2_item(big_es_gloves, &pdb).expect("parse big");
        let none = ModelOverridesFile::default();
        let mut model = LocalFactorModel::new("Test");
        let by_total: Vec<_> = (0..28)
            .map(|i| f64::from(i) * 12.0 + 100.0)
            .map(|es| listing("Energy Shield: #", es, 300.0 * (es / 100.0).powi(3)))
            .collect();
        assert!(model.fit_slot_from_examples(&none, &p_small.slot_key, &by_total, 1_800_000_000) > 0);

        let f_small =
            MoveContext::new(&p_small, small_es_gloves, &pdb, &prices, &pricing, &model, &none)
                .mod_factor(0);
        let f_big =
            MoveContext::new(&p_big, big_es_gloves, &pdb, &prices, &pricing, &model, &none)
                .mod_factor(0);
        assert!(
            f_big > f_small * 1.4,
            "T1 +70 flat ES factor ({f_big:.2}x) must strictly exceed weak +12 flat ES ({f_small:.2}x)"
        );
    }
}
