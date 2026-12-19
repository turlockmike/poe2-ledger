//! Pure-Rust `poe2db_1_0.json` loader, modifier metadata lookup, and exact PoE2 1.0 weighted pool builder.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parser::{classify_universal_mod, extract_midpoint_int};
use crate::solver::{
    CAT_TAG_ATTACK, CAT_TAG_ATTR, CAT_TAG_CASTER, CAT_TAG_CHAOS, CAT_TAG_COLD, CAT_TAG_DEFENCES,
    CAT_TAG_FIRE, CAT_TAG_LIFE, CAT_TAG_LIGHTNING, CAT_TAG_MANA, CAT_TAG_PHYS, CAT_TAG_SPEED,
    EssenceEntry, ModPools, PoolEntry, SlotCapabilities,
};
use crate::state::*;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModTier {
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default = "default_true")]
    pub weight_known: bool,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModFamily {
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tiers: Vec<ModTier>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DesecratedMod {
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub weight_known: bool,
    #[serde(default)]
    pub lord: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(default)]
    pub family: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BloodmarkMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub weight_known: bool,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EssenceMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub is_alloy: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BreachMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub pool: String,
    #[serde(default)]
    pub family: String,
    #[serde(rename = "str", default)]
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SlotModDb {
    #[serde(default)]
    pub prefix: Vec<ModFamily>,
    #[serde(default)]
    pub suffix: Vec<ModFamily>,
    #[serde(default)]
    pub desecrated_prefix: Vec<DesecratedMod>,
    #[serde(default)]
    pub desecrated_suffix: Vec<DesecratedMod>,
    #[serde(default)]
    pub bloodmark: Vec<BloodmarkMod>,
    #[serde(default)]
    pub essence: Vec<EssenceMod>,
    #[serde(default)]
    pub perfect_essence: Vec<EssenceMod>,
    #[serde(default)]
    pub breach: Vec<BreachMod>,
}

/// Deterministic per-canonical-slot dynamic feature schema derived from `poe2db_1_0.json`.
///
/// Indices `0..N_BASE_FEATURES` are the canonical universal stats; indices
/// `N_BASE_FEATURES..feature_names.len()` are every legal mod family / template for this slot
/// across `prefix`, `suffix`, `desecrated_prefix`, `desecrated_suffix`, `bloodmark`,
/// `perfect_essence`, and `breach`.
#[derive(Clone, Debug, Default)]
pub struct SlotFeatureSchema {
    pub slot_id: u8,
    pub feature_names: Vec<String>,
    pub template_to_feat: HashMap<String, u16>,
    pub family_to_feat: HashMap<String, u16>,
}

/// Strip trailing PoE2 modifier tags (`(implicit)`, `(crafted)`, `(fractured)`, `(desecrated)`,
/// `(rune)`, `(enchant)`, `(augmented)`) from a modifier line.
pub fn strip_mod_tags(text: &str) -> &str {
    let mut s = text.trim();
    loop {
        let mut stripped = false;
        for tag in [
            "(implicit)",
            "(crafted)",
            "(fractured)",
            "(desecrated)",
            "(rune)",
            "(enchant)",
            "(augmented)",
        ] {
            let start = s.len().saturating_sub(tag.len());
            if s.len() >= tag.len()
                && s.is_char_boundary(start)
                && s[start..].eq_ignore_ascii_case(tag)
            {
                s = s[..start].trim_end();
                stripped = true;
            }
        }
        if !stripped {
            break;
        }
    }
    s
}

/// Normalize any PoE2 modifier text or `poe2db` range template into a canonical lookup key:
/// - strips trailing `(implicit)`/`(crafted)`/`(desecrated)`/`(fractured)`/`(rune)` tags,
/// - replaces numeric ranges `(a—b)` / `(a-b)` / `(a–b)` and numbers (`+29`, `1.5`, `-10`) with `#`,
/// - collapses whitespace and lowercases.
pub fn normalize_mod_template(text: &str) -> String {
    let cleaned = strip_mod_tags(text);
    // Strip `Ctrl+Alt+C` inline tier range annotations like `29(27-30)` -> `29` before normalizing.
    let chars: Vec<char> = cleaned.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        let c = chars[i];
        // Parenthesized numeric range `(a—b)` / `(a–b)` / `(a-b)` -> `#`
        if c == '(' {
            let mut j = i + 1;
            let mut saw_digit = false;
            let mut valid = true;
            while j < n && chars[j] != ')' {
                let ch = chars[j];
                if ch.is_ascii_digit() {
                    saw_digit = true;
                } else if !matches!(ch, '.' | '-' | '+' | '—' | '–' | ' ') {
                    valid = false;
                    break;
                }
                j += 1;
            }
            if valid && saw_digit && j < n && chars[j] == ')' {
                if !out.ends_with('#') {
                    out.push('#');
                }
                i = j + 1;
                continue;
            }
        }
        // Standalone number `[+-]?digits(.digits)?` -> `#`
        let is_signed_num = (c == '+' || c == '-')
            && i + 1 < n
            && chars[i + 1].is_ascii_digit()
            && (i == 0 || !chars[i - 1].is_ascii_alphanumeric());
        if c.is_ascii_digit() || is_signed_num {
            if c == '+' {
                out.push('+');
                i += 1;
            } else if c == '-' {
                i += 1;
            }
            while i < n && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if !out.ends_with('#') {
                out.push('#');
            }
            continue;
        }
        if c.is_whitespace() {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        }
        i += 1;
    }
    out.trim().to_string()
}

