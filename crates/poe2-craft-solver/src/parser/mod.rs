//! Pure-Rust PoE2 `Ctrl+C` / `Ctrl+Alt+C` item parser, 54-slot resolver, state builder, and visual plan builder.
//!
//! Module map:
//! - `mod.rs`: Core item/slot types (`ParsedItem`, `ParsedMod`, `VisualSlots`, `RankedMove`),
//!   base defence lookups, buyout parsing, numeric range helpers, and `parse_poe2_item`.
//! - [`classify`]: Universal 54-slot mod classifier (`classify_universal_mod`) and
//!   `ParsedItem -> (CraftState, ItemMeta)` conversion (`state_from_parsed`, `parsed_mod_to_token`).
//! - [`highlight`]: Visual plan target highlighting, concise move/mod labels, and item warnings.
//! - `tests`: Parser, state conversion, and target highlight unit tests.

mod classify;
mod highlight;
#[cfg(test)]
mod tests;

pub use classify::{
    classify_mod_minion_kind, classify_universal_mod, compute_belt_flask_score,
    compute_mod_minion_score, parsed_mod_to_token, state_from_parsed,
};
pub use highlight::{
    build_item_warnings, build_item_warnings_with_val, build_visual_plan,
    extract_catalyst_name_from_action, short_action_name, short_mod_text,
};
use classify::{contains_any, matches_quiver_additional_proj};

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::poe2db::Poe2Db;
use crate::solver::{ActionOutcome, RawRankedLine, SolverPrices};
use crate::state::*;

/// Data-driven PoE2 1.0 Q0 base Energy Shield lookup across all canonical equipable bases.
pub fn base_es_for(base_type: &str) -> Option<i32> {
    crate::base_items::lookup_base(base_type)
        .filter(|spec| spec.es > 0.0)
        .map(|spec| spec.es.round() as i32)
}

/// Data-driven PoE2 1.0 Q0 base Evasion Rating lookup across all canonical equipable bases.
pub fn base_ev_for(base_type: &str) -> Option<i32> {
    crate::base_items::lookup_base(base_type)
        .filter(|spec| spec.ev > 0.0)
        .map(|spec| spec.ev.round() as i32)
}

/// Data-driven PoE2 1.0 Q0 base Armour lookup across all canonical equipable bases.
pub fn base_ar_for(base_type: &str) -> Option<i32> {
    crate::base_items::lookup_base(base_type)
        .filter(|spec| spec.ar > 0.0)
        .map(|spec| spec.ar.round() as i32)
}

/// Resolve any PoE2 1.0 Tablet name (Normal, Rare, Magic prefixed/suffixed like
/// `"Elevated Ritual Tablet of the Dogma"`, or legacy `"Breach Precursor Tablet"`) to its exact
/// canonical 1-of-8 Tablet slot/base name.
pub fn canonical_tablet_kind(raw: &str) -> Option<&'static str> {
    let low = raw.trim().to_ascii_lowercase();
    if !low.contains("tablet") {
        return None;
    }
    for &(needle, canonical) in &[
        ("abyss", "Abyss Tablet"),
        ("breach", "Breach Tablet"),
        ("delirium", "Delirium Tablet"),
        ("expedition", "Expedition Tablet"),
        ("irradiated", "Irradiated Tablet"),
        ("overseer", "Overseer Tablet"),
        ("ritual", "Ritual Tablet"),
        ("temple", "Temple Tablet"),
    ] {
        if low.contains(needle) {
            return Some(canonical);
        }
    }
    None
}

/// Extract remaining Tablet map uses (`10 uses remaining`, `10(10-10) uses remaining`,
/// `1 use remaining`) from an implicit or tooltip line.
pub fn extract_uses_remaining(text: &str) -> Option<u8> {
    let low = text.to_ascii_lowercase();
    let idx = low
        .find(" uses remaining")
        .or_else(|| low.find(" use remaining"))?;
    let prefix = text[..idx].trim();
    // Strip optional trailing `(lo-hi)` inline range from `Ctrl+Alt+C` (`10(10-10)` -> `10`).
    let stripped = if prefix.ends_with(')')
        && let Some(open) = prefix.rfind('(')
    {
        prefix[..open].trim()
    } else {
        prefix
    };
    let num_tok = stripped.split_whitespace().last()?;
    let val: u32 = num_tok.parse().ok()?;
    Some(val.min(255) as u8)
}

fn normalize_base_type(raw_bt: &str, rarity: &str, item_class: &str) -> String {
    let s = crate::base_items::strip_base_prefixes(raw_bt);
    if let Some(tab) = canonical_tablet_kind(s) {
        return tab.to_string();
    }
    if let Some(spec) = crate::base_items::lookup_base(s) {
        return spec.name.clone();
    }
    let is_magic = rarity.eq_ignore_ascii_case("magic");
    let is_normal = rarity.eq_ignore_ascii_case("normal");
    if is_magic || is_normal {
        if let Some(canonical) =
            crate::base_items::extract_canonical_base_for_class(s, item_class)
        {
            return canonical.to_string();
        }
        if is_magic && let Some(of_pos) = s.find(" of ") {
            return s[..of_pos].trim().to_string();
        }
    }
    s.to_string()
}

fn slot_map_default(item_class: &str) -> String {
    match item_class {
        "Boots" => "Boots (INT)",
        "Gloves" => "Gloves (INT)",
        "Helmets" => "Helmet (INT)",
        "Body Armours" => "Body Armour (INT)",
        "Foci" => "Focus",
        "Shields" => "Tower Shield",
        "Bucklers" => "Buckler",
        "Belts" => "Belt",
        "Rings" => "Ring",
        "Amulets" => "Amulet",
        "Bows" => "Bow",
        "Crossbows" => "Crossbow",
        "Quivers" => "Quiver",
        "Wands" => "Wand",
        "Sceptres" => "Sceptre",
        "Staves" => "Staff",
        "Quarterstaves" => "Quarterstaff",
        "Spears" => "Spear",
        "Two Hand Swords" => "Two-Hand Sword",
        "One Hand Swords" => "One-Hand Sword",
        "Two Hand Maces" => "Two-Hand Mace",
        "One Hand Maces" => "One-Hand Mace",
        "Two Hand Axes" => "Two-Hand Axe",
        "One Hand Axes" => "One-Hand Axe",
        "Daggers" => "Dagger",
        "Claws" => "Claw",
        "Flails" => "Flail",
        "Traps" => "Trap",
        "Talismans" => "Talisman",
        "Jewels" => "Sapphire Jewel",
        other => other,
    }
    .to_string()
}

/// Resolve exact 1-of-54 `poe2db_1_0.json` slot key from Item Class + defence lines + base name.
pub fn resolve_slot_key(
    item_class: &str,
    base_type: &str,
    armour: i32,
    evasion: i32,
    es: i32,
) -> String {
    let ic = item_class.trim();
    let bt_low = base_type.to_ascii_lowercase();
    let (armour, evasion, es) = if armour == 0 && evasion == 0 && es == 0 {
        if let Some(bi) = crate::base_items::lookup_base(base_type) {
            (
                bi.ar.round() as i32,
                bi.ev.round() as i32,
                bi.es.round() as i32,
            )
        } else {
            (0, 0, 0)
        }
    } else {
        (armour, evasion, es)
    };
    if matches!(ic, "Boots" | "Gloves" | "Helmets" | "Body Armours") {
        let prefix = match ic {
            "Boots" => "Boots",
            "Gloves" => "Gloves",
            "Helmets" => "Helmet",
            _ => "Body Armour",
        };
        let (has_ar, has_ev, has_es) = (armour > 0, evasion > 0, es > 0);
        if has_ar && has_ev && has_es && ic == "Body Armours" {
            return "Body Armour (STR/DEX/INT)".to_string();
        }
        if has_ev && has_es {
            return format!("{prefix} (DEX/INT)");
        }
        if has_ar && has_es {
            return format!("{prefix} (STR/INT)");
        }
        if has_ar && has_ev {
            return format!("{prefix} (STR/DEX)");
        }
        if has_ev && !has_es {
            return format!("{prefix} (DEX)");
        }
        if has_ar && !has_es {
            return format!("{prefix} (STR)");
        }
        return format!("{prefix} (INT)");
    }
    let ic_low = ic.to_ascii_lowercase();
    if ic == "Shields" || ic_low.contains("shield") || ic_low.contains("buckler") {
        if bt_low.contains("buckler") || (evasion > 0 && armour == 0 && es == 0) {
            return "Buckler".to_string();
        }
        if es > 0 || bt_low.contains("crest") {
            return "Crest Shield".to_string();
        }
        if evasion > 0 || bt_low.contains("targe") {
            return "Targe".to_string();
        }
        return "Tower Shield".to_string();
    }
    if ic == "Jewels" || ic_low.contains("jewel") {
        let s = if bt_low.contains("time-lost") {
            if bt_low.contains("ruby") { "Time-Lost Ruby" }
            else if bt_low.contains("emerald") { "Time-Lost Emerald" }
            else if bt_low.contains("diamond") { "Time-Lost Diamond" }
            else { "Time-Lost Sapphire" }
        } else if bt_low.contains("ruby") { "Ruby Jewel" }
        else if bt_low.contains("emerald") { "Emerald Jewel" }
        else { "Sapphire Jewel" };
        return s.to_string();
    }
    if ic_low.contains("tablet") || bt_low.contains("tablet") {
        return canonical_tablet_kind(base_type).unwrap_or("Irradiated Tablet").to_string();
    }
    slot_map_default(ic)
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ParsedMod {
    pub side: String, // "prefix" | "suffix"
    pub name: String,
    pub tier: u8,
    pub text: String,
    pub fractured: bool,
    pub desecrated: bool,
    pub crafted: bool,
    pub family: String,
    pub ilvl: u8,
    pub is_good: bool,
    /// Catalyst quality multiplier reported on `Ctrl+Alt+C` headers (e.g. `— 60% Increased` -> `60`),
    /// where PoE2 prints unscaled base roll values on the body line instead of catalyzed values.
    #[serde(default)]
    pub quality_inc_pct: u8,
    /// Optional negative quality multiplier reported on `Ctrl+Alt+C` headers (`— N% Decreased`).
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub quality_dec_pct: u8,
}

impl ParsedMod {
    /// Net signed quality percentage scaling from a `Ctrl+Alt+C` header (`+N` for `N% Increased`,
    /// `-N` for `N% Decreased`, `0` when no quality scaling header was present).
    #[inline]
    pub fn effective_quality_pct(&self) -> i32 {
        i32::from(self.quality_inc_pct) - i32::from(self.quality_dec_pct)
    }
}

/// Scale every rolled numeric token in a PoE2 modifier line by `quality_pct` (`+60` for `60%
/// Increased`, `-20` for `20% Decreased`) using PoE2's exact truncation rules:
/// - Integer rolls use exact integer division `(vi * (100 + quality_pct)) / 100` (zero IEEE-754
///   rounding errors such as `20 * 1.15 = 22.999999999999996`).
/// - Decimal rolls (e.g. `7.5 Life Regeneration per second`) scale proportionally with 1-decimal
///   floor (`floor(v * (100 + quality_pct) / 10) * 0.1`).
/// - Strips any trailing `Ctrl+Alt+C` inline `(lo-hi)` roll range immediately after each scaled
///   number so downstream feature extractors match Trade2 / plain `Ctrl+C` lines identically.
pub fn scale_mod_text_by_quality_pct(line: &str, quality_pct: i32) -> String {
    if quality_pct == 0 {
        return line.to_string();
    }
    let scale_i64 = (100i64 + i64::from(quality_pct)).max(0);
    let scale_f64 = scale_i64 as f64;
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n
                && (bytes[i].is_ascii_digit()
                    || (!has_dot && bytes[i] == b'.' && i + 1 < n && bytes[i + 1].is_ascii_digit()))
            {
                if bytes[i] == b'.' {
                    has_dot = true;
                }
                i += 1;
            }
            let num_str = &line[start..i];
            let scaled = if !has_dot
                && let Ok(vi) = num_str.parse::<i64>()
            {
                Some(((vi * scale_i64) / 100).to_string())
            } else if let Ok(v) = num_str.parse::<f64>() {
                let sv = ((v * scale_f64) / 10.0 + 1e-9).floor() * 0.1;
                Some(format!("{sv:.1}"))
            } else {
                None
            };
            if let Some(sv_str) = scaled {
                out.push_str(&sv_str);
                if i < n
                    && bytes[i] == b'('
                    && let Some(rel_end) = line[i + 1..].find(')')
                {
                    let inner = &line[i + 1..i + 1 + rel_end];
                    let is_range = inner.chars().any(|c| c.is_ascii_digit())
                        && inner.chars().all(|c| {
                            c.is_ascii_digit() || matches!(c, '.' | '-' | '–' | '—' | '+' | ' ')
                        });
                    if is_range {
                        i += rel_end + 2;
                    }
                }
            } else {
                out.push_str(num_str);
            }
        } else if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParsedItem {
    pub item_class: String,
    pub slot_key: String,
    pub rarity: String,
    pub name: String,
    pub base_type: String,
    pub ilvl: u8,
    pub quality: u8,
    pub energy_shield: i32,
    pub evasion: i32,
    pub armour: i32,
    pub phys_dps: f64,
    pub ele_dps: f64,
    pub total_dps: f64,
    pub charm_slots: u8,
    pub sockets: u8,
    pub corrupted: bool,
    /// Exact non-craftable lock reason when `corrupted` is true:
    /// `"SANCTIFIED"`, `"CORRUPTED"`, `"MIRRORED"`, `"UNIDENTIFIED"`, `"UNIQUE"`, or `"UNMODIFIABLE"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
    pub fractured_item: bool,
    #[serde(default)]
    pub rune_es_inc: i32,
    #[serde(default)]
    pub rune_ev_inc: i32,
    #[serde(default)]
    pub rune_ar_inc: i32,
    #[serde(default)]
    pub rune_phys_inc: i32,
    #[serde(default)]
    pub weapon_phys_avg: f64,
    #[serde(default)]
    pub weapon_ele_avg: f64,
    #[serde(default)]
    pub weapon_chaos_avg: f64,
    #[serde(default)]
    pub weapon_aps: f64,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub implicits: Vec<String>,
    #[serde(default)]
    pub runes: Vec<String>,
    #[serde(default)]
    pub filled_rune_sockets: u8,
    #[serde(default)]
    pub filled_iron_rune_sockets: u8,
    /// True when the item has a Jewel Socket (`Sockets: ... J`) or a rune that
    /// destroys all Augment Sockets to create a Jewel Socket (`0` usable Iron Rune sockets).
    #[serde(default)]
    pub has_jewel_socket_rune: bool,
    /// Parsed hideout merchant buyout note `(amount, canonical_currency)` from `Note: ~b/o ...` / `Note: ~price ...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_buyout: Option<(f64, String)>,
    /// Remaining uses parsed from PoE2 1.0 Tablet implicits (`10 uses remaining` -> `Some(10)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses_remaining: Option<u8>,
    pub mods: Vec<ParsedMod>,
}

impl Default for ParsedItem {
    fn default() -> Self {
        Self {
            item_class: String::new(),
            slot_key: String::new(),
            rarity: "Rare".to_string(),
            name: String::new(),
            base_type: String::new(),
            ilvl: 82,
            quality: 0,
            energy_shield: 0,
            evasion: 0,
            armour: 0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            total_dps: 0.0,
            charm_slots: 0,
            sockets: 0,
            corrupted: false,
            lock_reason: None,
            fractured_item: false,
            rune_es_inc: 0,
            rune_ev_inc: 0,
            rune_ar_inc: 0,
            rune_phys_inc: 0,
            weapon_phys_avg: 0.0,
            weapon_ele_avg: 0.0,
            weapon_chaos_avg: 0.0,
            weapon_aps: 0.0,
            warnings: Vec::new(),
            implicits: Vec::new(),
            runes: Vec::new(),
            filled_rune_sockets: 0,
            filled_iron_rune_sockets: 0,
            has_jewel_socket_rune: false,
            note_buyout: None,
            uses_remaining: None,
            mods: Vec::new(),
        }
    }
}

/// Parse a PoE2 merchant / stash buyout note line such as:
/// - `Note: ~b/o 5 divine`
/// - `Note: ~price 80 chaos`
/// - `Note: ~b/o 200 exalted`
/// - `Note: ~b/o 1/2 divine`
///
/// Returns `Some((amount, canonical_currency))` where `canonical_currency` is one of
/// `"divine"`, `"chaos"`, `"exalted"`, `"annul"`, `"mirror"`, or the lowercased currency token.
pub fn parse_buyout_note(line: &str) -> Option<(f64, String)> {
    let trimmed = line.trim();
    let rest = trimmed
        .strip_prefix("Note:")
        .or_else(|| trimmed.strip_prefix("note:"))?
        .trim();
    let low = rest.to_ascii_lowercase();
    let after_tag = low
        .strip_prefix("~b/o")
        .or_else(|| low.strip_prefix("~price"))
        .or_else(|| low.strip_prefix("~exact"))?;
    let mut parts = after_tag.split_whitespace();
    let amt_tok = parts.next()?;
    let cur_tok = parts.next()?;
    let amount = if let Some((num_s, den_s)) = amt_tok.split_once('/') {
        let num: f64 = num_s.parse().ok()?;
        let den: f64 = den_s.parse().ok()?;
        if den.abs() < 1e-9 {
            return None;
        }
        num / den
    } else {
        amt_tok.parse::<f64>().ok()?
    };
    if !amount.is_finite() || amount <= 0.0 {
        return None;
    }
    let cur_clean = cur_tok.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
    let canon = match cur_clean {
        "divine" | "divines" | "div" | "d" => "divine",
        "chaos" | "c" => "chaos",
        "exalted" | "exalt" | "exalts" | "exa" | "ex" => "exalted",
        "annul" | "annulment" | "annuls" => "annul",
        "mirror" | "mirrors" | "mir" => "mirror",
        other if !other.is_empty() => other,
        _ => return None,
    };
    Some((amount, canon.to_string()))
}

/// Convert a parsed merchant buyout note `(amount, currency)` into Divine Orbs using live
/// `chaos_per_div` and `ex_per_div` rates (zero hardcoded currency rates).
pub fn buyout_note_to_div(
    amount: f64,
    currency: &str,
    chaos_per_div: f64,
    ex_per_div: f64,
) -> Option<f64> {
    if !amount.is_finite() || amount <= 0.0 {
        return None;
    }
    let div = match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "divines" | "div" | "d" => amount,
        "chaos" | "c" if chaos_per_div.is_finite() && chaos_per_div > 0.0 => amount / chaos_per_div,
        "exalted" | "exalt" | "exalts" | "exa" | "ex"
            if ex_per_div.is_finite() && ex_per_div > 0.0 =>
        {
            amount / ex_per_div
        }
        _ => return None,
    };
    if div.is_finite() && div > 0.0 {
        Some((div * 100.0).round() * 0.01)
    } else {
        None
    }
}

