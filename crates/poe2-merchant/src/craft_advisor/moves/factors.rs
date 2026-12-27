//! What a mod multiplies an item's price by: the root item's price factors first, learned curves second.

use super::MoveContext;
use crate::local_model::normalize_mod_key_and_roll;
use crate::poe2price::Poe2PriceModFactor;
use poe2_craft_solver::{ParsedItem, projected_defences, state_from_parsed};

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

/// A defence that the price model reads from the item's header rather than from its mods.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HeaderDefence {
    EnergyShield,
    Armour,
    Evasion,
}

/// The header defences a local mod raises. Empty for mods such as recharge rate or minion defences.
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
    raised
}

fn defence_mut(item: &mut ParsedItem, defence: HeaderDefence) -> &mut i32 {
    match defence {
        HeaderDefence::EnergyShield => &mut item.energy_shield,
        HeaderDefence::Armour => &mut item.armour,
        HeaderDefence::Evasion => &mut item.evasion,
    }
}

impl MoveContext<'_> {
    /// What the item's mod at `idx` multiplies its value by:
    /// 1. The root item's per-mod price factor (when available),
    /// 2. For a local defence mod, what the model says the item's total defence is worth,
    /// 3. The learned curve or override for `(slot, mod_key, roll)`,
    /// 4. Neutral `1.0` when unseen.
    pub(super) fn mod_factor(&self, idx: usize) -> f64 {
        let text = &self.parsed.mods[idx].text;
        if let Some(f) = lookup_mod_factor(text, self.mod_factors) {
            return f;
        }
        let mut prod = 1.0_f64;
        let mut hits = 0u32;
        for part in text.split(" + ") {
            let (mk, roll) = normalize_mod_key_and_roll(part);
            if mk.is_empty() {
                continue;
            }
            let learned = self.local_defence_factor(&mk).or_else(|| {
                self.model.lookup_learned_mod_mult(self.overrides, &self.parsed.slot_key, &mk, roll)
            });
            if let Some(factor) = learned {
                prod *= factor;
                hits += 1;
            }
        }
        if hits > 0 { prod.clamp(0.5, 25.0) } else { 1.0 }
    }

    /// The model prices armour, evasion and energy shield by the item's total, so a local defence mod has no
    /// curve of its own on armour pieces. Its worth is the price with the full total against the price with
    /// 35% less. Without this, the lookup would fall back to curves learned on rings and amulets.
    fn local_defence_factor(&self, mod_key: &str) -> Option<f64> {
        let mut item = self.parsed.clone();
        let raised: Vec<_> =
            header_defences(mod_key).into_iter().filter(|&d| *defence_mut(&mut item, d) > 0).collect();
        let slot_overrides = self.overrides.mod_mult_overrides.get(&self.parsed.slot_key);
        if raised.is_empty() || slot_overrides.is_some_and(|mods| mods.contains_key(mod_key)) {
            return None;
        }
        let (state, meta) = state_from_parsed(self.parsed);
        let (es, evasion, armour) = projected_defences(&state, &meta, false);
        item.energy_shield = es.max(item.energy_shield);
        item.evasion = evasion.max(item.evasion);
        item.armour = armour.max(item.armour);
        let mut reduced = item.clone();
        for defence in raised {
            let total = defence_mut(&mut reduced, defence);
            *total = (f64::from(*total) * 0.65).round() as i32;
        }
        let price = |p: &ParsedItem| {
            self.model.predict_item_local(self.overrides, &p.slot_key, &p.base_type, "", p, 300.0).price_ex
        };
        let (full, less) = (price(&item), price(&reduced));
        (full > 0.0 && less > 0.0).then(|| (full / less).clamp(1.0, 25.0))
    }
}

#[cfg(test)]
mod tests {
    use super::HeaderDefence::{Armour, EnergyShield, Evasion};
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
    fn local_defence_mods_name_the_header_total_they_raise() {
        assert_eq!(header_defences("+# to maximum Energy Shield"), [EnergyShield]);
        assert_eq!(header_defences("#% increased Armour and Energy Shield"), [EnergyShield]);
        assert_eq!(header_defences("#% increased Armour"), [Armour]);
        assert_eq!(header_defences("+# to Evasion Rating"), [Evasion]);
        assert_eq!(header_defences("#% faster start of Energy Shield Recharge"), []);
        assert_eq!(header_defences("Minions have #% increased Armour"), []);
        assert_eq!(header_defences("+# to maximum Life"), []);
    }
}