/// Extract the rolled numeric value from a PoE2 modifier line (`f64`).
/// - Handles `Ctrl+Alt+C` inline ranges like `29(27-30)%` (uses rolled `29.0`, skips `(27-30)`).
/// - Handles `Adds X to Y ... Damage` (returns `(X + Y) * 0.5`).
/// - Handles `poe2db` range templates `(27—30)%` (returns midpoint `28.5`).
/// - Returns `1.0` for boolean modifiers with no numbers (e.g. `Cannot be Frozen`).
pub fn extract_mod_rolled_value(text: &str) -> f64 {
    let cleaned = strip_mod_tags(text);
    let bytes = cleaned.as_bytes();
    let n = bytes.len();
    let mut nums: Vec<f64> = Vec::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'(' {
            // Check if this parenthesized range follows a number (Ctrl+Alt+C `29(27-30)` -> skip)
            // vs standalone template `(27—30)` (take midpoint).
            let had_prev_num = !nums.is_empty()
                && i > 0
                && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'%');
            if let Some(rel_end) = cleaned[i + 1..].find(')') {
                let inner = &cleaned[i + 1..i + 1 + rel_end];
                if !had_prev_num {
                    // Try parsing `a—b` / `a–b` / `a-b` midpoint
                    let mut parts: Vec<f64> = Vec::new();
                    let mut cur = String::new();
                    for ch in inner.chars() {
                        if ch.is_ascii_digit() || ch == '.' {
                            cur.push(ch);
                        } else if !cur.is_empty() {
                            if let Ok(v) = cur.parse::<f64>() {
                                parts.push(v);
                            }
                            cur.clear();
                        }
                    }
                    if !cur.is_empty()
                        && let Ok(v) = cur.parse::<f64>()
                    {
                        parts.push(v);
                    }
                    if parts.len() >= 2 {
                        nums.push(0.5 * (parts[0] + parts[1]));
                    } else if parts.len() == 1 {
                        nums.push(parts[0]);
                    }
                }
                i += rel_end + 2;
                continue;
            }
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = cleaned[start..i].parse::<f64>() {
                nums.push(v);
            }
            continue;
        }
        i += 1;
    }
    if nums.is_empty() {
        return 1.0;
    }
    let low = cleaned.to_ascii_lowercase();
    if nums.len() >= 2 && low.contains("adds ") && low.contains(" to ") {
        return 0.5 * (nums[0] + nums[1]);
    }
    nums[0]
}

#[derive(Clone, Debug)]
pub struct PooledTier {
    pub family: String,
    pub tier: u8,
    pub ilvl: u8,
    pub weight: u32,
    pub text: String,
    pub name: String,
    pub catalyst_mask: u16,
}

/// Map `poe2db_1_0.json` modifier tags to PoE2 1.0 Catalyst tag bitmask.
pub fn tags_to_catalyst_mask(tags: &[String]) -> u16 {
    let mut mask = 0u16;
    for tag in tags {
        match tag.as_str() {
            "life" => mask |= CAT_TAG_LIFE,
            "mana" => mask |= CAT_TAG_MANA,
            "defences" | "armour" | "evasion" | "energy_shield" => mask |= CAT_TAG_DEFENCES,
            "attack" => mask |= CAT_TAG_ATTACK,
            "caster" | "caster_damage" | "caster_speed" => mask |= CAT_TAG_CASTER,
            "speed" => mask |= CAT_TAG_SPEED,
            "attribute" => mask |= CAT_TAG_ATTR,
            "chaos" | "chaos_damage" | "chaos_resistance" => mask |= CAT_TAG_CHAOS,
            "physical" | "physical_damage" => mask |= CAT_TAG_PHYS,
            "fire" | "fire_resistance" => mask |= CAT_TAG_FIRE,
            "cold" | "cold_resistance" => mask |= CAT_TAG_COLD,
            "lightning" | "lightning_resistance" => mask |= CAT_TAG_LIGHTNING,
            _ => {}
        }
    }
    mask
}

/// In-memory `poe2db_1_0.json` modifier database across all 54 equipable PoE2 1.0 slots.
#[derive(Clone, Debug, Default)]
pub struct Poe2Db {
    slots: HashMap<String, SlotModDb>,
    has_capability_tables: bool,
    feature_schemas: Vec<SlotFeatureSchema>,
}

impl Poe2Db {
    pub fn empty() -> Self {
        Self {
            slots: HashMap::new(),
            has_capability_tables: false,
            feature_schemas: Vec::new(),
        }
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
        Self::load_from_str(&raw)
    }

    pub fn load_from_str(json_str: &str) -> Result<Self, String> {
        let top: HashMap<String, serde_json::Value> =
            serde_json::from_str(json_str).map_err(|e| format!("parse poe2db json: {e}"))?;
        let mut slots = HashMap::with_capacity(top.len());
        let mut has_capability_tables = false;
        for (k, v) in top {
            if k == "_meta" || !v.is_object() {
                continue;
            }
            if let Ok(slot_db) = serde_json::from_value::<SlotModDb>(v) {
                if !slot_db.bloodmark.is_empty()
                    || !slot_db.essence.is_empty()
                    || !slot_db.perfect_essence.is_empty()
                    || !slot_db.desecrated_prefix.is_empty()
                    || !slot_db.desecrated_suffix.is_empty()
                {
                    has_capability_tables = true;
                }
                slots.insert(k, slot_db);
            }
        }
        let feature_schemas = Self::build_feature_schemas(&slots);
        Ok(Self {
            slots,
            has_capability_tables,
            feature_schemas,
        })
    }

