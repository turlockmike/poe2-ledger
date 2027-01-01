//! Feature extraction for `live_surface_*.json` market snapshot rows.
//!
//! Converts structured numeric/flag fields and either the six verbatim Trade2 raw mod arrays
//! (`fractured_mods`, `explicit_mods`, `crafted_mods`, `desecrated_mods`, `implicit_mods`,
//! `enchant_mods` — preserving dead mods with zero truncation) or legacy `key_stats` summaries
//! into normalized `(mod_key, roll)` features aligned with [`super::extract_model_features`].

#![forbid(unsafe_code)]

use super::{
    is_attack_weapon_slot, is_defence_header_slot, is_es_defence_slot,
    is_unrevealed_placeholder_mod, normal_max_sockets, normalize_mod_key_and_roll,
};
use crate::gbdt::{GBDT_AFFIX_COUNT_FEAT, GBDT_BASE_TIER_FEAT, GBDT_ILVL_FEAT};
use poe2_craft_solver::base_items_db;
use std::collections::HashSet;

/// The six verbatim Trade2 mod array fields emitted on enriched `live_surface_*.json` rows.
pub const RAW_MOD_ARRAY_KEYS: [&str; 6] = [
    "fractured_mods",
    "explicit_mods",
    "crafted_mods",
    "desecrated_mods",
    "implicit_mods",
    "enchant_mods",
];

/// Returns `true` when `row` carries at least one non-empty verbatim raw mod array.
pub fn row_has_raw_mod_arrays(row: &serde_json::Value) -> bool {
    RAW_MOD_ARRAY_KEYS.iter().any(|k| {
        row.get(*k)
            .and_then(serde_json::Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            })
    })
}

/// True when `mod_key` is a specific element/physical/chaos `+Level of all <X> Spell Skills`
/// modifier that also maps onto the shared `+# to Level of all Spell Skills` curve.
pub fn is_specific_spell_skill_level_key(mod_key: &str) -> bool {
    let low = mod_key.to_ascii_lowercase();
    low.starts_with("+# to level of all ")
        && low.ends_with(" spell skills")
        && low != "+# to level of all spell skills"
}

/// Parse a `live_surface` header DPS token such as `"454 DPS (326 pDPS)"` or `"610 DPS"`.
pub fn parse_live_surface_dps_token(token: &str) -> Option<f64> {
    let t = token.trim();
    let bytes = t.as_bytes();
    let mut i = 0usize;
    let mut has_dot = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            i += 1;
        } else if bytes[i] == b'.' && !has_dot && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()
        {
            has_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if i == 0 {
        return None;
    }
    let rest = t[i..].trim_start();
    if rest.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("dps")) {
        let after = rest.as_bytes().get(3).copied();
        if after.is_none() || after == Some(b' ') || after == Some(b'(') {
            return t[..i].parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
        }
    }
    None
}

/// Parse a `live_surface` defence header token such as `"306 AR"`, `"220 EV"`, or `"343 ES"`.
pub fn parse_live_surface_def_token(token: &str) -> Option<(&'static str, f64)> {
    let t = token.trim();
    let (num_str, tag) = t.split_once(' ')?;
    let val = num_str.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)?;
    match tag.trim() {
        "AR" => Some(("Armour: #", val)),
        "EV" => Some(("Evasion Rating: #", val)),
        "ES" => Some(("Energy Shield: #", val)),
        _ => None,
    }
}

fn is_legacy_key_stat_skip_token(t: &str) -> bool {
    (t.starts_with('i') && t[1..].chars().all(|c| c.is_ascii_digit()))
        || (t.ends_with('S') && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit()))
        || t.starts_with("Q+")
        || t.starts_with("ES ")
        || t.starts_with("AR ")
        || t.starts_with("EV ")
        || t.len() < 8
}

fn for_each_key_stat_token(row: &serde_json::Value, mut f: impl FnMut(&str)) {
    if let Some(ks_arr) = row.get("key_stats").and_then(serde_json::Value::as_array) {
        for item in ks_arr {
            if let Some(s) = item.as_str() {
                f(s);
            }
        }
    } else if let Some(ks_str) = row.get("key_stats").and_then(serde_json::Value::as_str) {
        for part in ks_str.split('·') {
            f(part);
        }
    }
}

struct SurfaceFeatureBuilder<'a> {
    slot_key: &'a str,
    base_type: &'a str,
    is_def_slot: bool,
    is_es_slot: bool,
    is_atk_weapon: bool,
    feats: Vec<(String, f64)>,
    seen: HashSet<String>,
}

