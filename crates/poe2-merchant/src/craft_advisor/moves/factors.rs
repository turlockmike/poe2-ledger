//! What a mod multiplies an item's price by: `poe2price -m` factors first, learned curves second.

use super::MoveContext;
use crate::local_model::normalize_mod_key_and_roll;
use crate::poe2price::Poe2PriceModFactor;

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

impl MoveContext<'_> {
    /// What the item's mod at `idx` multiplies its value by:
    /// 1. Stage A `poe2price -m` per-mod factor (when available),
    /// 2. Learned `LocalFactorModel` / `model_overrides.json` curve multiplier for `(slot, mod_key, roll)`,
    /// 3. Neutral `1.0` when unseen.
    pub(super) fn mod_factor(&self, idx: usize) -> f64 {
        let text = &self.parsed.mods[idx].text;
        if let Some(f) = lookup_mod_factor(text, self.mod_factors) {
            return f;
        }
        let mut prod = 1.0_f64;
        let mut hits = 0u32;
        for part in text.split(" + ") {
            let (mk, roll) = normalize_mod_key_and_roll(part);
            if !mk.is_empty()
                && let Some(lm) =
                    self.model.lookup_learned_mod_mult(self.overrides, &self.parsed.slot_key, &mk, roll)
            {
                prod *= lm;
                hits += 1;
            }
        }
        if hits > 0 { prod.clamp(0.5, 25.0) } else { 1.0 }
    }
}