    fn build_feature_schemas(slots: &HashMap<String, SlotModDb>) -> Vec<SlotFeatureSchema> {
        use crate::gbdt::{FEATURE_NAMES, MAX_SLOT_FEATURES, N_BASE_FEATURES};
        use crate::train::NUM_CANONICAL_SLOTS;

        type SlotFamEntries = HashMap<String, (Vec<String>, Option<String>)>;
        // Collect (canonical_key, normalized_templates, raw_family_lower) per canonical slot_id 0..20
        let mut per_slot: Vec<SlotFamEntries> =
            (0..NUM_CANONICAL_SLOTS).map(|_| HashMap::new()).collect();

        let mut register = |slot_id: usize, family: &str, text: &str| {
            if slot_id >= NUM_CANONICAL_SLOTS {
                return;
            }
            let fam_trim = family.trim();
            let norm = normalize_mod_template(text);
            let use_fam = !fam_trim.is_empty() && !fam_trim.eq_ignore_ascii_case("AbyssJewelMod");
            let key = if use_fam {
                format!("mod:{fam_trim}")
            } else if !norm.is_empty() {
                let trunc: String = norm.chars().take(64).collect();
                format!("mod:tpl:{trunc}")
            } else {
                return;
            };
            let entry = per_slot[slot_id]
                .entry(key)
                .or_insert_with(|| (Vec::new(), use_fam.then(|| fam_trim.to_ascii_lowercase())));
            if !norm.is_empty() && !entry.0.contains(&norm) {
                entry.0.push(norm);
            }
        };

        let mut sorted_keys: Vec<&String> = slots.keys().collect();
        sorted_keys.sort();
        for sk in sorted_keys {
            let slot_db = &slots[sk];
            let sid = slot_key_to_id(sk) as usize;
            for fam in &slot_db.prefix {
                if fam.tiers.is_empty() {
                    register(sid, &fam.family, "");
                } else {
                    for t in &fam.tiers {
                        register(sid, &fam.family, &t.text);
                    }
                }
            }
            for fam in &slot_db.suffix {
                if fam.tiers.is_empty() {
                    register(sid, &fam.family, "");
                } else {
                    for t in &fam.tiers {
                        register(sid, &fam.family, &t.text);
                    }
                }
            }
            for m in &slot_db.desecrated_prefix {
                register(sid, &m.family, &m.text);
            }
            for m in &slot_db.desecrated_suffix {
                register(sid, &m.family, &m.text);
            }
            for m in &slot_db.bloodmark {
                register(sid, &m.family, &m.text);
            }
            for m in &slot_db.perfect_essence {
                register(sid, &m.family, &m.text);
            }
            for m in &slot_db.breach {
                register(sid, &m.family, &m.text);
            }
        }

        let mut schemas = Vec::with_capacity(NUM_CANONICAL_SLOTS);
        for (sid, map) in per_slot.into_iter().enumerate() {
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            let cap = (N_BASE_FEATURES + keys.len()).min(MAX_SLOT_FEATURES);
            let mut feature_names: Vec<String> = Vec::with_capacity(cap);
            for &base_name in &FEATURE_NAMES {
                feature_names.push(base_name.to_string());
            }
            let mut template_to_feat: HashMap<String, u16> = HashMap::new();
            let mut family_to_feat: HashMap<String, u16> = HashMap::new();
            for key in keys {
                if feature_names.len() >= MAX_SLOT_FEATURES {
                    break;
                }
                let idx = feature_names.len() as u16;
                feature_names.push(key.clone());
                if let Some((templates, fam_low)) = map.get(&key) {
                    if let Some(fl) = fam_low {
                        family_to_feat.entry(fl.clone()).or_insert(idx);
                    }
                    for tpl in templates {
                        template_to_feat.entry(tpl.clone()).or_insert(idx);
                    }
                }
            }
            schemas.push(SlotFeatureSchema {
                slot_id: sid as u8,
                feature_names,
                template_to_feat,
                family_to_feat,
            });
        }
        schemas
    }

    /// Return the dynamic per-slot feature schema for canonical `slot_id` (`0..20`).
    pub fn slot_feature_schema(&self, slot_id: u8) -> Option<&SlotFeatureSchema> {
        self.feature_schemas.get(slot_id as usize)
    }

    /// Total feature count (base + dynamic mod families) for `slot_id`.
    pub fn slot_n_features(&self, slot_id: u8) -> usize {
        self.slot_feature_schema(slot_id)
            .map(|s| s.feature_names.len())
            .unwrap_or(crate::gbdt::N_BASE_FEATURES)
    }

    /// Match a parsed modifier (`family` + `text`) to its dynamic feature index in `slot_id`.
    /// Checks exact normalized text template first (handles `breach`, `desecrated`, `bloodmark`,
    /// `perfect_essence`, and `prefix`/`suffix` identically), then falls back to `family` name.
    pub fn match_dynamic_mod_feature(&self, slot_id: u8, family: &str, mod_text: &str) -> Option<u16> {
        let schema = self.slot_feature_schema(slot_id)?;
        let norm = normalize_mod_template(mod_text);
        if !norm.is_empty()
            && let Some(&idx) = schema.template_to_feat.get(&norm)
        {
            return Some(idx);
        }
        let fam_low = family.trim().to_ascii_lowercase();
        if !fam_low.is_empty()
            && let Some(&idx) = schema.family_to_feat.get(&fam_low)
        {
            return Some(idx);
        }
        None
    }

    pub fn slot_db(&self, slot_key: &str) -> Option<&SlotModDb> {
        self.slots.get(slot_key)
    }