impl<'a> SurfaceFeatureBuilder<'a> {
    fn new(row: &'a serde_json::Value, slot_key: &'a str) -> Self {
        let base_type = row
            .get("base_type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        Self {
            slot_key,
            base_type,
            is_def_slot: is_defence_header_slot(slot_key),
            is_es_slot: is_es_defence_slot(slot_key),
            is_atk_weapon: is_attack_weapon_slot(slot_key),
            feats: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn push_unique(&mut self, key: &str, val: f64) {
        if !key.is_empty() && val.is_finite() && val > 0.0 && self.seen.insert(key.to_string()) {
            self.feats.push((key.to_string(), val));
        }
    }

    fn push_header_and_flag_features(&mut self, row: &serde_json::Value) {
        let proj_es = row.get("proj_es").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
        let listed_es = row.get("listed_es").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
        if self.is_es_slot {
            self.push_unique("Energy Shield: #", if proj_es > 0.0 { proj_es } else { listed_es });
        }
        if self.is_def_slot {
            let mut ar = row.get("listed_ar").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
            let mut ev = row.get("listed_ev").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
            if !self.is_es_slot && ar <= 0.0 && ev <= 0.0 {
                let primary = if proj_es > 0.0 { proj_es } else { listed_es };
                if primary > 0.0 {
                    if (self.slot_key.contains("DEX") && !self.slot_key.contains("STR"))
                        || self.slot_key == "Buckler"
                    {
                        ev = primary;
                    } else if self.slot_key.contains("STR") || self.slot_key == "Tower Shield" {
                        ar = primary;
                    }
                }
            }
            self.push_unique("Armour: #", ar);
            self.push_unique("Evasion Rating: #", ev);
        }
        if self.is_atk_weapon {
            let listed_dps = row.get("listed_dps").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
            let dps = if listed_dps > 0.0 {
                listed_dps
            } else if listed_es > 0.0 {
                listed_es
            } else {
                proj_es
            };
            if dps > 0.0 {
                self.push_unique("Weapon DPS: #", dps.round());
            }
        }

        let sockets = row.get("sockets").and_then(serde_json::Value::as_u64).unwrap_or(0);
        if sockets > u64::from(normal_max_sockets(self.slot_key)) {
            self.push_unique("Rune Sockets: #", sockets as f64);
        }
        if let Some(rarity) = row
            .get("item_rarity")
            .and_then(serde_json::Value::as_str)
            .or_else(|| row.get("rarity").and_then(serde_json::Value::as_str))
        {
            if rarity.eq_ignore_ascii_case("normal") {
                self.push_unique("Item Rarity: Normal", 1.0);
            } else if rarity.eq_ignore_ascii_case("magic") {
                self.push_unique("Item Rarity: Magic", 1.0);
            }
        }
        if row
            .get("ilvl")
            .and_then(serde_json::Value::as_f64)
            .is_some_and(|v| v.is_finite() && v >= 82.0)
        {
            self.push_unique("Item Level >= 82", 1.0);
        }
        let q = row.get("quality").and_then(serde_json::Value::as_u64).unwrap_or(0);
        if q > 0 && ((!self.is_def_slot && !self.is_atk_weapon) || q > 20) {
            self.push_unique("Quality: +#%", q as f64);
        }

        let has_mq20 = row
            .get("has_max_quality_20")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let is_breach_ring = self.base_type.eq_ignore_ascii_case("Breach Ring");
        if has_mq20 && is_breach_ring {
            self.push_unique("+#% to Maximum Quality", 40.0);
        } else if has_mq20 || is_breach_ring {
            self.push_unique("+#% to Maximum Quality", 20.0);
        }
        for (field, mk, val) in [
            ("has_horror", "#% increased effect of Socketed Augment Items", 60.0),
            ("has_cb_imm", "Corrupted Blood cannot be inflicted on you", 1.0),
            ("has_life_as_es", "Gain #% of maximum Life as Extra maximum Energy Shield", 7.0),
            ("has_cbf", "Cannot be Frozen", 1.0),
            ("has_chill_imm", "Cannot be Chilled", 1.0),
            ("has_grenade", "Grenade Skills have +# Cooldown Use", 1.0),
            ("has_melee_splash", "Minions' Strikes have Melee Splash", 1.0),
            ("has_eldra_totem", "+# to maximum number of Summoned Totems which cast Spells", 1.0),
        ] {
            if row.get(field).and_then(serde_json::Value::as_bool).unwrap_or(false) {
                self.push_unique(mk, val);
            }
        }
    }

    fn push_structured_numeric_features(&mut self, row: &serde_json::Value) {
        // `int_attr` in `live_surface_*.json` stores max(INT, STR, DEX) rather than INT alone;
        // leave INT to verbatim raw mod arrays / `key_stats` so Dex/Str never pollute INT.
        for (field, mk) in [
            ("spirit", "+# to Spirit"),
            ("chaos_res", "+#% to Chaos Resistance"),
            ("str_attr", "+# to Strength"),
            ("dex_attr", "+# to Dexterity"),
            ("max_life", "+# to maximum Life"),
            ("max_mana", "+# to maximum Mana"),
            ("ms", "#% increased Movement Speed"),
            ("es_recharge", "#% increased Energy Shield Recharge Rate"),
            ("rarity", "#% increased Rarity of Items found"),
            ("minion_skills", "+# to Level of all Minion Skills"),
            ("melee_skills", "+# to Level of all Melee Skills"),
            ("spell_skills", "+# to Level of all Spell Skills"),
            ("proj_skills", "+# to Level of all Projectile Skills"),
            ("atk_speed", "#% increased Attack Speed"),
            ("cast_speed", "#% increased Cast Speed"),
            ("minion_crit_chance", "Minions have #% increased Critical Hit Chance"),
            ("minion_crit_damage", "Minions have #% increased Critical Damage Bonus"),
            ("minion_dmg", "Minions deal #% increased Damage"),
            ("minion_speed", "Minions have #% increased Attack and Cast Speed"),
            ("minion_life", "Minions have #% increased maximum Life"),
            ("pct_max_es", "#% increased maximum Energy Shield"),
            ("spell_dmg_inc", "#% increased Spell Damage"),
            ("spell_crit_chance", "#% increased Critical Hit Chance for Spells"),
            ("spell_crit_damage", "#% increased Critical Spell Damage Bonus"),
            ("ally_dmg", "Allies in your Presence deal #% increased Damage"),
            ("ally_speed", "Allies in your Presence have #% increased Attack and Cast Speed"),
            ("ally_crit", "Allies in your Presence have #% increased Critical Hit Chance"),
            ("armour_to_ele", "+#% of Armour also applies to Elemental Damage"),
            ("shield_pdr", "#% additional Physical Damage Reduction"),
            ("shield_block", "#% increased Block chance"),
            ("proj_speed", "#% increased Projectile Speed"),
            ("bow_dmg", "#% increased Damage with Bow Skills"),
            ("rithva_reseff", "#% increased Reservation Efficiency of Skills"),
            ("charm_slots", "Has # Charm Slots"),
            ("cooldown_recovery", "#% increased Cooldown Recovery Rate"),
            ("global_def", "#% increased Global Defences"),
            ("all_skills", "+# to Level of all Skills"),
        ] {
            if (self.slot_key == "Sceptre" && field == "atk_speed")
                || (self.slot_key == "Ring" && field == "minion_skills")
            {
                continue;
            }
            let v = row.get(field).and_then(serde_json::Value::as_f64).unwrap_or(0.0);
            self.push_unique(mk, v);
        }
        if self.slot_key == "Focus" || self.slot_key == "Wand" {
            let v = row
                .get("more_spell_dmg")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            self.push_unique("#% more Spell Damage", v);
        }
    }

    fn try_push_header_token(&mut self, token: &str) -> bool {
        if let Some(dps) = parse_live_surface_dps_token(token) {
            self.push_unique("Weapon DPS: #", dps.round());
            return true;
        }
        if let Some((def_k, def_v)) = parse_live_surface_def_token(token)
            && self.is_def_slot
            && (def_k != "Energy Shield: #" || self.is_es_slot)
        {
            self.push_unique(def_k, def_v);
            return true;
        }
        false
    }

    fn push_normalized_mod_line(
        &mut self,
        raw: &str,
        structured_seen: &HashSet<String>,
        skipped_placeholders: &mut usize,
        parsed_verbatim_ele_res: &mut bool,
    ) {
        let t = raw.trim();
        if t.is_empty() || t.contains("...") || t.contains('…') {
            return;
        }
        if is_unrevealed_placeholder_mod(t) {
            *skipped_placeholders += 1;
            return;
        }
        let (mk, roll) = normalize_mod_key_and_roll(t);
        if self.slot_key == "Sceptre"
            && self.seen.contains("+# to Spirit")
            && mk == "#% increased Spirit"
        {
            return;
        }
        if mk.is_empty() || !roll.is_finite() || roll <= 0.0 {
            return;
        }
        let mk_low = mk.to_ascii_lowercase();
        if structured_seen.contains(&mk_low) {
            return;
        }
        if mk_low.starts_with("+#% to ")
            && (mk_low.ends_with(" resistance") || mk_low.ends_with(" resistances"))
            && mk_low != "+#% to chaos resistance"
        {
            *parsed_verbatim_ele_res = true;
        }
        if is_specific_spell_skill_level_key(&mk)
            && self.seen.insert("+# to Level of all Spell Skills".to_string())
        {
            self.feats
                .push(("+# to Level of all Spell Skills".to_string(), roll));
        }
        if let Some(existing) = self
            .feats
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&mk))
        {
            existing.1 += roll;
        } else {
            self.seen.insert(mk.clone());
            self.feats.push((mk, roll));
        }
    }