/// Compact display label for a merchant ask (e.g. `"5d"`, `"80c"`, `"200ex"`, `"1.5d"`).
pub fn format_buyout_compact(amount: f64, currency: &str, ask_div: f64) -> String {
    let fmt_amt = |v: f64| -> String {
        if (v - v.round()).abs() < 0.01 {
            format!("{}", v.round() as i64)
        } else {
            format!("{v:.1}")
        }
    };
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "divines" | "div" | "d" => format!("{}d", fmt_amt(amount)),
        "chaos" | "c" => format!("{}c", fmt_amt(amount)),
        "exalted" | "exalt" | "exalts" | "exa" | "ex" => format!("{}ex", fmt_amt(amount)),
        _ => format!("{ask_div:.1}d"),
    }
}

impl ParsedItem {
    pub fn prefixes(&self) -> Vec<&ParsedMod> {
        self.mods.iter().filter(|m| m.side == "prefix").collect()
    }

    pub fn suffixes(&self) -> Vec<&ParsedMod> {
        self.mods.iter().filter(|m| m.side == "suffix").collect()
    }

    /// Effective `(max_prefixes, max_suffixes)` affix caps for this parsed item:
    /// - `Unique` -> `(0, 0)` (Unique modifiers are not Rare/Magic prefix/suffix slots)
    /// - `Magic` -> `(mp.min(1), ms.min(1))` (1 Prefix + 1 Suffix cap in PoE2 1.0)
    /// - `Normal` / `Rare` -> slot max `(mp, ms)` honoring implicit overrides (e.g. Lament Amulet)
    pub fn max_prefix_suffix_caps(&self) -> (u8, u8) {
        if self.rarity.eq_ignore_ascii_case("unique") {
            return (0, 0);
        }
        let slot_id = slot_key_to_id(&self.slot_key);
        let (mp, ms) = implicit_max_ps(slot_id, &self.implicits);
        if self.rarity.eq_ignore_ascii_case("magic") {
            (mp.min(1), ms.min(1))
        } else {
            (mp, ms)
        }
    }
}

/// Return `true` when `slot_id` (e.g. `"P1"`) matches `target_slot_id` (single `"P1"` or
/// `'+'`-joined compound `"P0+P2"` / `"S1+S2"`).
pub fn slot_id_matches_target(target_slot_id: &str, slot_id: &str) -> bool {
    if target_slot_id.is_empty() || slot_id.is_empty() {
        return false;
    }
    target_slot_id
        .split('+')
        .any(|id| id.trim().eq_ignore_ascii_case(slot_id))
}

/// Convert internal 0-indexed slot IDs (`"P0..P2"`, `"S0..S2"`, or compound `"P0+P2"`) into
/// human-facing 1-indexed labels (`"P1..P3"`, `"S1..S3"`, `"P1 + P3"`).
/// Leaves non-indexed identifiers like `"RAND_P"` / `"RAND_S"` untouched.
pub fn format_target_slot_1based(target_slot_id: &str) -> String {
    let trimmed = target_slot_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = trimmed
        .split('+')
        .map(|part| {
            let p = part.trim();
            let mut chars = p.chars();
            if let (Some(side), Some(rest)) = (chars.next(), Some(chars.as_str()))
                && (side == 'P' || side == 'p' || side == 'S' || side == 's')
                && !rest.is_empty()
                && rest.chars().all(|c| c.is_ascii_digit())
                && let Ok(idx0) = rest.parse::<u8>()
            {
                return format!("{}{}", side.to_ascii_uppercase(), idx0.saturating_add(1));
            }
            p.to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();
    parts.join(" + ")
}

/// Visual display slot for one Prefix (`P0..P2`) or Suffix (`S0..S2`) in exact item order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualModSlot {
    pub id: String,
    pub side: String,
    pub slot_num: u8,
    pub empty: bool,
    pub text: String,
    pub full_text: String,
    pub tier: String,
    pub ilvl: u8,
    pub val: u16,
    pub status: String,
    pub keep: bool,
    pub fractured: bool,
    pub crafted: bool,
    pub desecrated: bool,
    pub veiled: bool,
}

/// Exact P1-P3 / S1-S3 visual mod slots matching the pasted item's display order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualSlots {
    pub prefixes: Vec<VisualModSlot>,
    pub suffixes: Vec<VisualModSlot>,
    pub max_p: u8,
    pub max_s: u8,
}

/// Visually annotated solver-ranked crafting move ready for GPUI / CLI rendering.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RankedMove {
    pub action: String,
    pub kind: String,
    pub short_name: String,
    pub badge: String,
    pub cost_d: f64,
    pub ev_d: f64,
    pub floor_ev_d: Option<f64>,
    pub gain_d: f64,
    pub exp_total_spend_d: Option<f64>,
    pub std_d: Option<f64>,
    pub target_slot_id: String,
    pub target_mod_text: String,
    pub target_mode: String,
    pub next_step_short: String,
    pub outcomes: Vec<ActionOutcome>,
    /// Top 2–3 dynamically ranked target mod families to pick for `UNVEIL_*` / `UNVEIL_FM`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unveil_picks: Vec<crate::solver::UnveilPickTarget>,
    /// Concise `<72`-char target pick banner (`"PICK: Flat ES (~31d) > %ES (~22d) · Reroll if miss"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unveil_pick_hint: Option<String>,
}

// ---------------------------------------------------------------------------
// Zero-regex numeric & range extraction helpers
// ---------------------------------------------------------------------------

fn is_dash(c: char) -> bool {
    matches!(c, '-' | '–' | '—')
}