    pub fn has_capability_tables(&self) -> bool {
        self.has_capability_tables
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Return `(family, ilvl)` from `poe2db_1_0.json` for a parsed modifier (matching `craft_advisor.py::_lookup_mod_meta`).
    pub fn lookup_mod_meta(
        &self,
        slot_key: &str,
        side: &str,
        name: &str,
        text: &str,
    ) -> (String, u8) {
        let low = text.to_ascii_lowercase();
        if low.contains("effect of socketed augment") {
            let v = extract_midpoint_int(text);
            let ilvl = if v > 0 && v <= 35 { 65 } else { 1 };
            return ("EssenceOfHorror".to_string(), ilvl);
        }
        let target_tmpl = normalize_mod_template(text);
        let rolled_val = extract_midpoint_int(text) as i32;

        if let Some(slot) = self.slots.get(slot_key) {
            let fams = if side == "prefix" {
                &slot.prefix
            } else {
                &slot.suffix
            };
            // 1) Exact tier name match in primary prefix/suffix pools (Ctrl+Alt+C)
            if !name.is_empty() {
                for fam in fams {
                    for t in &fam.tiers {
                        if t.name.eq_ignore_ascii_case(name) {
                            return (fam.family.clone(), t.ilvl);
                        }
                    }
                }
            }
            // 2) Desecrated mod pool lookup (matches both Ctrl+Alt+C and plain Ctrl+C)
            let desec_primary = if side == "prefix" {
                &slot.desecrated_prefix
            } else {
                &slot.desecrated_suffix
            };
            let desec_other = if side == "prefix" {
                &slot.desecrated_suffix
            } else {
                &slot.desecrated_prefix
            };
            if !target_tmpl.is_empty() {
                for pool in [desec_primary, desec_other] {
                    for d in pool {
                        if normalize_mod_template(&d.text) == target_tmpl {
                            return (d.family.clone(), d.ilvl);
                        }
                    }
                }
                // 3) Template + rolled-value match in primary prefix/suffix pools
                if let Some((fam, ilvl)) = match_template_in_families(fams, &target_tmpl, rolled_val) {
                    return (fam, ilvl);
                }
                // 4) Perfect Essence / Essence / Bloodmark / Breach pools
                for e in slot.perfect_essence.iter().chain(slot.essence.iter()) {
                    if normalize_mod_template(&e.text) == target_tmpl {
                        return (e.family.clone(), e.ilvl);
                    }
                }
                for bm in &slot.bloodmark {
                    if normalize_mod_template(&bm.text) == target_tmpl {
                        return (bm.family.clone(), bm.ilvl);
                    }
                }
                for br in &slot.breach {
                    if normalize_mod_template(&br.text) == target_tmpl {
                        return (br.family.clone(), br.ilvl);
                    }
                }
            }
        }

        // 5) Cross-slot fallback for Ring/Amulet/Jewellery Minion mods (e.g. Unset/Bone Ring minion
        //    affixes whose tier tables live on Sceptre/Helmet/Focus in poe2db_1_0.json)
        if !target_tmpl.is_empty() && low.contains("minion") {
            for fallback_slot in ["Sceptre", "Helmet (INT)", "Focus", "Amulet"] {
                if let Some(slot) = self.slots.get(fallback_slot) {
                    for fams in [&slot.prefix, &slot.suffix] {
                        if let Some((fam, ilvl)) =
                            match_template_in_families(fams, &target_tmpl, rolled_val)
                        {
                            return (fam, ilvl);
                        }
                    }
                    for pool in [&slot.desecrated_prefix, &slot.desecrated_suffix] {
                        for d in pool {
                            if normalize_mod_template(&d.text) == target_tmpl {
                                return (d.family.clone(), d.ilvl);
                            }
                        }
                    }
                }
            }
        }

        // Fallback text heuristics matching craft_advisor.py
        if low.contains("movement speed") {
            return (
                "MovementVelocity".to_string(),
                if low.contains("35%") { 82 } else { 65 },
            );
        }
        if low.contains("to maximum energy shield") && low.contains("increased energy shield") {
            return ("BaseLocalDefencesAndDefencePercent".to_string(), 78);
        }
        if low.contains("to maximum energy shield") && !low.contains("increased") {
            return ("BaseLocalDefences".to_string(), 54);
        }
        if low.contains("increased energy shield")
            && !low.contains("recharge")
            && !low.contains("stun")
            && !low.contains("life")
            && !low.contains("mana")
        {
            return ("DefencesPercent".to_string(), 60);
        }
        if low.contains("increased energy shield") && low.contains("stun threshold") {
            return ("DefencesPercentAndStunThreshold".to_string(), 74);
        }
        if low.contains("increased energy shield") && low.contains("maximum life") {
            return ("BaseLocalDefencesAndLife".to_string(), 78);
        }
        if low.contains("increased energy shield") && low.contains("maximum mana") {
            return ("BaseLocalDefencesAndMana".to_string(), 78);
        }
        if low.contains("to maximum life") && !low.contains("increased") {
            return ("IncreasedLife".to_string(), 60);
        }
        if low.contains("to maximum mana") && !low.contains("increased") {
            return ("IncreasedMana".to_string(), 60);
        }
        if low.contains("minions have") && low.contains("increased maximum life") {
            let ilvl = if rolled_val >= 46 {
                80
            } else if rolled_val >= 41 {
                64
            } else if rolled_val >= 36 {
                50
            } else if rolled_val >= 30 {
                38
            } else {
                20
            };
            return ("MinionLife".to_string(), ilvl);
        }
        if low.contains("minions have") && low.contains("attack and cast speed") {
            let ilvl = if rolled_val >= 14 {
                72
            } else if rolled_val >= 10 {
                50
            } else {
                25
            };
            return ("MinionAttackAndCastSpeed".to_string(), ilvl);
        }
        if low.contains("minions have") && low.contains("to all elemental resistances") {
            let ilvl = if rolled_val >= 20 {
                65
            } else if rolled_val >= 14 {
                44
            } else {
                20
            };
            return ("MinionElementalResistances".to_string(), ilvl);
        }
        if low.contains("minions have") && low.contains("critical") {
            let ilvl = if rolled_val >= 30 { 65 } else { 40 };
            return ("MinionCritical".to_string(), ilvl);
        }
        if low.contains("level of all minion skills") && low.contains("(desecrated)") {
            return ("IncreaseSocketedGemLevel".to_string(), 65);
        }
        (String::new(), 0)
    }

    /// Exact PoE2 1.0 weighted pool with Minimum Modifier Level + family retention + unknown-weight guard.
    pub fn build_mod_pool(
        &self,
        slot_key: &str,
        side: &str,
        min_ilvl: u8,
        max_ilvl: u8,
        blocked: &HashSet<String>,
    ) -> (Vec<PooledTier>, usize) {
        let Some(slot) = self.slots.get(slot_key) else {
            return (Vec::new(), 0);
        };
        let fams = if side == "prefix" {
            &slot.prefix
        } else {
            &slot.suffix
        };
        let mut out: Vec<PooledTier> = Vec::new();
        let mut unk = 0usize;

        for fam in fams {
            if blocked.contains(&fam.family) {
                continue;
            }
            let mut all_sorted: Vec<&ModTier> = fam.tiers.iter().collect();
            all_sorted.sort_by_key(|b| std::cmp::Reverse(b.ilvl));
            let tiered: Vec<(u8, &ModTier)> = all_sorted
                .into_iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    if t.ilvl <= max_ilvl {
                        Some(((i + 1).min(15) as u8, t))
                    } else {
                        None
                    }
                })
                .collect();
            if tiered.is_empty() {
                continue;
            }
            let mut kept: Vec<(u8, &ModTier)> = tiered
                .iter()
                .copied()
                .filter(|(_, t)| t.ilvl >= min_ilvl)
                .collect();
            if kept.is_empty() {
                kept.push(tiered[0]); // PoE2 family retention: highest rollable tier stays!
            }
            let cat_mask = tags_to_catalyst_mask(&fam.tags);
            for (ti, t) in kept {
                if !t.weight_known {
                    unk += 1;
                    continue;
                }
                if t.weight > 0 {
                    out.push(PooledTier {
                        family: fam.family.clone(),
                        tier: ti,
                        ilvl: t.ilvl,
                        weight: t.weight,
                        text: t.text.clone(),
                        name: t.name.clone(),
                        catalyst_mask: cat_mask,
                    });
                }
            }
        }