    fn parse_raw_mod_arrays_and_key_stats(&mut self, row: &serde_json::Value) -> (usize, bool) {
        // Snapshot keys already populated from pre-summed structured numeric/flag fields so raw
        // mod arrays and `key_stats` never double-count them, while repeated verbatim mods NOT in
        // structured fields (e.g. Iron Ring implicit + explicit Phys to Attacks) accumulate cleanly.
        let structured_seen: HashSet<String> =
            self.seen.iter().map(|k| k.to_ascii_lowercase()).collect();
        let mut skipped_placeholders = 0usize;
        let mut parsed_verbatim_ele_res = false;

        if row_has_raw_mod_arrays(row) {
            // Pull only missing non-mod header tokens (`DPS`/`ES`/`AR`/`EV`) from `key_stats`;
            // never re-parse `key_stats` mod lines when full raw mod arrays are present.
            for_each_key_stat_token(row, |s| {
                let t = s.trim();
                if !t.is_empty() && !t.contains("...") && !t.contains('…') {
                    let _ = self.try_push_header_token(t);
                }
            });
            for key in RAW_MOD_ARRAY_KEYS {
                if let Some(arr) = row.get(key).and_then(serde_json::Value::as_array) {
                    for item in arr {
                        if let Some(raw) = item.as_str() {
                            for line in raw.lines() {
                                self.push_normalized_mod_line(
                                    line,
                                    &structured_seen,
                                    &mut skipped_placeholders,
                                    &mut parsed_verbatim_ele_res,
                                );
                            }
                        }
                    }
                }
            }
        } else {
            for_each_key_stat_token(row, |s| {
                let t = s.trim();
                if t.is_empty() || t.contains("...") || t.contains('…') {
                    return;
                }
                if is_unrevealed_placeholder_mod(t) {
                    skipped_placeholders += 1;
                    return;
                }
                if self.try_push_header_token(t) || is_legacy_key_stat_skip_token(t) {
                    return;
                }
                self.push_normalized_mod_line(
                    t,
                    &structured_seen,
                    &mut skipped_placeholders,
                    &mut parsed_verbatim_ele_res,
                );
            });
        }
        (skipped_placeholders, parsed_verbatim_ele_res)
    }