/// Strip PoE2 inline bracketed keyword markup in-place:
/// - `[Keyword|Display Text]` -> `Display Text` (falls back to `Keyword` if right side is empty)
/// - `[Keyword]` -> `Keyword`
///
/// Unclosed `[`, empty `[]`, and cross-line `[` are left untouched.
pub(super) fn strip_poe2_markup_cow(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('[') {
        return std::borrow::Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'[' {
            let mut j = i + 1;
            let mut found_close = false;
            while j < n {
                match bytes[j] {
                    b']' => {
                        found_close = true;
                        break;
                    }
                    b'[' | b'\n' | b'\r' => break,
                    _ => j += 1,
                }
            }
            if found_close && j > i + 1 {
                let inner = &text[i + 1..j];
                if let Some((left, right)) = inner.split_once('|') {
                    if !right.is_empty() {
                        out.push_str(right);
                    } else {
                        out.push_str(left);
                    }
                } else {
                    out.push_str(inner);
                }
                i = j + 1;
                continue;
            }
            out.push('[');
            i += 1;
        } else {
            let start = i;
            i += 1;
            while i < n && bytes[i] != b'[' {
                i += 1;
            }
            out.push_str(&text[start..i]);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Strip PoE2 inline bracketed keyword markup (`[Keyword|Display Text]` -> `Display Text`,
/// `[Keyword]` -> `Keyword`).
pub fn strip_poe2_markup(text: &str) -> String {
    strip_poe2_markup_cow(text).into_owned()
}

/// True when a modifier line is `Mark of the Abyssal Lord` (from `Essence of the Abyss`),
/// which stamps `{ Crafted }` and CANNOT be fractured by a `Fracturing Orb` in PoE2 1.0.
pub fn is_mark_of_the_abyssal_lord(text: &str) -> bool {
    text.to_ascii_lowercase()
        .contains("mark of the abyssal lord")
}

/// True when `line` is a standalone PoE2 `"Unscalable Value"` annotation line.
fn is_unscalable_value_line(low: &str) -> bool {
    matches!(
        low.trim(),
        "unscalable value"
            | "— unscalable value"
            | "– unscalable value"
            | "- unscalable value"
            | "(unscalable value)"
    )
}

/// True when `line` is a standalone PoE2 unrevealed veil / Forgemark / Bloodmark placeholder line
/// (which must not be concatenated onto a preceding `{ ... }` modifier block).
fn is_standalone_veil_placeholder(line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with('{') {
        return false;
    }
    matches!(
        low.as_str(),
        "desecrated prefix"
            | "desecrated suffix"
            | "desecrated modifier"
            | "veiled prefix"
            | "veiled suffix"
            | "veiled modifier"
            | "unrevealed desecrated prefix"
            | "unrevealed desecrated suffix"
            | "forgemarked prefix"
            | "forgemarked suffix"
            | "forgemarked modifier"
    ) || low.contains("forgemarked ")
        || low.starts_with("bloodmarked")
}

/// True when `line` is a built-in non-explicit item granted skill property such as
/// `Grants Skill: Level 18 Shrapnel Trap`, `Grants Skill: Level 20 Skeletal Warriors`,
/// `Grants Skill: Level 18 Malice`, `Grants Skill: Level 18 Heart of Ice`,
/// `Grants Skill: Raise Shield`, or `Grants Skill: Parry`.
///
/// Explicit Bloodmark suffixes without a `Level N` prefix (e.g. `Grants Skill: Decompose`)
/// return `false` so they remain parsed as explicit modifiers.
pub(super) fn is_non_explicit_granted_skill(line: &str) -> bool {
    let cleaned = strip_poe2_markup_cow(line);
    let mut low = cleaned.trim().to_ascii_lowercase();
    loop {
        let mut trimmed = false;
        for tag in [
            "(implicit)",
            "(augmented)",
            "(enchant)",
            "(unscalable value)",
            "— unscalable value",
            "– unscalable value",
            "- unscalable value",
        ] {
            if let Some(rest) = low.strip_suffix(tag) {
                low = rest.trim().to_string();
                trimmed = true;
            }
        }
        if !trimmed {
            break;
        }
    }
    low.starts_with("grants skill: level ")
        || low == "grants skill: raise shield"
        || low == "grants skill: parry"
}

/// True when `next_line` is a wrapped sentence continuation of `prev_line` (joined with `" "`)
/// rather than a distinct secondary stat line of a multi-stat hybrid modifier (joined with `" + "`).
fn is_wrapped_continuation(prev_line: &str, next_line: &str) -> bool {
    let prev = prev_line.trim();
    let next = next_line.trim();
    if prev.is_empty() || next.is_empty() {
        return false;
    }
    // No standalone PoE2 stat line starts with a lowercase letter.
    if next.as_bytes()[0].is_ascii_lowercase() {
        return true;
    }
    // Trailing comma / semicolon / colon continues the clause onto the next line.
    if prev.ends_with(',') || prev.ends_with(';') || prev.ends_with(':') {
        return true;
    }
    // Incomplete trailing preposition / conjunction / article / modifier head / bare number
    // (e.g. `Grants Skill: Level 20` + `Skeletal Warriors`, or `Adds 10 to 20` + `Fire Damage`)
    // cannot end a complete stat line.
    if !next.starts_with('+') {
        let last_word = prev
            .split_whitespace()
            .last()
            .unwrap_or("")
            .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        if (!last_word.is_empty()
            && last_word.bytes().all(|b| b.is_ascii_digit())
            && next.as_bytes()[0].is_ascii_alphabetic())
            || matches!(
            last_word.as_str(),
            "to" | "of"
                | "with"
                | "as"
                | "in"
                | "on"
                | "for"
                | "from"
                | "by"
                | "at"
                | "into"
                | "onto"
                | "than"
                | "per"
                | "the"
                | "a"
                | "an"
                | "your"
                | "their"
                | "this"
                | "these"
                | "those"
                | "and"
                | "or"
                | "if"
                | "when"
                | "while"
                | "whenever"
                | "where"
                | "have"
                | "has"
                | "deal"
                | "deals"
                | "gain"
                | "gains"
                | "apply"
                | "applies"
                | "inflict"
                | "inflicts"
                | "reduced"
                | "increased"
                | "more"
                | "less"
                | "extra"
                | "additional"
                | "maximum"
                | "minimum"
                | "base"
                | "socketed"
                | "equipped"
                | "supported"
                | "all"
                | "non"
                | "also"
                | "cannot"
                | "be"
                | "are"
                | "is"
                | "was"
                | "were"
                | "being"
                | "equal"
                | "level"
        ) {
            return true;
        }
    }
    false
}

/// Join stat lines belonging to a single `{ ... Modifier }` block:
/// wrapped continuation lines join with `" "`, while distinct hybrid stat lines join with `" + "`.
fn join_stat_lines<S: AsRef<str>>(stat_lines: &[S]) -> String {
    if stat_lines.is_empty() {
        return String::new();
    }
    let mut out = stat_lines[0].as_ref().trim().to_string();
    for pair in stat_lines.windows(2) {
        let prev = pair[0].as_ref().trim();
        let next = pair[1].as_ref().trim();
        if next.is_empty() {
            continue;
        }
        if is_wrapped_continuation(prev, next) {
            out.push(' ');
            out.push_str(next);
        } else {
            out.push_str(" + ");
            out.push_str(next);
        }
    }
    out
}

/// Strip case-insensitive inline modifier status tags (`(fractured)`, `(desecrated)`, `(crafted)`,
/// `(verisium)`) from a modifier line and report which flags were present.
fn strip_inline_mod_tags(line: &str) -> (String, bool, bool, bool) {
    let mut s = line.trim().to_string();
    let mut fractured = false;
    let mut desecrated = false;
    let mut crafted = false;
    loop {
        let low = s.to_ascii_lowercase();
        let mut changed = false;
        for (tag, kind) in [
            ("(fractured)", 0u8),
            ("(desecrated)", 1u8),
            ("(crafted)", 2u8),
            ("(verisium)", 2u8),
        ] {
            if let Some(pos) = low.find(tag) {
                match kind {
                    0 => fractured = true,
                    1 => desecrated = true,
                    _ => crafted = true,
                }
                let mut next = String::with_capacity(s.len());
                next.push_str(s[..pos].trim_end());
                let after = s[pos + tag.len()..].trim_start();
                if !next.is_empty() && !after.is_empty() {
                    next.push(' ');
                }
                next.push_str(after);
                s = next;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    (s.trim().to_string(), fractured, desecrated, crafted)
}

/// Strip case-insensitive `(implicit)` tags from an implicit modifier line.
fn strip_implicit_tag(line: &str) -> String {
    let mut s = line.trim().to_string();
    loop {
        let low = s.to_ascii_lowercase();
        if let Some(pos) = low.find("(implicit)") {
            let mut next = String::with_capacity(s.len());
            next.push_str(s[..pos].trim_end());
            let after = s[pos + "(implicit)".len()..].trim_start();
            if !next.is_empty() && !after.is_empty() {
                next.push(' ');
            }
            next.push_str(after);
            s = next;
        } else {
            break;
        }
    }
    s.trim().to_string()
}

/// Strip parenthesized numeric ranges like `(80-95)` or `(48—60)` from a string.
pub fn strip_paren_ranges(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        if chars[i] == '(' {
            // Check if this is `(\s*[+-]?\d+(?:\.\d+)?\s*[-–—]\s*[+-]?\d+(?:\.\d+)?\s*)`
            let mut j = i + 1;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            if j < n && matches!(chars[j], '-' | '+') {
                j += 1;
            }
            let d1_start = j;
            while j < n && (chars[j].is_ascii_digit() || chars[j] == '.') {
                j += 1;
            }
            let has_d1 = j > d1_start && chars[d1_start..j].iter().any(|c| c.is_ascii_digit());
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            let has_dash = j < n && is_dash(chars[j]);
            if has_dash {
                j += 1;
            }
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            if j < n && matches!(chars[j], '-' | '+') {
                j += 1;
            }
            let d2_start = j;
            while j < n && (chars[j].is_ascii_digit() || chars[j] == '.') {
                j += 1;
            }
            let has_d2 = j > d2_start && chars[d2_start..j].iter().any(|c| c.is_ascii_digit());
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            if has_d1 && has_dash && has_d2 && j < n && chars[j] == ')' {
                i = j + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub fn extract_first_int(text: &str) -> i32 {
    let clean = strip_paren_ranges(text);
    let mut val: Option<i32> = None;
    for ch in clean.chars() {
        if ch.is_ascii_digit() {
            let d = (ch as u8 - b'0') as i32;
            val = Some(val.unwrap_or(0).saturating_mul(10).saturating_add(d));
        } else if val.is_some() {
            break;
        }
    }
    val.unwrap_or(0)
}

fn extract_first_f64(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut seen_dot = false;
            while i < n && (bytes[i].is_ascii_digit() || (!seen_dot && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    seen_dot = true;
                }
                i += 1;
            }
            if let Ok(v) = text[start..i].parse::<f64>() {
                return Some(v);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn extract_all_dash_pairs(text: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        if chars[i].is_ascii_digit() {
            let a_start = i;
            while i < n && chars[i].is_ascii_digit() {
                i += 1;
            }
            let a_str: String = chars[a_start..i].iter().collect();
            if i < n && is_dash(chars[i]) {
                let dash_i = i;
                i += 1;
                if i < n && chars[i].is_ascii_digit() {
                    let b_start = i;
                    while i < n && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    let b_str: String = chars[b_start..i].iter().collect();
                    if let (Ok(a), Ok(b)) = (a_str.parse::<f64>(), b_str.parse::<f64>()) {
                        out.push((a, b));
                        continue;
                    }
                }
                i = dash_i + 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

fn parse_num_or_range(chars: &[char], start: usize) -> Option<(f64, f64, usize)> {
    let n = chars.len();
    let mut i = start;
    let wrapped = i < n && chars[i] == '(';
    if wrapped {
        i += 1;
    }
    let a_start = i;
    while i < n && (chars[i].is_ascii_digit() || chars[i] == '.') {
        i += 1;
    }
    if i == a_start {
        return None;
    }
    let a: f64 = chars[a_start..i].iter().collect::<String>().parse().ok()?;
    let mut b = a;
    if i < n && is_dash(chars[i]) {
        i += 1;
        let b_start = i;
        while i < n && (chars[i].is_ascii_digit() || chars[i] == '.') {
            i += 1;
        }
        if i == b_start {
            return None;
        }
        b = chars[b_start..i].iter().collect::<String>().parse().ok()?;
    }
    if wrapped {
        if i < n && chars[i] == ')' {
            i += 1;
        } else {
            return None;
        }
    }
    Some((a, b, i))
}

/// Extract exact midpoint `f64` for `"Adds X to Y ..."` or `"deal X to Y added ..."` lines,
/// supporting plain (`Adds 117 to 182`), `poe2db` templates (`Adds (93—119) to (142—182)`),
/// and `Ctrl+Alt+C` inline tier ranges (`Adds 117(93-119) to 182(142-182)`).
pub fn extract_added_range_midpoint_f64(low: &str) -> Option<f64> {
    for (needle, require_added) in [("adds ", false), ("deal ", true)] {
        if let Some(pos) = low.find(needle) {
            let after = &low[pos + needle.len()..];
            if require_added && !after.contains(" added") {
                continue;
            }
            let rest: Vec<char> = after.chars().collect();
            let mut i = 0;
            while i < rest.len() && rest[i].is_whitespace() {
                i += 1;
            }
            let a_wrapped = i < rest.len() && rest[i] == '(';
            if let Some((a1, a2, mut j)) = parse_num_or_range(&rest, i) {
                if !a_wrapped
                    && j < rest.len()
                    && rest[j] == '('
                    && let Some((_, _, end_j)) = parse_num_or_range(&rest, j)
                {
                    j = end_j;
                }
                while j < rest.len() && rest[j].is_whitespace() {
                    j += 1;
                }
                if j + 3 <= rest.len()
                    && rest[j] == 't'
                    && rest[j + 1] == 'o'
                    && rest[j + 2].is_whitespace()
                {
                    j += 3;
                    while j < rest.len() && rest[j].is_whitespace() {
                        j += 1;
                    }
                    let b_wrapped = j < rest.len() && rest[j] == '(';
                    if let Some((b1, b2, mut k)) = parse_num_or_range(&rest, j) {
                        if !b_wrapped
                            && k < rest.len()
                            && rest[k] == '('
                            && let Some((_, _, end_k)) = parse_num_or_range(&rest, k)
                        {
                            k = end_k;
                        }
                        let _ = k;
                        return Some((0.25 * (a1 + a2 + b1 + b2)).max(0.0));
                    }
                }
            }
        }
    }
    None
}

/// Extract midpoint numeric roll from either a pasted tooltip line or a `poe2db` range template.
pub fn extract_midpoint_int(text: &str) -> u16 {
    let low = text.to_ascii_lowercase();
    // 1. Flat added damage: "Adds 20 to 40 ...", "Adds (20-30) to (40-55) ...", or "deal 26 to 42 added ..."
    if let Some(mid) = extract_added_range_midpoint_f64(&low) {
        return mid.round().max(0.0) as u16;
    }

    // 2. Pasted item with explicit roll + range: "+55(48-60)", "58(54-59)%", or "8.28(8-8.9)%"
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        if chars[i].is_ascii_digit()
            && (i == 0
                || (!chars[i - 1].is_ascii_digit()
                    && chars[i - 1] != '.'
                    && chars[i - 1] != '('))
        {
            let d_start = i;
            let mut seen_dot = false;
            while i < n
                && (chars[i].is_ascii_digit()
                    || (!seen_dot
                        && chars[i] == '.'
                        && i + 1 < n
                        && chars[i + 1].is_ascii_digit()))
            {
                if chars[i] == '.' {
                    seen_dot = true;
                }
                i += 1;
            }
            let mut j = i;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            if j < n
                && chars[j] == '('
                && let Some((_r1, _r2, end_j)) = parse_num_or_range(&chars, j)
                && end_j > j + 2
            {
                let inner: String = chars[j + 1..end_j - 1].iter().collect();
                if inner.chars().any(is_dash)
                    && let Ok(rolled) = chars[d_start..i].iter().collect::<String>().parse::<f64>()
                {
                    return rolled.round().max(0.0) as u16;
                }
            }
        } else {
            i += 1;
        }
    }

    // 3. poe2db range template: "+(48—60)" -> midpoint 54
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '('
            && let Some((r1, r2, end_j)) = parse_num_or_range(&chars, idx)
        {
            let inner: String = chars[idx + 1..end_j - 1].iter().collect();
            if inner.chars().any(is_dash) {
                return (0.5 * (r1 + r2)).round().max(0.0) as u16;
            }
        }
    }

    extract_first_int(text).max(0) as u16
}


// ---------------------------------------------------------------------------
// Ctrl+Alt+C and Ctrl+C Item Parser
// ---------------------------------------------------------------------------

const GOOD_SUFFIX_PATTERNS: &[&str] = &[
    "to fire resistance",
    "to cold resistance",
    "to lightning resistance",
    "to chaos resistance",
    "to all elemental resistances",
    "to intelligence",
    "to all attributes",
    "increased energy shield recharge rate",
    "increased critical hit chance",
    "critical damage bonus",
    "increased cast speed",
    "increased attack speed",
    "to level of all",
    "spirit reservation efficiency",
    "cannot be frozen",
    "immune to chill",
    "grants skill: decompose",
    "effect of socketed augment",
    "minions have",
    "offering skills have",
    "melee splash",
    "increased rarity of items",
    "charm slot",
    "additional physical damage reduction",
    "of armour also applies to",
    "to maximum block chance",
    "increased cooldown recovery rate",
    "to all maximum elemental resistances",
    "to all maximum resistances",
    "to maximum fire resistance",
    "to maximum cold resistance",
    "to maximum lightning resistance",
    "to maximum chaos resistance",
    "puppet master",
    "corrupted blood cannot be inflicted",
    "inflicts corrupted blood",
    "inflict corrupted blood",
    "increased trap throwing speed",
];

fn is_good_parsed_mod(side: &str, text: &str, tier: u8) -> bool {
    let low = text.to_ascii_lowercase();
    if side == "prefix" {
        if low.contains("35% increased movement speed")
            || low.contains("30% increased movement speed")
            || low.contains("to level of all")
            || low.contains("more spell damage")
            || (low.contains("to spirit") && !low.contains("increased"))
        {
            return true;
        }
        if (low.contains("to maximum energy shield")
            || low.contains("increased energy shield")
            || low.contains("to armour")
            || low.contains("increased armour")
            || low.contains("increased block chance")
            || low.contains("to maximum life")
            || low.contains("increased physical damage")
            || low.contains("minions have")
            || low.contains("minions deal")
            || low.contains("increased minion damage")
            || low.contains("increased rarity of items"))
            && !low.contains("recharge")
            && !low.contains("applies to")
        {
            return tier <= 3 || tier == 0;
        }
        return false;
    }
    for &pat in GOOD_SUFFIX_PATTERNS {
        if low.contains(pat) {
            if (pat.contains("resistance")
                || pat.contains("critical")
                || pat.contains("cast speed")
                || pat.contains("attack speed")
                || pat.contains("intelligence")
                || pat == "minions have"
                || pat == "offering skills have"
                || pat == "increased rarity of items")
                && tier >= 5
            {
                return false;
            }
            return true;
        }
    }
    false
}

/// Parse `{ [Fractured] [Desecrated] [Crafted] [Forgemarked] [Bloodmarked] [Veiled] Prefix|Suffix Modifier ["Name"] [(Tier: N)] [... — Q% Increased|Decreased] }`.
/// Returns `(fractured, desecrated, crafted, forgemarked, bloodmarked, veiled_hdr, side, name, tier, quality_inc_pct, quality_dec_pct)`.
type ModHeaderParsed = (bool, bool, bool, bool, bool, bool, String, String, u8, u8, u8);

fn parse_mod_header(line: &str) -> Option<ModHeaderParsed> {
    let s = line.trim();
    if !s.starts_with('{') {
        return None;
    }
    let mut rest = s[1..].trim_start();
    let mut fractured = false;
    let mut desecrated = false;
    let mut crafted = false;
    let mut forgemarked = false;
    let mut bloodmarked = false;
    let mut veiled_hdr = false;
    loop {
        let rest_low = rest.to_ascii_lowercase();
        if rest_low.starts_with("fractured ") {
            fractured = true;
            rest = rest["fractured".len()..].trim_start();
        } else if rest_low.starts_with("desecrated ") {
            desecrated = true;
            rest = rest["desecrated".len()..].trim_start();
        } else if rest_low.starts_with("crafted ") {
            crafted = true;
            rest = rest["crafted".len()..].trim_start();
        } else if rest_low.starts_with("master ") {
            crafted = true;
            rest = rest["master".len()..].trim_start();
        } else if rest_low.starts_with("verisium ") {
            crafted = true;
            rest = rest["verisium".len()..].trim_start();
        } else if rest_low.starts_with("forgemarked ") {
            forgemarked = true;
            rest = rest["forgemarked".len()..].trim_start();
        } else if rest_low.starts_with("bloodmarked ") {
            bloodmarked = true;
            rest = rest["bloodmarked".len()..].trim_start();
        } else if rest_low.starts_with("veiled ") {
            veiled_hdr = true;
            rest = rest["veiled".len()..].trim_start();
        } else if rest_low.starts_with("corrupted ") {
            rest = rest["corrupted".len()..].trim_start();
        } else if rest_low.starts_with("sanctified ") {
            rest = rest["sanctified".len()..].trim_start();
        } else if rest_low.starts_with("mutated ") {
            rest = rest["mutated".len()..].trim_start();
        } else {
            break;
        }
    }

    let rest_low2 = rest.to_ascii_lowercase();
    let side = if rest_low2.starts_with("prefix ") {
        rest = rest["prefix".len()..].trim_start();
        "prefix"
    } else if rest_low2.starts_with("suffix ") {
        rest = rest["suffix".len()..].trim_start();
        "suffix"
    } else if rest_low2.starts_with("unique ") {
        rest = rest["unique".len()..].trim_start();
        "unique"
    } else if crafted && rest_low2.starts_with("modifier") {
        // `{ Verisium Modifier ... }` / `{ Crafted Modifier ... }` without explicit Prefix/Suffix
        "unique"
    } else {
        return None;
    };

    let rest_low3 = rest.to_ascii_lowercase();
    if !rest_low3.starts_with("modifier") {
        return None;
    }
    let after_mod = &rest["modifier".len()..];
    if !after_mod.is_empty()
        && !after_mod.starts_with(|c: char| c.is_whitespace() || c == '}' || c == '(' || c == '"')
    {
        return None;
    }
    rest = after_mod.trim_start();
    let (name, after_name) = if let Some(stripped) = rest.strip_prefix('"') {
        let q_end = stripped.find('"')?;
        (stripped[..q_end].trim().to_string(), &stripped[q_end + 1..])
    } else {
        (String::new(), rest)
    };
    let mut tier: u8 = 0;
    let after_low = after_name.to_ascii_lowercase();
    if let Some(tp) = after_low.find("(tier:") {
        let num_part = after_name[tp + 6..].trim_start();
        let digits: String = num_part
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(t) = digits.parse::<u8>() {
            tier = t;
        }
    }
    let mut quality_inc_pct: u8 = 0;
    let mut quality_dec_pct: u8 = 0;
    if let Some(inc_pos) = after_low.rfind("% increased") {
        let before = after_name[..inc_pos].trim_end();
        let digits: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(q) = digits.parse::<u8>() {
            quality_inc_pct = q.min(100);
        }
    } else if let Some(dec_pos) = after_low.rfind("% decreased") {
        let before = after_name[..dec_pos].trim_end();
        let digits: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(q) = digits.parse::<u8>() {
            quality_dec_pct = q.min(100);
        }
    }
    Some((
        fractured,
        desecrated,
        crafted,
        forgemarked,
        bloodmarked,
        veiled_hdr,
        side.to_string(),
        name,
        tier,
        quality_inc_pct,
        quality_dec_pct,
    ))
}

pub fn infer_plain_mod_side(low: &str, slot_key: &str) -> &'static str {
    // P0-2: Explicit veil side words ("Desecrated Suffix", "Undying Hide Forgemarked Suffix", etc.)
    // MUST be checked first before defaulting to prefix.
    if low.contains("suffix") {
        return "suffix";
    }
    if low.contains("prefix") {
        return "prefix";
    }
    if low.contains("to level of all") {
        if matches!(slot_key, "Wand" | "Staff" | "Sceptre" | "Focus") {
            return "prefix";
        }
        return "suffix";
    }
    if slot_key == "Ring"
        && (low.contains("increased area of effect")
            || low.contains("increased skill speed")
            || low.contains("skill effect duration"))
    {
        return "suffix";
    }
    if slot_key == "Quiver"
        && (low.contains("chance to pierce") || matches_quiver_additional_proj(low))
    {
        return "suffix";
    }
    if matches!(
        slot_key,
        "Focus" | "Tower Shield" | "Crest Shield" | "Targe" | "Buckler"
    ) && low.contains("maximum number of summoned totems")
        && !low.contains("which cast")
        && !low.contains("which use")
    {
        return "suffix";
    }
    if contains_any(
        low,
        &[
            "bloodmarked",
            "resistance",
            "additional physical damage reduction",
            "of armour also applies to",
            "to maximum block chance",
            "increased cooldown recovery rate",
            "to intelligence",
            "to strength",
            "to dexterity",
            "to all attributes",
            "attack speed",
            "cast speed",
            "critical hit chance",
            "critical strike chance",
            "critical damage bonus",
            "critical spell damage bonus",
            "critical strike multiplier",
            "life regeneration",
            "mana regeneration",
            "energy shield recharge",
            "leech",
            "on kill",
            "per enemy killed",
            "rarity of items",
            "stun threshold",
            "reduced attribute requirements",
            "reduced ignite duration",
            "reduced chill duration",
            "reduced shock duration",
            "reduced freeze duration",
            "reduced poison duration",
            "reduced bleed duration",
            "reduced slow potency",
            "effect of socketed augment",
            "charm slot",
            "cannot be frozen",
            "immune to chill",
            "corrupted blood",
            "reservation efficiency",
            "light radius",
            "deflection rating",
            "puppet master",
            "rage per second",
            "trap throwing speed",
            "grants skill:",
        ],
    ) {
        "suffix"
    } else {
        "prefix"
    }
}

fn is_plain_header_or_meta_line(ln: &str) -> bool {
    let low = ln.to_ascii_lowercase();
    ln.starts_with("Item Class:")
        || ln.starts_with("Rarity:")
        || ln.starts_with("Item Level:")
        || ln.starts_with("Quality:")
        || ln.starts_with("Quality (")
        || ln.starts_with("Energy Shield:")
        || ln.starts_with("Evasion Rating:")
        || ln.starts_with("Armour:")
        || ln.starts_with("Physical Damage:")
        || ln.starts_with("Elemental Damage:")
        || ln.starts_with("Fire Damage:")
        || ln.starts_with("Cold Damage:")
        || ln.starts_with("Lightning Damage:")
        || ln.starts_with("Chaos Damage:")
        || ln.starts_with("Critical Hit Chance:")
        || ln.starts_with("Attacks per Second:")
        || ln.starts_with("Charm Slots:")
        || ln.starts_with("Sockets:")
        || ln.starts_with("Requirements:")
        || low.starts_with("requires:")
        || low.starts_with("requires level")
        || low.starts_with("bonded:")
        || ln.starts_with("Level:")
        || ln.starts_with("Str:")
        || ln.starts_with("Dex:")
        || ln.starts_with("Int:")
        || ln.starts_with("Spirit:")
        || ln.starts_with("Block chance:")
        || ln.starts_with("Note:")
        || ln.starts_with("Radius:")
        || ln.starts_with("Limited to:")
        || low.starts_with("only affects passives")
        || ln.starts_with("Place into")
        || ln.starts_with("Right click")
        || low.starts_with("can be used in a ")
        || low.contains("uses remaining")
        || low.contains("use remaining")
        || low.starts_with("adds ") && low.ends_with(" to a map")
        || low == "empowers the map boss of a map"
        || ln == "Corrupted"
        || ln == "Sanctified"
        || ln == "Fractured Item"
        || ln == "Forgemarked"
        || ln == "Unidentified"
        || ln == "Mirrored"
        || ln == "Split"
        || ln == "Unmodifiable"
        || is_unscalable_value_line(&low)
        || low.contains("(implicit)")
        || low.contains("(enchant)")
        || low.contains("(rune)")
        || is_non_explicit_granted_skill(ln)
}

fn is_dual_side_plain_mod(low: &str) -> bool {
    if contains_any(
        low,
        &[
            "resistance",
            "life regeneration",
            "mana regeneration",
            "energy shield recharge",
            "attack speed",
            "cast speed",
            "critical",
            "effect of socketed augment",
        ],
    ) {
        return false;
    }
    contains_any(
        low,
        &[
            "rarity of items",
            "maximum life",
            "maximum mana",
            "energy shield",
            "to intelligence",
            "to strength",
            "to dexterity",
            "to all attributes",
            "stun threshold",
            "light radius",
            "accuracy",
            "to level of all",
        ],
    )
}

fn is_plain_hybrid_pair(slot_id: u8, a: &str, b: &str) -> bool {
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    let pair = |p1: fn(&str) -> bool, p2: fn(&str) -> bool| (p1(&al) && p2(&bl)) || (p1(&bl) && p2(&al));

    let is_pct_def = |s: &str| {
        s.contains("% increased energy shield")
            || s.contains("% increased evasion")
            || s.contains("% increased armour")
    };
    let is_life_mana_stun = |s: &str| {
        s.contains("to maximum life")
            || s.contains("to maximum mana")
            || s.contains("to stun threshold")
    };
    let is_pct_phys = |s: &str| s.contains("% increased physical damage");
    let is_red_as = |s: &str| s.contains("reduced attack speed");
    let is_inc_as = |s: &str| s.contains("% increased attack speed") && !s.contains("companion");
    let is_comp_as = |s: &str| s.contains("companion") && s.contains("attack speed");
    let is_acc = |s: &str| s.contains("to accuracy rating");
    let is_light_rad = |s: &str| s.contains("light radius");
    let is_more_spell = |s: &str| s.contains("% more spell damage");
    let is_pct_spirit = |s: &str| s.contains("% increased spirit") && !s.contains("reservation");
    let is_flat_mana = |s: &str| s.contains("to maximum mana");
    let is_flat_life = |s: &str| s.contains("to maximum life");
    let is_stun = |s: &str| s.contains("to stun threshold");
    let is_body_flat_def_hyb = |s: &str| {
        (s.contains("to maximum energy shield") && !s.contains("increased") && extract_midpoint_int(s) <= 32)
            || (s.contains("to evasion rating") && !s.contains("increased") && extract_midpoint_int(s) <= 95)
            || (s.contains("to armour") && !s.contains("increased") && extract_midpoint_int(s) <= 100)
    };
    let is_pct_def_hyb = |s: &str| {
        (s.contains("% increased energy shield")
            || s.contains("% increased evasion")
            || s.contains("% increased armour"))
            && extract_midpoint_int(s) <= 45
    };
    let is_mana_regen = |s: &str| s.contains("increased mana regeneration rate");

    pair(is_pct_def, is_life_mana_stun)
        || (slot_id == SLOT_BODY && pair(is_pct_def_hyb, is_body_flat_def_hyb))
        || pair(is_pct_phys, is_acc)
        || pair(is_pct_phys, is_red_as)
        || pair(is_inc_as, is_comp_as)
        || pair(is_acc, is_light_rad)
        || pair(is_mana_regen, is_light_rad)
        || pair(is_more_spell, is_flat_mana)
        || pair(is_pct_spirit, is_flat_mana)
        || pair(is_flat_life, is_stun)
        || (al.contains("to armour") && (bl.contains("to maximum energy shield") || bl.contains("to evasion rating")))
        || (bl.contains("to armour") && (al.contains("to maximum energy shield") || al.contains("to evasion rating")))
        || (al.contains("to evasion rating") && bl.contains("to maximum energy shield"))
        || (bl.contains("to evasion rating") && al.contains("to maximum energy shield"))
}

/// True when two adjacent lines are an unambiguous 2-line hybrid even without `poe2db` loaded
/// (never falsely merging standalone T1 Flat ES + T1 %ES or standalone T1 %ES + T1 Life).
fn is_unambiguous_adjacent_hybrid(slot_id: u8, a: &str, b: &str) -> bool {
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    let pair = |p1: fn(&str) -> bool, p2: fn(&str) -> bool| (p1(&al) && p2(&bl)) || (p1(&bl) && p2(&al));

    let is_pct_def_low = |s: &str| {
        (s.contains("% increased energy shield")
            || s.contains("% increased evasion")
            || s.contains("% increased armour"))
            && extract_midpoint_int(s) <= 45
    };
    let is_flat_es_low = |s: &str| {
        s.contains("to maximum energy shield") && !s.contains("increased") && extract_midpoint_int(s) <= 32
    };
    let is_stun = |s: &str| s.contains("to stun threshold");
    let is_pct_phys = |s: &str| s.contains("% increased physical damage");
    let is_red_as = |s: &str| s.contains("reduced attack speed");
    let is_inc_as = |s: &str| s.contains("% increased attack speed") && !s.contains("companion");
    let is_comp_as = |s: &str| s.contains("companion") && s.contains("attack speed");
    let is_acc = |s: &str| s.contains("to accuracy rating");
    let is_light_rad = |s: &str| s.contains("light radius");
    let is_mana_regen = |s: &str| s.contains("increased mana regeneration rate");
    let is_more_spell = |s: &str| s.contains("% more spell damage");
    let is_pct_spirit = |s: &str| s.contains("% increased spirit") && !s.contains("reservation");
    let is_flat_mana = |s: &str| s.contains("to maximum mana");

    pair(is_pct_def_low, is_stun)
        || (slot_id == SLOT_BODY && pair(is_pct_def_low, is_flat_es_low))
        || pair(is_pct_phys, is_red_as)
        || pair(is_inc_as, is_comp_as)
        || pair(is_acc, is_light_rad)
        || pair(is_mana_regen, is_light_rad)
        || pair(is_more_spell, is_flat_mana)
        || pair(is_pct_spirit, is_flat_mana)
        || (al.contains("to armour") && (bl.contains("to maximum energy shield") || bl.contains("to evasion rating")))
        || (bl.contains("to armour") && (al.contains("to maximum energy shield") || al.contains("to evasion rating")))
        || (al.contains("to evasion rating") && bl.contains("to maximum energy shield"))
        || (bl.contains("to evasion rating") && al.contains("to maximum energy shield"))
}

/// True when three adjacent Armour lines are an unambiguous PoE2 1.0 3-line
/// `BaseLocalDefencesAndDefencePercent` hybrid (`Flat Def A`, `Flat Def B`, `% increased Def A and Def B`)
/// within the true hybrid tier caps (`<= 52` flat AR/EV, `<= 15` flat ES, `<= 42%` inc) so standalone
/// `BaseLocalDefences` + `DefencesPercent` prefixes are never falsely merged when `poe2db` is absent.
fn is_unambiguous_adjacent_hybrid_triple(slot_id: u8, a: &str, b: &str, c: &str) -> bool {
    if slot_category(slot_id) != CAT_ARMOUR {
        return false;
    }
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    let cl = c.to_ascii_lowercase();
    if al.contains("increased") || bl.contains("increased") || !cl.contains("% increased ") {
        return false;
    }
    let va = extract_midpoint_int(a);
    let vb = extract_midpoint_int(b);
    let vc = extract_midpoint_int(c);
    if vc == 0 || vc > 42 {
        return false;
    }
    let is_ev_es = al.contains("to evasion rating")
        && bl.contains("to maximum energy shield")
        && cl.contains("increased evasion and energy shield")
        && va <= 50
        && vb <= 15;
    let is_ar_es = al.contains("to armour")
        && bl.contains("to maximum energy shield")
        && cl.contains("increased armour and energy shield")
        && va <= 52
        && vb <= 15;
    let is_ar_ev = al.contains("to armour")
        && bl.contains("to evasion rating")
        && cl.contains("increased armour and evasion")
        && va <= 52
        && vb <= 50;
    is_ev_es || is_ar_es || is_ar_ev
}

/// Extract the nearest signed integer delta preceding a modifier-cap phrase (e.g.
/// `"-1"`, `"-2"`, `"+1"`, `"-1(-2--1)"`) within the same clause.
fn extract_signed_cap_delta(before_keyword: &str) -> Option<i32> {
    let segment = before_keyword
        .rsplit([',', ';', '\n'])
        .next()
        .unwrap_or(before_keyword);
    for tok in segment.split_whitespace().rev() {
        let head = tok.split('(').next().unwrap_or(tok).trim_matches(|c: char| {
            !c.is_ascii_digit() && c != '+' && c != '-'
        });
        if let Ok(v) = head.parse::<i32>()
            && v != 0
        {
            return Some(v);
        }
    }
    None
}

/// Compute effective `(max_p, max_s)` honoring implicit cap modifiers (e.g. `-1 Prefix Modifier
/// allowed`, `-2 Prefix Modifiers allowed`, `+1 Suffix Modifier allowed`).
fn implicit_max_ps(slot_id: u8, implicits: &[String]) -> (u8, u8) {
    let (def_max_p, def_max_s) = slot_max_ps(slot_id);
    let mut eff_max_p = def_max_p as i32;
    let mut eff_max_s = def_max_s as i32;
    for imp in implicits {
        let low = imp.to_ascii_lowercase();
        for pat in ["prefix modifiers allowed", "prefix modifier allowed"] {
            if let Some(pos) = low.find(pat) {
                if let Some(delta) = extract_signed_cap_delta(&low[..pos]) {
                    eff_max_p += delta;
                }
                break;
            }
        }
        for pat in ["suffix modifiers allowed", "suffix modifier allowed"] {
            if let Some(pos) = low.find(pat) {
                if let Some(delta) = extract_signed_cap_delta(&low[..pos]) {
                    eff_max_s += delta;
                }
                break;
            }
        }
    }
    (eff_max_p.clamp(1, 6) as u8, eff_max_s.clamp(1, 6) as u8)
}

/// Rank which half of a merged 2-line hybrid mod carries the primary value so `extract_midpoint_int`
/// always reads the primary stat first (lower rank = placed first).
fn hybrid_primary_rank(s: &str) -> u8 {
    let low = s.to_ascii_lowercase();
    if low.contains("% increased energy shield")
        || low.contains("% increased evasion")
        || low.contains("% increased armour")
        || low.contains("% increased physical damage")
        || low.contains("% more spell damage")
        || (low.contains("% increased spirit") && !low.contains("reservation"))
        || (low.contains("% increased attack speed") && !low.contains("companion"))
    {
        return 0;
    }
    if low.contains("to maximum life") || low.contains("to accuracy rating") {
        return 1;
    }
    if low.contains("to maximum mana") {
        return 2;
    }
    3
}

fn merge_plain_hybrid_mods(it: &mut ParsedItem, raw_header: &str, pdb: &Poe2Db) {
    let slot_id = slot_key_to_id(&it.slot_key);
    let (max_p, max_s) = implicit_max_ps(slot_id, &it.implicits);
    let target_cap = if it.rarity.eq_ignore_ascii_case("magic") {
        let stripped = crate::base_items::strip_base_prefixes(raw_header);
        let hdr_low = stripped.to_ascii_lowercase();
        let bt_low = it.base_type.to_ascii_lowercase();
        let (before_base, after_base) = if !bt_low.is_empty()
            && let Some(pos) = hdr_low.find(&bt_low)
        {
            (stripped[..pos].trim(), stripped[pos + bt_low.len()..].trim())
        } else {
            ("", "")
        };
        let has_p = !before_base.is_empty();
        let has_s = after_base.to_ascii_lowercase().starts_with("of ");
        if has_p && has_s {
            2usize
        } else if has_p || has_s {
            1usize
        } else {
            2usize
        }
    } else if it.rarity.eq_ignore_ascii_case("rare") {
        (max_p + max_s) as usize
    } else {
        return;
    };

    let merge_pair =
        |it: &mut ParsedItem, i: usize, j: usize, force_side: Option<&str>, mark_crafted: bool| {
            let b = it.mods.remove(j);
            let a = &mut it.mods[i];
            if hybrid_primary_rank(&b.text) < hybrid_primary_rank(&a.text) {
                a.text = format!("{} + {}", b.text, a.text);
            } else {
                a.text = format!("{} + {}", a.text, b.text);
            }
            a.fractured |= b.fractured;
            a.desecrated |= b.desecrated;
            a.crafted |= b.crafted || mark_crafted;
            if let Some(fs) = force_side {
                a.side = fs.to_string();
            } else if a.side != "prefix" && b.side == "prefix" {
                a.side = "prefix".to_string();
            }
            let (fam, ilvl, tier) =
                pdb.lookup_mod_meta_with_tier(&it.slot_key, &a.side, "", &a.text, a.desecrated);
            if !fam.is_empty() {
                a.family = fam;
                a.ilvl = ilvl;
                if tier > 0 {
                    a.tier = tier;
                }
            }
            a.is_good = a.is_good || b.is_good || is_good_parsed_mod(&a.side, &a.text, a.tier);
        };

    let merge_triple = |it: &mut ParsedItem, i: usize, force_side: Option<&str>| {
        let c = it.mods.remove(i + 2);
        let b = it.mods.remove(i + 1);
        let a = &mut it.mods[i];
        a.text = format!("{} + {} + {}", a.text, b.text, c.text);
        a.fractured |= b.fractured | c.fractured;
        a.desecrated |= b.desecrated | c.desecrated;
        a.crafted |= b.crafted | c.crafted;
        if let Some(fs) = force_side {
            a.side = fs.to_string();
        } else {
            a.side = "prefix".to_string();
        }
        let (fam, ilvl, tier) =
            pdb.lookup_mod_meta_with_tier(&it.slot_key, &a.side, "", &a.text, a.desecrated);
        if !fam.is_empty() {
            a.family = fam;
            a.ilvl = ilvl;
            if tier > 0 {
                a.tier = tier;
            }
        }
        a.is_good = a.is_good || b.is_good || c.is_good || is_good_parsed_mod(&a.side, &a.text, a.tier);
    };

    // Pass 0 (3-line adjacent hybrid triples): MUST run BEFORE 2-line pair merging so
    // `BaseLocalDefencesAndDefencePercent` (`+Flat A`, `+Flat B`, `% increased A and B` on dual-defence
    // Body Armour) collapses into 1 Prefix matching `Ctrl+Alt+C` instead of splitting into `2P`.
    loop {
        let mut found: Option<(usize, Option<&'static str>)> = None;
        for i in 0..it.mods.len().saturating_sub(2) {
            let ma = &it.mods[i];
            let mb = &it.mods[i + 1];
            let mc = &it.mods[i + 2];
            if ma.fractured != mb.fractured
                || ma.fractured != mc.fractured
                || ma.desecrated != mb.desecrated
                || ma.desecrated != mc.desecrated
                || ma.crafted != mb.crafted
                || ma.crafted != mc.crafted
            {
                continue;
            }
            if let Some((side, exact_fit)) =
                pdb.match_hybrid_triple_template(&it.slot_key, &ma.text, &mb.text, &mc.text)
                && exact_fit
            {
                found = Some((i, Some(side)));
                break;
            }
            if pdb.is_empty()
                && is_unambiguous_adjacent_hybrid_triple(slot_id, &ma.text, &mb.text, &mc.text)
            {
                found = Some((i, Some("prefix")));
                break;
            }
        }
        let Some((i, side_opt)) = found else {
            break;
        };
        merge_triple(it, i, side_opt);
    }

    // Pass 1 (P0-6): Merge verified adjacent hybrid pairs even on 3/4/5-mod Rares (`len <= target_cap`)!
    // Uses `poe2db` range-verified hybrid templates FIRST, plus unambiguous non-colliding pairs,
    // so standalone T1 Flat ES + T1 %ES are NEVER falsely merged while real hybrids ALWAYS merge.
    loop {
        let mut found: Option<(usize, usize, Option<&'static str>, bool)> = None;
        for i in 0..it.mods.len().saturating_sub(1) {
            let ma = &it.mods[i];
            let mb = &it.mods[i + 1];
            if ma.fractured != mb.fractured
                || ma.desecrated != mb.desecrated
                || ma.crafted != mb.crafted
            {
                continue;
            }
            if let Some((side, exact_fit, is_crafted)) =
                pdb.match_hybrid_pair_template_meta(&it.slot_key, &ma.text, &mb.text)
                && exact_fit
            {
                found = Some((i, i + 1, Some(side), is_crafted));
                break;
            }
            if is_unambiguous_adjacent_hybrid(slot_id, &ma.text, &mb.text) {
                found = Some((i, i + 1, None, false));
                break;
            }
        }
        let Some((i, j, side_opt, mark_crafted)) = found else {
            break;
        };
        merge_pair(it, i, j, side_opt, mark_crafted);
    }

    // Pass 2: Merge remaining hybrids whenever total mods or per-side count exceed item caps
    loop {
        let p_cnt = it.mods.iter().filter(|m| m.side == "prefix").count();
        let s_cnt = it.mods.iter().filter(|m| m.side == "suffix").count();
        let over_cap = it.mods.len() > target_cap
            || (it.rarity.eq_ignore_ascii_case("rare")
                && (p_cnt > max_p as usize || s_cnt > max_s as usize));
        if !over_cap {
            break;
        }
        let mut found: Option<(usize, usize, Option<&'static str>, bool)> = None;
        for i in 0..it.mods.len().saturating_sub(1) {
            if let Some((side, _, is_crafted)) = pdb.match_hybrid_pair_template_meta(
                &it.slot_key,
                &it.mods[i].text,
                &it.mods[i + 1].text,
            ) {
                found = Some((i, i + 1, Some(side), is_crafted));
                break;
            }
            if is_plain_hybrid_pair(slot_id, &it.mods[i].text, &it.mods[i + 1].text) {
                found = Some((i, i + 1, None, false));
                break;
            }
        }
        if found.is_none() {
            'outer: for i in 0..it.mods.len() {
                for j in (i + 1)..it.mods.len() {
                    if let Some((side, _, is_crafted)) = pdb.match_hybrid_pair_template_meta(
                        &it.slot_key,
                        &it.mods[i].text,
                        &it.mods[j].text,
                    ) {
                        found = Some((i, j, Some(side), is_crafted));
                        break 'outer;
                    }
                    if is_plain_hybrid_pair(slot_id, &it.mods[i].text, &it.mods[j].text) {
                        found = Some((i, j, None, false));
                        break 'outer;
                    }
                }
            }
        }
        // For 1-mod Magic items with multi-line single affixes (e.g. hybrid/compound mod), merge lines 0 & 1
        if found.is_none() && target_cap == 1 && it.mods.len() >= 2 {
            found = Some((0, 1, None, false));
        }
        let Some((i, j, side_opt, mark_crafted)) = found else {
            break;
        };
        merge_pair(it, i, j, side_opt, mark_crafted);
    }
}

/// Ensure plain `Ctrl+C` Rare items whose total modifier count is within `(max_p + max_s)`
/// never violate per-side slot caps (`p_cnt > max_p` or `s_cnt > max_s`) due to ambiguous or
/// non-canonical plain-text side inference (e.g. dual-side Rarity/Attribute mods or plain Jewels).
fn rebalance_plain_overflow_sides(it: &mut ParsedItem, pdb: &Poe2Db) {
    if !it.rarity.eq_ignore_ascii_case("rare") {
        return;
    }
    let slot_id = slot_key_to_id(&it.slot_key);
    let (max_p, max_s) = implicit_max_ps(slot_id, &it.implicits);
    if it.mods.len() > (max_p + max_s) as usize {
        return;
    }
    loop {
        let p_cnt = it.mods.iter().filter(|m| m.side == "prefix").count();
        let s_cnt = it.mods.iter().filter(|m| m.side == "suffix").count();
        let (from_side, to_side) = if s_cnt > max_s as usize && p_cnt < max_p as usize {
            ("suffix", "prefix")
        } else if p_cnt > max_p as usize && s_cnt < max_s as usize {
            ("prefix", "suffix")
        } else {
            break;
        };
        // Pick the best overflow candidate:
        // 1. First, any mod that is NOT recognized on `from_side` in `poe2db_1_0.json` (so real
        //    canonical mods like Amulet Rarity are never flipped before non-canonical lines).
        // 2. Next, Movement Speed on prefix-starved plain Jewels, then dual-side mods.
        let pick_idx = it
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| m.side == from_side)
            .max_by_key(|(idx, m)| {
                let low = m.text.to_ascii_lowercase();
                let in_from_db = !pdb
                    .lookup_mod_meta_with_tier(&it.slot_key, from_side, "", &m.text, m.desecrated)
                    .0
                    .is_empty();
                let db_inferred_side = pdb
                    .infer_mod_side_and_meta(&it.slot_key, &m.text, m.desecrated, m.crafted)
                    .map(|(s, _, _, _)| s);
                let in_to_db = !pdb
                    .lookup_mod_meta_with_tier(&it.slot_key, to_side, "", &m.text, m.desecrated)
                    .0
                    .is_empty();
                let pref = if !in_from_db && in_to_db {
                    6u8
                } else if !in_from_db {
                    5u8
                } else if db_inferred_side == Some(to_side)
                    || (to_side == "prefix" && low.contains("movement speed"))
                {
                    4u8
                } else if in_to_db {
                    3u8
                } else if pdb.is_empty() && is_dual_side_plain_mod(&low) {
                    2u8
                } else {
                    1u8
                };
                (pref, *idx)
            })
            .map(|(idx, _)| idx);
        let Some(idx) = pick_idx else {
            break;
        };
        let m = &mut it.mods[idx];
        m.side = to_side.to_string();
        let (fam, ilvl, tier) =
            pdb.lookup_mod_meta_with_tier(&it.slot_key, &m.side, "", &m.text, m.desecrated);
        if !fam.is_empty() {
            m.family = fam;
            if ilvl > 0 {
                m.ilvl = ilvl;
            }
            if tier > 0 {
                m.tier = tier;
            }
        }
    }
}

fn resolve_magic_plain_sides(it: &mut ParsedItem, raw_header: &str, pdb: &Poe2Db) {
    if !it.rarity.eq_ignore_ascii_case("magic") || it.mods.is_empty() {
        return;
    }
    let stripped = crate::base_items::strip_base_prefixes(raw_header);
    let hdr_low = stripped.to_ascii_lowercase();
    let bt_low = it.base_type.to_ascii_lowercase();
    let (before_base, after_base) = if !bt_low.is_empty()
        && let Some(pos) = hdr_low.find(&bt_low)
    {
        (
            stripped[..pos].trim(),
            stripped[pos + bt_low.len()..].trim(),
        )
    } else {
        ("", "")
    };
    let has_prefix_word = !before_base.is_empty();
    let has_suffix_word = after_base.to_ascii_lowercase().starts_with("of ");

    let refresh_mod = |m: &mut ParsedMod, slot_key: &str, new_side: &str| {
        m.side = new_side.to_string();
        let (fam, ilvl, tier) =
            pdb.lookup_mod_meta_with_tier(slot_key, &m.side, "", &m.text, m.desecrated);
        m.family = fam;
        m.ilvl = ilvl;
        if tier > 0 {
            m.tier = tier;
        }
        m.is_good = is_good_parsed_mod(&m.side, &m.text, m.tier);
    };

    if it.mods.len() == 1 {
        if has_prefix_word && !has_suffix_word && it.mods[0].side != "prefix" {
            let sk = it.slot_key.clone();
            refresh_mod(&mut it.mods[0], &sk, "prefix");
        } else if !has_prefix_word && has_suffix_word && it.mods[0].side != "suffix" {
            let sk = it.slot_key.clone();
            refresh_mod(&mut it.mods[0], &sk, "suffix");
        }
        return;
    }

    if it.mods.len() == 2 && it.mods[0].side == it.mods[1].side {
        let target_side = if it.mods[0].side == "suffix" {
            "prefix"
        } else {
            "suffix"
        };
        let name_hint = if target_side == "prefix" {
            before_base
        } else {
            after_base
        };
        let score = |idx: usize, m: &ParsedMod| -> i32 {
            let low = m.text.to_ascii_lowercase();
            let mut s = 0i32;
            if is_dual_side_plain_mod(&low) {
                s += 4;
            }
            if !pdb.lookup_mod_meta(&it.slot_key, target_side, "", &m.text).0.is_empty() {
                s += 2;
            }
            if !name_hint.is_empty()
                && !pdb
                    .lookup_mod_meta(&it.slot_key, target_side, name_hint, &m.text)
                    .0
                    .is_empty()
            {
                s += 2;
            }
            // Tie-breaker: PoE2 tooltips list prefixes before suffixes.
            if (target_side == "prefix" && idx == 0) || (target_side == "suffix" && idx == 1) {
                s += 1;
            }
            s
        };
        let s0 = score(0, &it.mods[0]);
        let s1 = score(1, &it.mods[1]);
        let flip_idx = if s0 >= s1 { 0 } else { 1 };
        let sk = it.slot_key.clone();
        refresh_mod(&mut it.mods[flip_idx], &sk, target_side);
    }
}

/// Parse a PoE2 `Ctrl+C` or `Ctrl+Alt+C` clipboard dump into a `ParsedItem`.
pub fn parse_poe2_item(text: &str, pdb: &Poe2Db) -> Result<ParsedItem, String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let cleaned_input = strip_poe2_markup_cow(text);
    let lines: Vec<&str> = cleaned_input.lines().map(str::trim).collect();
    let non_empty: Vec<&str> = lines.iter().copied().filter(|l| !l.is_empty()).collect();
    if non_empty.is_empty() {
        return Err("empty item text".to_string());
    }

    let mut it = ParsedItem::default();
    let mut phys_avg = 0.0f64;
    let mut ele_avg = 0.0f64;
    let mut chaos_avg = 0.0f64;
    let mut aps_val = 0.0f64;
    let mut saw_header = false;
    let mut saw_ilvl = false;
    let mut raw_magic_header = String::new();

    for (i, &ln) in non_empty.iter().enumerate() {
        if let Some(rest) = ln.strip_prefix("Item Class:") {
            saw_header = true;
            it.item_class = rest.trim().to_string();
            it.slot_key = slot_map_default(&it.item_class);
        } else if let Some(rest) = ln.strip_prefix("Rarity:") {
            saw_header = true;
            it.rarity = rest.trim().to_string();
            if it.rarity.eq_ignore_ascii_case("unique") {
                it.lock_reason = Some("UNIQUE".to_string());
            }
            if i + 1 < non_empty.len() && non_empty[i + 1] != "--------" {
                let two_line = (it.rarity.eq_ignore_ascii_case("rare")
                    || it.rarity.eq_ignore_ascii_case("unique"))
                    && i + 2 < non_empty.len()
                    && non_empty[i + 2] != "--------";
                if two_line {
                    it.name = non_empty[i + 1].to_string();
                    it.base_type = normalize_base_type(non_empty[i + 2], &it.rarity, &it.item_class);
                } else {
                    if it.rarity.eq_ignore_ascii_case("magic") {
                        raw_magic_header = non_empty[i + 1].to_string();
                    }
                    it.base_type = normalize_base_type(non_empty[i + 1], &it.rarity, &it.item_class);
                }
            }
        } else if let Some(rest) = ln.strip_prefix("Item Level:") {
            saw_header = true;
            saw_ilvl = true;
            if let Ok(v) = rest.trim().parse::<u8>() {
                it.ilvl = v;
            }
        } else if ln.starts_with("Quality:") || ln.starts_with("Quality (") {
            it.quality = extract_first_int(ln).clamp(0, 100) as u8;
        } else if ln.starts_with("Energy Shield:") {
            it.energy_shield = extract_first_int(ln).max(0);
        } else if ln.starts_with("Evasion Rating:") {
            it.evasion = extract_first_int(ln).max(0);
        } else if ln.starts_with("Armour:") {
            it.armour = extract_first_int(ln).max(0);
        } else if ln.starts_with("Physical Damage:") {
            if let Some(&(a, b)) = extract_all_dash_pairs(ln).first() {
                phys_avg = 0.5 * (a + b);
            }
        } else if ln.starts_with("Elemental Damage:")
            || ln.starts_with("Fire Damage:")
            || ln.starts_with("Cold Damage:")
            || ln.starts_with("Lightning Damage:")
        {
            ele_avg += extract_all_dash_pairs(ln)
                .into_iter()
                .map(|(a, b)| 0.5 * (a + b))
                .sum::<f64>();
        } else if ln.starts_with("Chaos Damage:") {
            if let Some(&(a, b)) = extract_all_dash_pairs(ln).first() {
                chaos_avg = 0.5 * (a + b);
            }
        } else if ln.starts_with("Attacks per Second:") {
            if let Some(v) = extract_first_f64(ln) {
                aps_val = v;
            }
        } else if ln.starts_with("Charm Slots:") {
            it.charm_slots = extract_first_int(ln).clamp(0, 10) as u8;
        } else if let Some(u) = extract_uses_remaining(ln) {
            it.uses_remaining = Some(u);
        } else if let Some(rest) = ln.strip_prefix("Sockets:") {
            if rest.chars().any(|c| c == 'J') {
                it.has_jewel_socket_rune = true;
            }
            it.sockets = rest
                .chars()
                .filter(|c| matches!(c, 'S' | 'R' | 'G' | 'B' | 'W'))
                .count()
                .min(6) as u8;
        } else if ln == "Corrupted"
            || ln == "Sanctified"
            || ln == "Mirrored"
            || ln == "Unidentified"
            || ln == "Unmodifiable"
        {
            it.corrupted = true;
            let reason = match ln {
                "Sanctified" => "SANCTIFIED",
                "Mirrored" => "MIRRORED",
                "Unidentified" => "UNIDENTIFIED",
                "Unmodifiable" => "UNMODIFIABLE",
                _ => "CORRUPTED",
            };
            if it.lock_reason.is_none() {
                it.lock_reason = Some(reason.to_string());
            }
        } else if ln == "Fractured Item" {
            it.fractured_item = true;
        } else if ln.starts_with("Note:") || ln.starts_with("note:") {
            if let Some(bo) = parse_buyout_note(ln) {
                it.note_buyout = Some(bo);
            }
        } else if ln.to_ascii_lowercase().contains("(rune)") {
            let low = ln.to_ascii_lowercase();
            if !low.starts_with("bonded:") {
                let clean = ln
                    .replace(" (rune)", "")
                    .replace("(rune)", "")
                    .trim()
                    .to_string();
                if !clean.is_empty() {
                    it.runes.push(clean);
                }
                if low.contains("destroys all augment sockets")
                    || low.contains("create a jewel socket")
                {
                    it.has_jewel_socket_rune = true;
                }
                if low.contains("increased")
                    && !contains_any(
                        &low,
                        &["recharge", "armour break", "from equipped", "applies to"],
                    )
                {
                    let v = extract_midpoint_int(ln) as i32;
                    if v > 0 {
                        if low.contains("energy shield") {
                            it.rune_es_inc += v;
                        }
                        if low.contains("evasion") {
                            it.rune_ev_inc += v;
                        }
                        if low.contains("armour") {
                            it.rune_ar_inc += v;
                        }
                        if low.contains("physical damage") {
                            it.rune_phys_inc += v;
                        }
                    }
                }
            }
        }
    }

    if !saw_header {
        return Err("input does not look like a PoE2 item (missing Item Class/Rarity)".to_string());
    }
    if !saw_ilvl {
        it.warnings.push("Missing Item Level header — defaulted to ilvl 82.".to_string());
    }

    it.weapon_phys_avg = phys_avg;
    it.weapon_ele_avg = ele_avg;
    it.weapon_chaos_avg = chaos_avg;
    it.weapon_aps = aps_val;
    if aps_val > 0.0 && (phys_avg > 0.0 || ele_avg > 0.0 || chaos_avg > 0.0) {
        it.phys_dps = (phys_avg * aps_val * 10.0).round() * 0.1;
        it.ele_dps = (ele_avg * aps_val * 10.0).round() * 0.1;
        it.total_dps = ((phys_avg + ele_avg + chaos_avg) * aps_val * 10.0).round() * 0.1;
    }

    if (it.item_class.is_empty() || it.item_class.eq_ignore_ascii_case("unknown"))
        && let Some(bi) = crate::base_items::lookup_base(&it.base_type)
        && !bi.item_class.is_empty()
    {
        it.item_class = bi.item_class.clone();
    }

    it.slot_key = resolve_slot_key(
        &it.item_class,
        &it.base_type,
        it.armour,
        it.evasion,
        it.energy_shield,
    );

    // Capture ALL implicit modifier lines across all 20 slots (plain Ctrl+C `(implicit)` AND
    // Ctrl+Alt+C `{ Implicit Modifier }` blocks) without consuming explicit P/S crafting slots
    // and without double-counting when both `{ Implicit Modifier }` and `(implicit)` appear.
    {
        let flush_implicit = |buf: &mut Vec<String>, it: &mut ParsedItem| {
            if buf.is_empty() {
                return;
            }
            let joined = join_stat_lines(buf);
            buf.clear();
            if joined.is_empty() {
                return;
            }
            let clean_low = joined.to_ascii_lowercase();
            if clean_low.contains("has ") && clean_low.contains("charm slot") {
                let v = extract_midpoint_int(&joined).min(10) as u8;
                if v > it.charm_slots {
                    it.charm_slots = v;
                }
            }
            if let Some(u) = extract_uses_remaining(&joined) {
                it.uses_remaining = Some(u);
            }
            it.implicits.push(joined);
        };
        let mut in_implicit = false;
        let mut imp_buf: Vec<String> = Vec::new();
        for &ln in &lines {
            if ln.starts_with("--------") || ln.is_empty() {
                flush_implicit(&mut imp_buf, &mut it);
                in_implicit = false;
                continue;
            }
            let low = ln.to_ascii_lowercase();
            if ln.starts_with('{') {
                flush_implicit(&mut imp_buf, &mut it);
                in_implicit =
                    low.contains("implicit modifier") || low.contains("corrupted implicit");
                continue;
            }
            if in_implicit {
                if is_unscalable_value_line(&low)
                    || matches!(
                        ln,
                        "Fractured Item"
                            | "Forgemarked"
                            | "Corrupted"
                            | "Sanctified"
                            | "Mirrored"
                            | "Unidentified"
                            | "Split"
                            | "Unmodifiable"
                    )
                    || ln.starts_with("Note:")
                    || ln.starts_with("note:")
                {
                    continue;
                }
                let clean = strip_implicit_tag(ln);
                if !clean.is_empty() {
                    imp_buf.push(clean);
                }
            } else if low.contains("(implicit)") {
                let clean = strip_implicit_tag(ln);
                if !clean.is_empty() {
                    if let Some(prev) = it.implicits.last_mut()
                        && is_wrapped_continuation(prev, &clean)
                    {
                        prev.push(' ');
                        prev.push_str(&clean);
                        let clean_low = prev.to_ascii_lowercase();
                        if clean_low.contains("has ") && clean_low.contains("charm slot") {
                            let v = extract_midpoint_int(prev).min(10) as u8;
                            if v > it.charm_slots {
                                it.charm_slots = v;
                            }
                        }
                    } else {
                        let clean_low = clean.to_ascii_lowercase();
                        if clean_low.contains("has ") && clean_low.contains("charm slot") {
                            let v = extract_midpoint_int(&clean).min(10) as u8;
                            if v > it.charm_slots {
                                it.charm_slots = v;
                            }
                        }
                        if let Some(u) = extract_uses_remaining(&clean) {
                            it.uses_remaining = Some(u);
                        }
                        it.implicits.push(clean);
                    }
                }
            }
        }
        flush_implicit(&mut imp_buf, &mut it);
    }

    // Parse Ctrl+Alt+C advanced modifier blocks
    let mut idx = 0usize;
    let has_advanced_headers = lines.iter().any(|l| parse_mod_header(l).is_some());
    let mut saw_advanced_headers = false;
    let mut seen_ilvl_adv = false;
    while idx < lines.len() {
        if lines[idx].starts_with("Item Level:") {
            seen_ilvl_adv = true;
            idx += 1;
            continue;
        }
        if let Some((
            mut fractured,
            mut desecrated,
            mut crafted,
            forgemarked,
            bloodmarked,
            veiled_hdr,
            mut side,
            name,
            mut tier,
            quality_inc_pct,
            quality_dec_pct,
        )) = parse_mod_header(lines[idx])
        {
            saw_advanced_headers = true;
            let mut stat_lines: Vec<String> = Vec::new();
            let mut j = idx + 1;
            while j < lines.len() {
                let nxt = lines[j];
                let nxt_low = nxt.to_ascii_lowercase();
                if nxt.is_empty()
                    || nxt.starts_with("--------")
                    || nxt.starts_with('{')
                    || nxt.starts_with("Note:")
                    || nxt.starts_with("note:")
                    || nxt_low.starts_with("bonded:")
                    || nxt_low.contains("(rune)")
                    || nxt_low.contains("(enchant)")
                    || nxt_low.contains("(implicit)")
                    || is_non_explicit_granted_skill(nxt)
                    || (!stat_lines.is_empty() && is_standalone_veil_placeholder(nxt))
                    || nxt == "Fractured Item"
                    || nxt == "Forgemarked"
                    || nxt == "Corrupted"
                    || nxt == "Sanctified"
                    || nxt == "Mirrored"
                    || nxt == "Unidentified"
                    || nxt == "Split"
                    || nxt == "Unmodifiable"
                {
                    break;
                }
                if is_unscalable_value_line(&nxt_low) {
                    j += 1;
                    continue;
                }
                let (clean_nxt, line_frac, line_desec, line_craft) = strip_inline_mod_tags(nxt);
                fractured |= line_frac;
                desecrated |= line_desec;
                crafted |= line_craft;
                if !clean_nxt.is_empty() {
                    stat_lines.push(clean_nxt);
                }
                j += 1;
            }
            let mut stat_txt = join_stat_lines(&stat_lines);
            if is_non_explicit_granted_skill(&stat_txt) {
                idx = j;
                continue;
            }
            if side == "unique" && !it.rarity.eq_ignore_ascii_case("unique") {
                let low_st = stat_txt.to_ascii_lowercase();
                side = infer_plain_mod_side(&low_st, &it.slot_key).to_string();
            }
            if stat_txt.is_empty() && name.is_empty() {
                let side_cap = if side == "prefix" { "Prefix" } else { "Suffix" };
                if bloodmarked {
                    stat_txt = format!("Bloodmarked {side_cap}");
                } else if forgemarked {
                    stat_txt = format!("Forgemarked {side_cap}");
                } else if desecrated {
                    stat_txt = format!("Desecrated {side_cap}");
                } else if veiled_hdr {
                    stat_txt = format!("Veiled {side_cap}");
                }
            } else if name.is_empty() && (forgemarked || bloodmarked || veiled_hdr) {
                let low_st = stat_txt.to_ascii_lowercase();
                let side_cap = if side == "prefix" { "Prefix" } else { "Suffix" };
                if bloodmarked && !low_st.contains("bloodmarked") {
                    stat_txt = format!("Bloodmarked {stat_txt}");
                } else if forgemarked
                    && !low_st.contains("forgemark")
                    && !low_st.contains("hide")
                    && !low_st.contains("gold")
                    && !low_st.contains("iron")
                    && !low_st.contains("bloodstone")
                {
                    stat_txt = format!("Forgemarked {side_cap} ({stat_txt})");
                } else if veiled_hdr
                    && !low_st.contains("veiled")
                    && !low_st.contains("desecrated")
                {
                    stat_txt = format!("Veiled {side_cap}");
                }
            }
            let stat_low = stat_txt.to_ascii_lowercase();
            if stat_low.starts_with("desecrated ") {
                desecrated = true;
            }
            if is_mark_of_the_abyssal_lord(&stat_txt) {
                crafted = true;
            }
            let (fam, mut ilvl, db_tier) =
                pdb.lookup_mod_meta_with_tier(&it.slot_key, &side, &name, &stat_txt, desecrated);
            if tier == 0 && db_tier > 0 {
                tier = db_tier;
            }
            if ilvl == 0 && desecrated {
                ilvl = 65;
            }
            let is_good = is_good_parsed_mod(&side, &stat_txt, tier);
            it.mods.push(ParsedMod {
                side,
                name,
                tier,
                text: stat_txt,
                fractured,
                desecrated,
                crafted,
                family: fam,
                ilvl,
                is_good,
                quality_inc_pct,
                quality_dec_pct,
            });
            idx = j;
        } else if seen_ilvl_adv && has_advanced_headers && is_standalone_veil_placeholder(lines[idx])
        {
            let raw_veil = lines[idx].trim();
            let low_v = raw_veil.to_ascii_lowercase();
            let side = if low_v.contains("suffix")
                || (low_v.contains("bloodmarked") && !low_v.contains("prefix"))
            {
                "suffix".to_string()
            } else {
                "prefix".to_string()
            };
            let desec = low_v.contains("desecrated");
            it.mods.push(ParsedMod {
                side,
                name: String::new(),
                tier: 0,
                text: raw_veil.to_string(),
                fractured: false,
                desecrated: desec,
                crafted: false,
                family: String::new(),
                ilvl: if desec { 65 } else { 0 },
                is_good: false,
                quality_inc_pct: 0,
                quality_dec_pct: 0,
            });
            idx += 1;
        } else {
            idx += 1;
        }
    }

    // Fallback for plain Ctrl+C pastes (no `{ Prefix/Suffix Modifier ... }` headers).
    // Normal items never have explicit Prefix/Suffix mods, so skip this fallback entirely for them.
    if !saw_advanced_headers && !it.rarity.eq_ignore_ascii_case("normal") {
        let is_unique = it.rarity.eq_ignore_ascii_case("unique");
        let mut after_ilvl = false;
        let mut past_ilvl_sep = false;
        let mut in_non_explicit_block = false;
        let mut last_skipped_line: Option<&str> = None;
        for &ln in &lines {
            if ln.starts_with("Item Level:") {
                after_ilvl = true;
                continue;
            }
            if !after_ilvl {
                continue;
            }
            if ln.starts_with("--------") {
                if is_unique && !it.mods.is_empty() {
                    // On plain Ctrl+C Unique items, sections after the explicit Unique mod block
                    // are flavour text / footer markers (already parsed in the first pass).
                    break;
                }
                past_ilvl_sep = true;
                in_non_explicit_block = false;
                last_skipped_line = None;
                continue;
            }
            if ln.starts_with('{') {
                let low_hdr = ln.to_ascii_lowercase();
                if low_hdr.contains("implicit modifier")
                    || low_hdr.contains("corrupted implicit")
                    || low_hdr.contains("enhancement")
                    || low_hdr.contains("enchant")
                    || low_hdr.contains("rune")
                    || low_hdr.contains("bonded")
                    || low_hdr.contains("granted skill")
                {
                    in_non_explicit_block = true;
                } else if low_hdr.contains("prefix")
                    || low_hdr.contains("suffix")
                    || low_hdr.contains("unique")
                    || low_hdr.contains("verisium")
                {
                    in_non_explicit_block = false;
                }
                last_skipped_line = None;
                continue;
            }
            if !past_ilvl_sep || in_non_explicit_block || ln.is_empty() {
                continue;
            }
            if is_plain_header_or_meta_line(ln) {
                last_skipped_line = Some(ln);
                continue;
            }
            if let Some(prev_skip) = last_skipped_line
                && is_wrapped_continuation(prev_skip, ln)
            {
                last_skipped_line = Some(ln);
                continue;
            }
            last_skipped_line = None;
            let (clean_txt, fractured, mut desecrated, mut crafted) = strip_inline_mod_tags(ln);
            if clean_txt.is_empty() || is_non_explicit_granted_skill(&clean_txt) {
                continue;
            }
            if clean_txt.to_ascii_lowercase().starts_with("desecrated ") {
                desecrated = true;
            }
            if is_mark_of_the_abyssal_lord(&clean_txt) {
                crafted = true;
            }
            // Join wrapped single-clause continuation lines onto the previous explicit modifier
            // instead of misparsing them as a bogus extra Prefix/Suffix slot.
            if let Some(prev_mod) = it.mods.last_mut()
                && is_wrapped_continuation(&prev_mod.text, &clean_txt)
            {
                prev_mod.text.push(' ');
                prev_mod.text.push_str(&clean_txt);
                prev_mod.fractured |= fractured;
                prev_mod.desecrated |= desecrated;
                prev_mod.crafted |= crafted;
                let comb_low = prev_mod.text.to_ascii_lowercase();
                let is_veil = comb_low.contains("suffix")
                    || comb_low.contains("prefix")
                    || comb_low.contains("bloodmarked")
                    || comb_low.contains("forgemark")
                    || comb_low.contains("veiled")
                    || comb_low.contains("unrevealed");
                let (side, fam, mut ilvl, tier) = if !is_veil
                    && let Some((s, f, il, tr)) = pdb.infer_mod_side_and_meta(
                        &it.slot_key,
                        &prev_mod.text,
                        prev_mod.desecrated,
                        prev_mod.crafted,
                    ) {
                    (s.to_string(), f, il, tr)
                } else {
                    let s = infer_plain_mod_side(&comb_low, &it.slot_key).to_string();
                    let (f, il, tr) = pdb.lookup_mod_meta_with_tier(
                        &it.slot_key,
                        &s,
                        "",
                        &prev_mod.text,
                        prev_mod.desecrated,
                    );
                    (s, f, il, tr)
                };
                if ilvl == 0 && prev_mod.desecrated {
                    ilvl = 65;
                }
                prev_mod.side = side;
                prev_mod.family = fam;
                prev_mod.ilvl = ilvl;
                prev_mod.tier = tier;
                prev_mod.is_good = is_good_parsed_mod(&prev_mod.side, &prev_mod.text, prev_mod.tier);
                continue;
            }
            let clean_low = clean_txt.to_ascii_lowercase();
            let is_explicit_veil_line = clean_low.contains("suffix")
                || clean_low.contains("prefix")
                || clean_low.contains("bloodmarked")
                || clean_low.contains("forgemark")
                || clean_low.contains("veiled")
                || clean_low.contains("unrevealed");
            if !is_unique
                && !is_explicit_veil_line
                && !crafted
                && !desecrated
                && pdb.is_exclusively_crafted_mod(&it.slot_key, &clean_txt)
            {
                crafted = true;
            }
            let (side, fam, mut ilvl, tier) = if is_unique {
                ("unique".to_string(), String::new(), 0u8, 0u8)
            } else if !is_explicit_veil_line
                && let Some((s, f, il, tr)) =
                    pdb.infer_mod_side_and_meta(&it.slot_key, &clean_txt, desecrated, crafted)
            {
                (s.to_string(), f, il, tr)
            } else {
                let s = infer_plain_mod_side(&clean_low, &it.slot_key).to_string();
                let (f, il, tr) =
                    pdb.lookup_mod_meta_with_tier(&it.slot_key, &s, "", &clean_txt, desecrated);
                (s, f, il, tr)
            };
            if ilvl == 0 && desecrated {
                ilvl = 65;
            }
            let is_good = is_good_parsed_mod(&side, &clean_txt, tier);
            it.mods.push(ParsedMod {
                side,
                name: String::new(),
                tier,
                text: clean_txt,
                fractured,
                desecrated,
                crafted,
                family: fam,
                ilvl,
                is_good,
                quality_inc_pct: 0,
                quality_dec_pct: 0,
            });
        }
        merge_plain_hybrid_mods(&mut it, &raw_magic_header, pdb);
        rebalance_plain_overflow_sides(&mut it, pdb);
        resolve_magic_plain_sides(&mut it, &raw_magic_header, pdb);
    }

    // P2-5: Warn explicitly if pasted item text contains > 6 explicit modifiers.
    if it.mods.len() > 6 {
        it.warnings.push(format!(
            "Parsed {} explicit modifiers (max 6 supported) — extra {} modifier(s) were ignored.",
            it.mods.len(),
            it.mods.len() - 6
        ));
    }

    // Count non-bonded filled rune sockets AND Iron-Rune-specific filled sockets (clamped to sockets)
    // for accurate finishing cost deduction (non-Iron runes like Resistance runes do NOT replace Iron Runes).
    let mut non_bonded_runes: u8 = 0;
    let mut iron_runes: u8 = 0;
    for r in &it.runes {
        let rl = r.trim_start().to_ascii_lowercase();
        if rl.starts_with("bonded:") {
            continue;
        }
        let is_iron_rune = rl.contains("increased")
            && (rl.contains("physical damage")
                || rl.contains("armour, evasion and energy shield")
                || rl.contains("energy shield")
                || rl.contains("evasion")
                || rl.contains("armour"));
        let cnt: u8 = if is_iron_rune {
            let v = extract_midpoint_int(r) as f64;
            if v >= 30.0 {
                ((v / 18.0).round() as u8).max(2)
            } else {
                1
            }
        } else {
            1
        };
        non_bonded_runes = non_bonded_runes.saturating_add(cnt);
        if is_iron_rune {
            iron_runes = iron_runes.saturating_add(cnt);
        }
    }
    it.filled_rune_sockets = non_bonded_runes.min(it.sockets);
    it.filled_iron_rune_sockets = iron_runes.min(it.sockets);

    Ok(it)
}