        // Uniform prior fallback when poe2db marks many tiers weight_known=false
        if unk > 0 && (out.is_empty() || unk > out.len() * 2) {
            for fam in fams {
                if blocked.contains(&fam.family) {
                    continue;
                }
                let mut all_sorted: Vec<&ModTier> = fam.tiers.iter().collect();
                all_sorted.sort_by_key(|b| std::cmp::Reverse(b.ilvl));
                let tiered: Vec<(u8, &ModTier)> = all_sorted
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, t)| {
                        if t.ilvl <= max_ilvl {
                            Some(((i + 1).min(15) as u8, t))
                        } else {
                            None
                        }
                    })
                    .collect();
                if tiered.is_empty() {
                    continue;
                }
                let mut kept: Vec<(u8, &ModTier)> = tiered
                    .iter()
                    .copied()
                    .filter(|(_, t)| t.ilvl >= min_ilvl)
                    .collect();
                if kept.is_empty() {
                    kept.push(tiered[0]);
                }
                let cat_mask = tags_to_catalyst_mask(&fam.tags);
                for (ti, t) in kept {
                    if t.weight_known {
                        continue;
                    }
                    out.push(PooledTier {
                        family: fam.family.clone(),
                        tier: ti,
                        ilvl: t.ilvl,
                        weight: 1000,
                        text: t.text.clone(),
                        name: t.name.clone(),
                        catalyst_mask: cat_mask,
                    });
                }
            }
        }

        (out, unk)
    }

    /// Build compact exact-weight `(ModPools, unk_weights)` for `(slot_key, ilvl)` matching `rust_bridge.py::_build_slot_pools`.
    pub fn build_mod_pools(&self, slot_key: &str, ilvl: u8) -> (ModPools, usize) {
        let (p0, p0_tot, unk_p) = self.build_prefix_entries(slot_key, 0, ilvl);
        let (p35, _, _) = self.build_prefix_entries(slot_key, 35, ilvl);
        let (p40, _, _) = self.build_prefix_entries(slot_key, 40, ilvl);
        let (p44, _, _) = self.build_prefix_entries(slot_key, 44, ilvl);
        let (p50, _, _) = self.build_prefix_entries(slot_key, 50, ilvl);
        let (p70, _, _) = self.build_prefix_entries(slot_key, 70, ilvl);
        let (s0, s0_tot, unk_s) = self.build_suffix_entries(slot_key, 0, ilvl);
        let (s35, _, _) = self.build_suffix_entries(slot_key, 35, ilvl);
        let (s40, _, _) = self.build_suffix_entries(slot_key, 40, ilvl);
        let (s44, _, _) = self.build_suffix_entries(slot_key, 44, ilvl);
        let (s50, _, _) = self.build_suffix_entries(slot_key, 50, ilvl);
        let (s70, _, _) = self.build_suffix_entries(slot_key, 70, ilvl);
        let desec_p = self.build_desecrated_entries(slot_key, 0, ilvl, None);
        let desec_s = self.build_desecrated_entries(slot_key, 1, ilvl, None);
        let desec_p_lords = [
            self.build_desecrated_entries(slot_key, 0, ilvl, Some("ulaman")),
            self.build_desecrated_entries(slot_key, 0, ilvl, Some("amanamu")),
            self.build_desecrated_entries(slot_key, 0, ilvl, Some("kurgal")),
        ];
        let desec_s_lords = [
            self.build_desecrated_entries(slot_key, 1, ilvl, Some("ulaman")),
            self.build_desecrated_entries(slot_key, 1, ilvl, Some("amanamu")),
            self.build_desecrated_entries(slot_key, 1, ilvl, Some("kurgal")),
        ];
        let caps = self.build_slot_capabilities(slot_key);
        let tier_table = self.build_tier_table(slot_key);

        (
            ModPools {
                p0,
                p35,
                p40,
                p44,
                p50,
                p70,
                s0,
                s35,
                s40,
                s44,
                s50,
                s70,
                p0_tot_weight: p0_tot,
                s0_tot_weight: s0_tot,
                desec_p,
                desec_s,
                desec_p_lords,
                desec_s_lords,
                caps,
                tier_table,
            },
            unk_p + unk_s,
        )
    }

    fn build_desecrated_entries(
        &self,
        slot_key: &str,
        side: u8,
        max_ilvl: u8,
        lord_filter: Option<&str>,
    ) -> Vec<PoolEntry> {
        let Some(slot) = self.slots.get(slot_key) else {
            return Vec::new();
        };
        let src = if side == 0 {
            &slot.desecrated_prefix
        } else {
            &slot.desecrated_suffix
        };
        if src.is_empty() {
            return Vec::new();
        }
        let mut buckets: HashMap<(u8, u8), (u64, u64, u64)> = HashMap::new();
        for m in src {
            if let Some(lf) = lord_filter
                && !m.lord.to_ascii_lowercase().contains(lf)
            {
                continue;
            }
            let mi = if m.ilvl > 0 { m.ilvl } else { 65 };
            if mi > max_ilvl {
                continue;
            }
            let w = (m.weight.max(1)) as u64;
            let low = m.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&m.text);

            let (fam_id, tier, val): (u8, u8, u16) = if low.contains("increased maximum mana") {
                let v = if slot_key_to_id(slot_key) == SLOT_RING {
                    mid_val
                } else {
                    0
                };
                (FAM_DESEC_CB, 1, v)
            } else if low.contains("corrupted blood")
                || low.contains("spirit reservation efficiency")
                || low.contains("onslaught")
                || low.contains("unholy might")
            {
                (FAM_DESEC_CB, 1, 0)
            } else {
                let (cfam, cval) = classify_universal_mod(side, &low, &m.family, 1, mid_val, slot_key);
                let fid = family_name_to_id(cfam).unwrap_or(if side == 0 {
                    FAM_DEAD_P
                } else {
                    FAM_DEAD_S
                });
                let bt = if fid == FAM_DEAD_P || fid == FAM_DEAD_S {
                    4
                } else {
                    1
                };
                (fid, bt, cval)
            };

            let entry = buckets.entry((fam_id, tier)).or_insert((0, 0, 0));
            entry.0 += w;
            entry.1 += w * (val as u64);
            entry.2 += w * (mi as u64);
        }
        let mut out: Vec<PoolEntry> = buckets
            .into_iter()
            .filter(|(_, (w, _, _))| *w > 0)
            .map(|((fam_id, tier), (w, val_sum, ilvl_sum))| {
                let avg_val = ((val_sum as f64) / (w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((ilvl_sum as f64) / (w as f64)).round().clamp(0.0, 127.0) as u8;
                PoolEntry {
                    weight: w as f64,
                    mod_u64: pack_mod(side, fam_id, tier.min(15), avg_ilvl, avg_val, FLG_DESEC),
                    catalyst_mask: 0,
                    group_id: 1000u16.saturating_add((fam_id as u16) * 16 + (tier as u16)),
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        out
    }

    pub fn build_slot_capabilities(&self, slot_key: &str) -> SlotCapabilities {
        let slot_id = slot_key_to_id(slot_key);
        if !self.has_capability_tables {
            return SlotCapabilities::fallback(slot_id, Some(slot_key));
        }
        let Some(slot) = self.slots.get(slot_key) else {
            return SlotCapabilities::fallback(slot_id, Some(slot_key));
        };

        let mut caps = SlotCapabilities {
            initialized: true,
            from_poe2db: true,
            has_desecrated_p: !slot.desecrated_prefix.is_empty(),
            has_desecrated_s: !slot.desecrated_suffix.is_empty(),
            ..SlotCapabilities::default()
        };

        // 1 & 2. Dynamically load ALL slot-legal Greater Essences + Perfect Essences / Corrupted Essences / Alloys
        // directly from `poe2db_1_0.json` (deduplicated by (name, side, fam)).
        let mut ess_map: HashMap<(String, u8, u8), EssenceEntry> = HashMap::new();
        let mut push_essence = |e: &EssenceMod, is_greater: bool, is_perfect: bool| {
            let name_trim = e.name.trim();
            if name_trim.is_empty()
                || name_trim.eq_ignore_ascii_case("Essence of the Abyss")
            {
                return;
            }
            let side = if e.side.eq_ignore_ascii_case("prefix") {
                0u8
            } else {
                1u8
            };
            let low = e.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&e.text);
            let tier = if is_perfect { 1u8 } else { 2u8 };
            let (fam_id, val) = if low.contains("effect of socketed augment") {
                (FAM_HORROR, if mid_val > 0 { mid_val } else { 25 })
            } else {
                let (cfam, cval) =
                    classify_universal_mod(side, &low, &e.family, tier, mid_val, slot_key);
                let fid = family_name_to_id(cfam).unwrap_or(if side == 0 {
                    FAM_DEAD_P
                } else {
                    FAM_DEAD_S
                });
                (fid, cval)
            };
            if fam_id == FAM_DEAD_P || fam_id == FAM_DEAD_S {
                return;
            }
            let entry = EssenceEntry {
                name: name_trim.to_string(),
                side,
                fam: fam_id,
                tier,
                ilvl: e.ilvl.max(1),
                val,
                is_greater,
                is_perfect,
                is_alloy: e.is_alloy,
                mod_text: e.text.clone(),
            };
            let key = (name_trim.to_ascii_lowercase(), side, fam_id);
            match ess_map.get_mut(&key) {
                Some(existing) => {
                    if entry.val > existing.val {
                        *existing = entry;
                    }
                }
                None => {
                    ess_map.insert(key, entry);
                }
            }
        };

        for e in &slot.essence {
            if e.name.starts_with("Greater ") {
                push_essence(e, true, false);
            }
        }
        for e in &slot.perfect_essence {
            push_essence(e, false, true);
        }

        let mut essences: Vec<EssenceEntry> = ess_map.into_values().collect();
        essences.sort_by(|a, b| {
            a.side
                .cmp(&b.side)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.fam.cmp(&b.fam))
        });
        caps.essences = essences;

        // 3. Bloodmarks straight from poe2db `bloodmark` table (enforcing PoE2 1.0 slot pools:
        //    Eldra = Helmet/Body/Gloves/Boots ONLY; Komaki = Weapons excl. Sceptre/Quiver;
        //    Sevira = Belt + Amulet `conquerors_vampire_mod`; Rithva = Ring + Amulet `conquerors_maraketh_mod`).
        let bloodmark_allowed = !matches!(
            slot_id,
            SLOT_FOCUS | SLOT_SHIELD | SLOT_SCEPTRE | SLOT_QUIVER | SLOT_JEWEL
        );
        if bloodmark_allowed && !slot.bloodmark.is_empty() {
            let build_bm_outcomes = |entries: &[&BloodmarkMod], min_floor: u8| -> (u8, u8, Vec<(f64, u64)>) {
                if entries.is_empty() {
                    return (0, 0, Vec::new());
                }
                let n = entries.len();
                let raw_min = entries
                    .iter()
                    .map(|b| b.ilvl)
                    .filter(|&v| v > 0)
                    .min()
                    .unwrap_or(65);
                let min_ilvl = raw_min.max(min_floor);
                let mut counts: HashMap<u64, usize> = HashMap::new();
                for bm in entries {
                    let low = bm.text.to_ascii_lowercase();
                    let mid = extract_midpoint_int(&bm.text);
                    let tok = if low.contains("grants skill: decompose") {
                        pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                    } else if low.contains("cannot be frozen") {
                        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)
                    } else if low.contains("immune to chill") {
                        pack_mod(1, FAM_ELDRA_S, 1, 65, 1, FLG_FRAC)
                    } else if low.contains("skill reservation efficiency")
                        || low.contains("grants skill:")
                    {
                        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)
                    } else if low.contains("corrupted blood") {
                        pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_FRAC)
                    } else if low.contains("charm slot") {
                        pack_mod(1, FAM_CHARM_SLOTS, 1, 65, mid.max(1), FLG_FRAC)
                    } else {
                        let (cfam, cval) =
                            classify_universal_mod(1, &low, &bm.family, 1, mid, slot_key);
                        let fid = family_name_to_id(cfam).unwrap_or(FAM_ELDRA_DECOMP);
                        if fid == FAM_DEAD_S {
                            pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                        } else {
                            pack_mod(1, fid, 1, 65, cval, FLG_FRAC)
                        }
                    };
                    *counts.entry(tok).or_insert(0) += 1;
                }
                let inv = 1.0 / (n as f64);
                let mut outcomes: Vec<(f64, u64)> = counts
                    .into_iter()
                    .map(|(tok, c)| ((c as f64) * inv, tok))
                    .collect();
                outcomes.sort_by_key(|&(_, tok)| tok);
                (n.min(255) as u8, min_ilvl, outcomes)
            };

            if slot_id == SLOT_AMULET {
                // Amulet supports BOTH Bloodvial of Rithva (`conquerors_maraketh_mod`)
                // AND Bloodvial of Sevira (`conquerors_vampire_mod`)!
                let rithva_entries: Vec<&BloodmarkMod> = slot
                    .bloodmark
                    .iter()
                    .filter(|b| {
                        b.tags.is_empty()
                            || b.tags
                                .iter()
                                .any(|t| t.eq_ignore_ascii_case("conquerors_maraketh_mod"))
                    })
                    .collect();
                let sevira_entries: Vec<&BloodmarkMod> = slot
                    .bloodmark
                    .iter()
                    .filter(|b| {
                        b.tags
                            .iter()
                            .any(|t| t.eq_ignore_ascii_case("conquerors_vampire_mod"))
                    })
                    .collect();
                let (rc, rm, ro) = build_bm_outcomes(&rithva_entries, 65);
                caps.bloodmark_count = rc;
                caps.bloodmark_min_ilvl = rm;
                caps.bloodmark_outcomes = ro;
                let (sc, sm, so) = build_bm_outcomes(&sevira_entries, 65);
                caps.sevira_bloodmark_count = sc;
                caps.sevira_bloodmark_min_ilvl = sm;
                caps.sevira_bloodmark_outcomes = so;
            } else {
                let all_entries: Vec<&BloodmarkMod> = slot.bloodmark.iter().collect();
                // PoE2 1.0: Bloodvial of Sevira (Belts) requires ilvl 75+; Eldra/Rithva/Komaki require 65+
                let min_floor = if slot_id == SLOT_BELT { 75 } else { 65 };
                let (c, m, o) = build_bm_outcomes(&all_entries, min_floor);
                caps.bloodmark_count = c;
                caps.bloodmark_min_ilvl = m;
                caps.bloodmark_outcomes = o;
            }
        }

        caps
    }

    fn build_prefix_entries(
        &self,
        slot_key: &str,
        min_ilvl: u8,
        max_ilvl: u8,
    ) -> (Vec<PoolEntry>, f64, usize) {
        let empty = HashSet::new();
        let (pool, unk) = self.build_mod_pool(slot_key, "prefix", min_ilvl, max_ilvl, &empty);
        if pool.is_empty() {
            return (Vec::new(), 0.0, unk);
        }

        struct Bucket {
            w: u64,
            val_sum: u64,
            ilvl_sum: u64,
            fam: &'static str,
            tier: u8,
            catalyst_mask: u16,
            group_id: u16,
        }

        let is_es_armour = matches!(
            slot_key,
            "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Body Armour (INT)" | "Focus"
        );
        let mut raw_fam_ids: HashMap<String, u16> = HashMap::new();
        let mut next_gid = 1u16;
        let mut buckets: HashMap<(&'static str, u8, u16), Bucket> = HashMap::new();
        let mut tot: u64 = 0;

        for m in &pool {
            let gid = *raw_fam_ids.entry(m.family.clone()).or_insert_with(|| {
                let id = next_gid;
                next_gid = next_gid.saturating_add(1);
                id
            });
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let w = m.weight as u64;
            let low = m.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&m.text);

            let (bkey, rec_fam, val): ((&'static str, u8, u16), &'static str, u16) =
                if m.family == "MovementVelocity" {
                    let v = if t == 1 {
                        35
                    } else if t == 2 {
                        30
                    } else if t == 3 {
                        25
                    } else {
                        mid_val.min(20)
                    };
                    (("MovementVelocity", t, gid), "MovementVelocity", v)
                } else if is_es_armour && m.family == "BaseLocalDefences" {
                    (
                        ("BaseLocalDefences", t.min(2), gid),
                        "BaseLocalDefences",
                        mid_val,
                    )
                } else if is_es_armour && m.family == "DefencesPercent" {
                    (("DefencesPercent", t.min(4), gid), "DefencesPercent", mid_val)
                } else if is_es_armour && m.family == "BaseLocalDefencesAndDefencePercent" {
                    let pct_mid = m
                        .text
                        .split(" + ")
                        .find(|s| s.to_ascii_lowercase().contains("increased energy shield"))
                        .map(extract_midpoint_int)
                        .filter(|&v| v > 0)
                        .unwrap_or(mid_val);
                    (
                        ("BaseLocalDefencesAndDefencePercent", t.min(3), gid),
                        "BaseLocalDefencesAndDefencePercent",
                        pct_mid,
                    )
                } else if is_es_armour
                    && matches!(
                        m.family.as_str(),
                        "DefencesPercentAndStunThreshold"
                            | "BaseLocalDefencesAndLife"
                            | "BaseLocalDefencesAndMana"
                    )
                {
                    let static_fam: &'static str = match m.family.as_str() {
                        "DefencesPercentAndStunThreshold" => "DefencesPercentAndStunThreshold",
                        "BaseLocalDefencesAndLife" => "BaseLocalDefencesAndLife",
                        _ => "BaseLocalDefencesAndMana",
                    };
                    ((static_fam, if t <= 2 { 1 } else { 3 }, gid), static_fam, mid_val)
                } else {
                    let (cfam, cval) =
                        classify_universal_mod(0, &low, &m.family, t, mid_val, slot_key);
                    if cfam == "Dead_P" {
                        (("Dead_P", if mi >= 50 { 1 } else { 3 }, gid), "Dead_P", 0)
                    } else {
                        let tb = if t <= 2 {
                            1
                        } else if t <= 4 {
                            3
                        } else {
                            5
                        };
                        ((cfam, tb, gid), cfam, cval)
                    }
                };

            tot += w;
            let entry = buckets.entry(bkey).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam: rec_fam,
                tier: t,
                catalyst_mask: 0,
                group_id: gid,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
            entry.catalyst_mask |= m.catalyst_mask;
        }

        let mut out: Vec<PoolEntry> = buckets
            .into_values()
            .filter(|b| b.w > 0)
            .map(|b| {
                let avg_val = ((b.val_sum as f64) / (b.w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((b.ilvl_sum as f64) / (b.w as f64)).round().clamp(0.0, 127.0) as u8;
                let fam_id = family_name_to_id(b.fam).unwrap_or(FAM_DEAD_P);
                PoolEntry {
                    weight: b.w as f64,
                    mod_u64: pack_mod(0, fam_id, b.tier.min(15), avg_ilvl, avg_val, 0),
                    catalyst_mask: b.catalyst_mask,
                    group_id: b.group_id,
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        (out, tot as f64, unk)
    }

    fn build_suffix_entries(
        &self,
        slot_key: &str,
        min_ilvl: u8,
        max_ilvl: u8,
    ) -> (Vec<PoolEntry>, f64, usize) {
        let empty = HashSet::new();
        let (pool, unk) = self.build_mod_pool(slot_key, "suffix", min_ilvl, max_ilvl, &empty);
        if pool.is_empty() {
            return (Vec::new(), 0.0, unk);
        }

        struct Bucket {
            w: u64,
            val_sum: u64,
            ilvl_sum: u64,
            fam: &'static str,
            tier: u8,
            catalyst_mask: u16,
            group_id: u16,
        }

        let mut raw_fam_ids: HashMap<String, u16> = HashMap::new();
        let mut next_gid = 1u16;
        let mut buckets: HashMap<(&'static str, u8), Bucket> = HashMap::new();
        let mut tot: u64 = 0;

        for m in &pool {
            let gid = *raw_fam_ids.entry(m.family.clone()).or_insert_with(|| {
                let id = next_gid;
                next_gid = next_gid.saturating_add(1);
                id
            });
            let low = m.text.to_ascii_lowercase();
            let w = m.weight as u64;
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let hi_flag = u8::from(mi >= 50);

            let mid_val = extract_midpoint_int(&m.text);
            let (cfam, cval) = classify_universal_mod(1, &low, &m.family, t, mid_val, slot_key);
            let (fam, tier, val): (&'static str, u8, u16) = if cfam == "Dead_S" {
                ("Dead_S", 4, 0)
            } else {
                let bt = if t <= 2 {
                    1
                } else if t <= 4 {
                    3
                } else {
                    t
                };
                (cfam, bt, cval)
            };

            tot += w;
            let entry = buckets.entry((fam, hi_flag)).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam,
                tier,
                catalyst_mask: 0,
                group_id: gid,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
            entry.catalyst_mask |= m.catalyst_mask;
        }

        let mut out: Vec<PoolEntry> = buckets
            .into_values()
            .filter(|b| b.w > 0)
            .map(|b| {
                let avg_val = ((b.val_sum as f64) / (b.w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((b.ilvl_sum as f64) / (b.w as f64)).round().clamp(0.0, 127.0) as u8;
                let fam_id = family_name_to_id(b.fam).unwrap_or(FAM_DEAD_S);
                PoolEntry {
                    weight: b.w as f64,
                    mod_u64: pack_mod(1, fam_id, b.tier.min(15), avg_ilvl, avg_val, 0),
                    catalyst_mask: b.catalyst_mask,
                    group_id: b.group_id,
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        (out, tot as f64, unk)
    }

    /// Build exact `(side, fam_id, tier, ilvl, val)` tier table directly from `poe2db_1_0.json`
    /// so `ACT_UPGRADE_FM` (+1 tier Upgrading Forgemarks) uses true `poe2db` tier values instead of
    /// a hardcoded multiplier.
    fn build_tier_table(&self, slot_key: &str) -> Vec<(u8, u8, u8, u8, u16)> {
        let Some(slot) = self.slots.get(slot_key) else {
            return Vec::new();
        };
        let mut best: HashMap<(u8, u8, u8), (u8, u16)> = HashMap::new();
        for (side, fams) in [(0u8, &slot.prefix), (1u8, &slot.suffix)] {
            for fam in fams {
                let mut sorted: Vec<&ModTier> = fam.tiers.iter().collect();
                sorted.sort_by_key(|t| std::cmp::Reverse(t.ilvl));
                for (i, t) in sorted.into_iter().enumerate() {
                    let tier = (i + 1).min(15) as u8;
                    let low = t.text.to_ascii_lowercase();
                    let mid = extract_midpoint_int(&t.text);
                    let (cfam, cval) =
                        classify_universal_mod(side, &low, &fam.family, tier, mid, slot_key);
                    let Some(fid) = family_name_to_id(cfam) else {
                        continue;
                    };
                    if fid == FAM_DEAD_P || fid == FAM_DEAD_S {
                        continue;
                    }
                    let key = (side, fid, tier);
                    let entry = best.entry(key).or_insert((t.ilvl, cval));
                    if cval > entry.1 {
                        *entry = (t.ilvl, cval);
                    }
                }
            }
        }
        let mut out: Vec<(u8, u8, u8, u8, u16)> = best
            .into_iter()
            .map(|((side, fid, tier), (ilvl, val))| (side, fid, tier, ilvl, val))
            .collect();
        out.sort_unstable();
        out
    }
}

/// Extract the first `(lo, hi)` numeric range from a `poe2db` tier template (e.g. `"(46—50)%"` -> `(46, 50)`,
/// or `"+2 to Level..."` -> `(2, 2)`).
fn parse_tier_first_range(text: &str) -> Option<(i32, i32)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    for i in 0..n {
        if chars[i] == '(' {
            let mut j = i + 1;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            let a_start = j;
            while j < n && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > a_start {
                let a_str: String = chars[a_start..j].iter().collect();
                while j < n && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < n && matches!(chars[j], '-' | '–' | '—') {
                    j += 1;
                    while j < n && chars[j].is_whitespace() {
                        j += 1;
                    }
                    let b_start = j;
                    while j < n && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > b_start
                        && let (Ok(a), Ok(b)) = (
                            a_str.parse::<i32>(),
                            chars[b_start..j].iter().collect::<String>().parse::<i32>(),
                        )
                    {
                        return Some((a.min(b), a.max(b)));
                    }
                }
            }
        }
    }
    let mid = extract_midpoint_int(text) as i32;
    (mid > 0).then_some((mid, mid))
}

/// Match a normalized modifier template + rolled value against a list of `poe2db` [`ModFamily`]
/// entries, returning `(family, ilvl)` for the tier whose range contains `rolled_val` (or closest tier).
fn match_template_in_families(
    fams: &[ModFamily],
    target_tmpl: &str,
    rolled_val: i32,
) -> Option<(String, u8)> {
    let mut best_exact: Option<(String, u8)> = None;
    let mut best_close: Option<(i32, String, u8)> = None;
    for fam in fams {
        for t in &fam.tiers {
            if normalize_mod_template(&t.text) != target_tmpl {
                continue;
            }
            if rolled_val > 0
                && let Some((lo, hi)) = parse_tier_first_range(&t.text)
            {
                if (lo..=hi).contains(&rolled_val) {
                    if best_exact.as_ref().is_none_or(|b| t.ilvl > b.1) {
                        best_exact = Some((fam.family.clone(), t.ilvl));
                    }
                    continue;
                }
                let dist = if rolled_val < lo {
                    lo - rolled_val
                } else {
                    rolled_val - hi
                };
                if best_close
                    .as_ref()
                    .is_none_or(|b| dist < b.0 || (dist == b.0 && t.ilvl > b.2))
                {
                    best_close = Some((dist, fam.family.clone(), t.ilvl));
                }
            } else if best_close.as_ref().is_none_or(|b| t.ilvl > b.2) {
                best_close = Some((i32::MAX / 2, fam.family.clone(), t.ilvl));
            }
        }
    }
    best_exact.or_else(|| best_close.map(|(_, f, i)| (f, i)))
}