    fn push_structural_tail_features(
        &mut self,
        row: &serde_json::Value,
        skipped_placeholders: usize,
        parsed_verbatim_ele_res: bool,
    ) {
        if !parsed_verbatim_ele_res {
            let ele_res = row.get("ele_res").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
            if ele_res >= 15.0 {
                let single_res = if ele_res > 45.0 {
                    (ele_res * 0.5).min(45.0)
                } else {
                    ele_res
                };
                self.push_unique("+#% to Fire Resistance", single_res);
                if ele_res >= 55.0 {
                    self.push_unique("+#% to Cold Resistance", (ele_res - single_res).min(45.0));
                }
            }
        }

        if !self.feats.is_empty()
            && let Some(ac) = row.get("affix_count").and_then(serde_json::Value::as_f64)
            && ac.is_finite()
            && ac >= 0.0
            && self.seen.insert(GBDT_AFFIX_COUNT_FEAT.to_string())
        {
            let eff_ac = (ac - skipped_placeholders as f64).clamp(0.0, 12.0);
            self.feats.push((GBDT_AFFIX_COUNT_FEAT.to_string(), eff_ac));
        }
        if !self.feats.is_empty()
            && let Some(ratio) = base_items_db().base_tier_ratio_by_name(self.base_type)
            && self.seen.insert(GBDT_BASE_TIER_FEAT.to_string())
        {
            self.feats.push((GBDT_BASE_TIER_FEAT.to_string(), ratio));
        }
        if !self.feats.is_empty()
            && let Some(ilvl) = row.get("ilvl").and_then(serde_json::Value::as_f64)
            && ilvl.is_finite()
            && ilvl > 0.0
            && self.seen.insert(GBDT_ILVL_FEAT.to_string())
        {
            self.feats
                .push((GBDT_ILVL_FEAT.to_string(), ilvl.clamp(1.0, 100.0)));
        }
    }
}

/// Extract normalized `(mod_key, roll)` features from one `live_surface_*.json` listing row.
pub fn extract_features_from_live_surface_row(
    row: &serde_json::Value,
    slot_key: &str,
) -> Vec<(String, f64)> {
    let mut builder = SurfaceFeatureBuilder::new(row, slot_key);
    builder.push_header_and_flag_features(row);
    builder.push_structured_numeric_features(row);
    let (skipped_placeholders, parsed_verbatim_ele_res) =
        builder.parse_raw_mod_arrays_and_key_stats(row);
    builder.push_structural_tail_features(row, skipped_placeholders, parsed_verbatim_ele_res);
    builder.feats
}
