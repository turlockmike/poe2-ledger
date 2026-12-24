//! Pure-Rust PoE2 `Ctrl+C` / `Ctrl+Alt+C` item parser, 54-slot resolver, `state_from_parsed`, and visual plan builder.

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

fn normalize_base_type(raw_bt: &str, rarity: &str, item_class: &str) -> String {
    let s = crate::base_items::strip_base_prefixes(raw_bt);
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
        if bt_low.contains("ruby") {
            return "Ruby Jewel".to_string();
        }
        if bt_low.contains("emerald") {
            return "Emerald Jewel".to_string();
        }
        return "Sapphire Jewel".to_string();
    }
    slot_map_default(ic)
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
    #[serde(default)]
    pub dynamic_mods: Vec<(u16, f32)>,
    /// Per-source dynamic mod entries `(mod_idx_or_neg1, feature_idx, val)` where `>= 0`
    /// identifies `self.mods[mod_idx]` and `-1` denotes an implicit modifier.
    #[serde(default)]
    pub dynamic_mod_entries: Vec<(i8, u16, f32)>,
    #[serde(default)]
    pub slot_n_features: u16,
    /// Parsed hideout merchant buyout note `(amount, canonical_currency)` from `Note: ~b/o ...` / `Note: ~price ...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_buyout: Option<(f64, String)>,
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
            dynamic_mods: Vec::new(),
            dynamic_mod_entries: Vec::new(),
            slot_n_features: crate::gbdt::N_BASE_FEATURES as u16,
            note_buyout: None,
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
// Universal 54-slot mod classifier (exact parity with craft_search.py)
// ---------------------------------------------------------------------------

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

fn is_spell_skills_line(low: &str) -> bool {
    contains_any(
        low,
        &[
            "to level of all spell skills",
            "to level of all fire spell skills",
            "to level of all cold spell skills",
            "to level of all lightning spell skills",
            "to level of all chaos spell skills",
            "to level of all physical spell skills",
        ],
    )
}

fn is_non_chaos_spell_skills_line(low: &str) -> bool {
    contains_any(
        low,
        &[
            "to level of all spell skills",
            "to level of all fire spell skills",
            "to level of all cold spell skills",
            "to level of all lightning spell skills",
            "to level of all physical spell skills",
        ],
    )
}

fn is_spell_ele_dmg_line(low: &str) -> bool {
    if low.contains("attack") {
        return false;
    }
    contains_any(
        low,
        &[
            "increased spell damage",
            "more spell damage",
            "increased fire damage",
            "more fire damage",
            "increased cold damage",
            "more cold damage",
            "increased lightning damage",
            "more lightning damage",
            "increased chaos damage",
            "more chaos damage",
            "increased elemental damage",
            "more elemental damage",
        ],
    )
}

fn is_bow_proj_minion_dmg_line(low: &str) -> bool {
    if low.contains("while on low life") || low.contains("when on low life") {
        return false;
    }
    if low.contains("allies in your presence deal") && low.contains("increased damage") {
        return true;
    }
    contains_any(
        low,
        &[
            "increased damage with bow",
            "increased projectile damage",
            "increased attack damage",
            "increased elemental damage with attacks",
            "increased grenade damage",
            "increased minion damage",
            "minions deal",
            "companions deal",
            "increased melee damage",
            "increased damage while shapeshifted",
            "increased damage with swords",
            "increased damage with spears",
            "increased damage with maces",
            "increased damage with axes",
            "increased damage with daggers",
            "increased damage with claws",
            "increased damage with crossbows",
            "increased damage with quarterstaves",
            "increased damage with hits against rare",
        ],
    )
}

fn is_minion_util_line(low: &str) -> bool {
    low.contains("minions have ")
        && low.contains("increased ")
        && contains_any(
            low,
            &[
                "maximum life",
                "area of effect",
                "immobilisation buildup",
                "movement speed",
            ],
        )
}

fn skip_req_ws(s: &str) -> Option<&str> {
    let trimmed = s.trim_start();
    if trimmed.len() < s.len() {
        Some(trimmed)
    } else {
        None
    }
}

fn parse_leading_uint(s: &str) -> Option<(u32, &str)> {
    let end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if end == 0 {
        return None;
    }
    let n = s[..end].parse::<u32>().ok()?;
    Some((n, &s[end..]))
}

fn parse_trailing_uint(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    let mut i = b.len();
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == b.len() {
        return None;
    }
    s[i..].parse::<u32>().ok()
}

/// Exact zero-regex mirror of `eval_model.py` Quiver Projectile/Arrow Speed regex:
/// `(\d+)%\s+increased\s+(?:projectile|arrow)\s+speed` (plus `poe2db` range templates via `fallback_val`).
fn parse_quiver_proj_arrow_speed(low: &str, fallback_val: u16) -> Option<f64> {
    let clean = strip_paren_ranges(low);
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find('%') {
        let pct = search_from + rel;
        let before = &clean[..pct];
        let after = &clean[pct + 1..];
        if let Some(rest) = skip_req_ws(after)
            && let Some(rest) = rest.strip_prefix("increased")
            && let Some(rest) = skip_req_ws(rest)
            && let Some(rest) = rest
                .strip_prefix("projectile")
                .or_else(|| rest.strip_prefix("arrow"))
            && let Some(rest) = skip_req_ws(rest)
            && rest.starts_with("speed")
        {
            if let Some(v) = parse_trailing_uint(before) {
                return Some(v as f64);
            }
            if fallback_val > 0 && low.contains(")%") {
                return Some(fallback_val as f64);
            }
        }
        search_from = pct + 1;
    }
    None
}

/// Exact zero-regex mirror of `eval_model.py` Quiver Pierce regex:
/// `(?:\+?(\d+)%\s+(?:surpassing\s+)?chance\s+to\s+pierce|projectiles\s+pierce\s+(?:an|(\d+))\s+additional)`.
fn parse_quiver_pierce(low: &str, fallback_val: u16) -> Option<f64> {
    let clean = strip_paren_ranges(low);
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find('%') {
        let pct = search_from + rel;
        let before = &clean[..pct];
        let after = &clean[pct + 1..];
        if let Some(mut rest) = skip_req_ws(after) {
            if let Some(after_surp) = rest.strip_prefix("surpassing")
                && let Some(r2) = skip_req_ws(after_surp)
            {
                rest = r2;
            }
            if let Some(rest) = rest.strip_prefix("chance")
                && let Some(rest) = skip_req_ws(rest)
                && let Some(rest) = rest.strip_prefix("to")
                && let Some(rest) = skip_req_ws(rest)
                && rest.starts_with("pierce")
            {
                if let Some(v) = parse_trailing_uint(before) {
                    return Some(v as f64);
                }
                if fallback_val > 0 && low.contains(")%") {
                    return Some(fallback_val as f64);
                }
            }
        }
        search_from = pct + 1;
    }
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find("projectiles") {
        let pos = search_from + rel;
        let after = &clean[pos + "projectiles".len()..];
        if let Some(rest) = skip_req_ws(after)
            && let Some(rest) = rest.strip_prefix("pierce")
            && let Some(rest) = skip_req_ws(rest)
        {
            if let Some(r_an) = rest.strip_prefix("an")
                && let Some(r_ws) = skip_req_ws(r_an)
                && r_ws.starts_with("additional")
            {
                return Some(100.0);
            }
            if let Some((n, r_num)) = parse_leading_uint(rest)
                && let Some(r_ws) = skip_req_ws(r_num)
                && r_ws.starts_with("additional")
            {
                return Some(100.0 * (n as f64));
            }
        }
        search_from = pos + "projectiles".len();
    }
    None
}

/// Exact zero-regex mirror of `eval_model.py` Quiver Additional Arrow/Projectile regex:
/// `(?:bow\s+attacks\s+fire\s+(?:an|\d+)\s+additional\s+(?:arrow|projectile)|fire\s+(?:an|two|\d+)\s+additional\s+(?:arrow|projectile))`.
fn matches_quiver_additional_proj(low: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(rel) = low[search_from..].find("fire") {
        let pos = search_from + rel;
        let after = &low[pos + "fire".len()..];
        if let Some(rest) = skip_req_ws(after) {
            let after_cnt = if let Some(r) = rest.strip_prefix("an") {
                Some(r)
            } else if let Some(r) = rest.strip_prefix("two") {
                Some(r)
            } else {
                parse_leading_uint(rest).map(|(_, r)| r)
            };
            if let Some(r1) = after_cnt
                && let Some(r2) = skip_req_ws(r1)
                && let Some(r3) = r2.strip_prefix("additional")
                && let Some(r4) = skip_req_ws(r3)
                && (r4.starts_with("arrow") || r4.starts_with("projectile"))
            {
                return true;
            }
        }
        search_from = pos + "fire".len();
    }
    false
}

fn is_quiver_ulaman_proj_speed_bow_dmg(low: &str) -> bool {
    low.contains("increases and reductions to projectile speed also apply to damage with bows")
}

/// `(needle, exclude_minion, canonical_family, feature_idx)` shared by Shield classification & extra-line accumulation.
const SHIELD_PATTERNS: &[(&str, bool, &str, usize)] = &[
    ("additional physical damage reduction", true, "PhysPct", 19),
    ("of armour also applies to elemental damage", false, "SpellDmg", 18),
    ("increased block", false, "BowProjDmg", 21),
];

const JEWEL_PHYS_AILMENT_NEEDLES: &[&str] = &[
    "impale magnitude",
    "ailment magnitude",
    "bleed magnitude",
    "poison magnitude",
    "magnitude of ",
    "armour break",
    "global physical damage",
    "damaging ailments deal damage",
    "extract an additional impale",
];

const JEWEL_PHYS_AILMENT_GUARD: &[&str] = &[
    "impale",
    "ailment",
    "bleed",
    "poison",
    "armour break",
    "break ",
    "global physical",
];

/// `(needles, canonical_family, feature_idx)` shared by Jewel classification & extra-line accumulation.
const JEWEL_PATTERNS: &[(&[&str], &str, usize)] = &[
    (
        &[
            "curse magnitude",
            "curse duration",
            "area of effect of curses",
            "faster curse activation",
        ],
        "Good_ChaosRes",
        10,
    ),
    (
        &[
            "shock duration",
            "shock magnitude",
            "magnitude of shock",
            "chance to shock",
            "chance to ignite",
            "chance to inflict ailments",
            "ignite duration",
            "ignite magnitude",
            "flammability",
            "damage penetrates",
        ],
        "Good_Spirit",
        5,
    ),
    (
        &[
            "faster start of energy shield recharge",
            "increased energy shield recharge rate",
            "of maximum energy shield to your stun",
            "of maximum energy shield to your ailment",
            "taken recouped as",
            "taken from mana before life",
            "increased life regeneration rate",
        ],
        "FlatEV",
        1,
    ),
    (
        &[
            "increased projectile speed",
            "chance to pierce",
            "mark skills have",
        ],
        "ProjSkills",
        16,
    ),
    (
        &[
            "totem life",
            "totem damage",
            "totem placement speed",
            "totems have",
            "totems deal",
            "warcry",
            "presence area of effect",
            "from equipped shield",
            "banner skills have",
            "rage on melee hit",
        ],
        "FlatAR",
        2,
    ),
    (
        &[
            "increased block",
            "increased global defences",
            "increased global armour, evasion and energy shield",
        ],
        "BaseLocalDefences",
        0,
    ),
];

const MAX_SINGLE_ELE_RES_NEEDLES: &[&str] = &[
    "to maximum fire resistance",
    "to maximum cold resistance",
    "to maximum lightning resistance",
];

const SINGLE_ATTR_NEEDLES: &[&str] = &["to intelligence", "to strength", "to dexterity"];

const CRIT_MULTI_NEEDLES: &[&str] = &[
    "critical damage bonus",
    "critical spell damage bonus",
    "critical strike multiplier",
];

const INC_CRIT_CHANCE_NEEDLES: &[&str] = &[
    "increased critical hit chance",
    "increased critical strike chance",
];

fn is_jewel_generic_aoe(low: &str) -> bool {
    low.contains("increased area of effect")
        && !contains_any(low, &["curse", "presence", "warcry", "minion"])
}

fn is_jewel_phys_ailment_line(low: &str, include_inc_armour: bool) -> bool {
    (contains_any(low, JEWEL_PHYS_AILMENT_NEEDLES)
        || (include_inc_armour && low.contains("increased armour")))
        && contains_any(low, JEWEL_PHYS_AILMENT_GUARD)
}

fn mana_regen_mult(slot_id: u8) -> f64 {
    if matches!(slot_id, SLOT_WAND | SLOT_STAFF) {
        0.20
    } else if slot_id == SLOT_RING {
        0.35
    } else {
        1.0
    }
}

fn extract_skill_level_val(low: &str, fallback_val: u16) -> u16 {
    if let Some(pos) = low.find("to level of") {
        let prefix = &low[..pos];
        if let Some(plus_idx) = prefix.rfind('+') {
            let v = extract_midpoint_int(&prefix[plus_idx..]);
            if v > 0 {
                return v;
            }
        }
        let tail = prefix.trim_end();
        let start = tail
            .rfind(|c: char| !c.is_ascii_digit() && !matches!(c, '(' | ')' | '-' | '–' | '—' | '+'))
            .map_or(0, |i| i + 1);
        let v = extract_midpoint_int(&tail[start..]);
        if v > 0 {
            return v;
        }
    }
    fallback_val.max(1)
}

fn classify_skill_level_mod(low: &str, val: u16, slot_id: u8) -> Option<(&'static str, u16)> {
    let lvl = extract_skill_level_val(low, val);
    if low.contains("to level of all minion skills")
        || (low.contains("minion skills") && low.contains('+'))
    {
        return Some(("MinionSkills", lvl));
    }
    if is_spell_skills_line(low) {
        return Some(("SpellSkills", lvl));
    }
    if low.contains("to level of all projectile skills") {
        return Some(("ProjSkills", lvl));
    }
    if low.contains("to level of all attack skills") {
        let fam = if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW) {
            "ProjSkills"
        } else {
            "MeleeSkills"
        };
        return Some((fam, lvl));
    }
    if low.contains("to level of all melee skills") {
        return Some(("MeleeSkills", lvl));
    }
    None
}

fn classify_spell_ele_dmg(low: &str, val: u16, slot_id: u8) -> (&'static str, u16) {
    if low.contains("more ") {
        if slot_id == SLOT_STAFF {
            return ("PhysPct", val);
        }
        if slot_id == SLOT_WAND {
            return ("SpellDmg", ((val as f64) * 1.5).round() as u16);
        }
    }
    ("SpellDmg", val)
}

/// Map ANY PoE2 1.0 mod text across all 54 slots to `(canonical_family_name, effective_val)`.
pub fn classify_universal_mod(
    side: u8,
    low: &str,
    raw_fam: &str,
    tier: u8,
    val: u16,
    slot_key: &str,
) -> (&'static str, u16) {
    let slot_id = slot_key_to_id(slot_key);
    let cat = slot_category(slot_id);

    // Shield-native PoE2 1.0 defensive affixes (28-feature parity with eval_model.py)
    if slot_id == SLOT_SHIELD {
        for &(needle, excl_minion, fam, _) in SHIELD_PATTERNS {
            if low.contains(needle) && (!excl_minion || !low.contains("minion")) {
                return (fam, val);
            }
        }
    }

    // Jewel-native & cross-side PoE2 1.0 affixes (28-feature parity with eval_model.py)
    if low.contains("increased effect of prefixes") || low.contains("increased effect of suffixes") {
        return ("Desec_CB", val);
    }
    if low.contains("aura skills have") && low.contains("increased magnitude") {
        // Route Aura Magnitude (`Perfect Essence of Command` / Amulet & Jewel Desecrated) to a
        // non-CB family so it never spoofs `FAM_DESEC_CB` or triggers Chronal Sceptre hallucinations.
        return if matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
            ("BowProjDmg", ((val as f64) * 0.5).round().max(1.0) as u16)
        } else {
            ("SpellDmg", val.max(1))
        };
    }
    // Merged Trade2 secondary mod placeholder: preserve its poe2db family with val=0 so p/s counts
    // stay exact without double-counting the already-summed stat line above.
    if low.contains("merged modifier") && !raw_fam.is_empty() {
        let mapped = match raw_fam {
            "BaseLocalDefencesAndDefencePercent" => "BaseLocalDefencesAndDefencePercent",
            "DefencesPercentAndStunThreshold" => "DefencesPercentAndStunThreshold",
            "BaseLocalDefencesAndLife" => "BaseLocalDefencesAndLife",
            "BaseLocalDefencesAndMana" => "BaseLocalDefencesAndMana",
            "DefencesPercent" | "EnergyShieldPercent" => "DefencesPercent",
            "BaseLocalDefences" | "IncreasedEnergyShield" => "BaseLocalDefences",
            "IncreasedMana" => "Good_Mana",
            "IncreasedLife" => "Good_Life",
            _ => if side == 0 { "Dead_P" } else { "Dead_S" },
        };
        return (mapped, 0);
    }
    if slot_id == SLOT_JEWEL && low.contains("to maximum rage") {
        return ("MeleeSkills", val.max(1));
    }
    if !low.contains("minion") && low.contains("to all maximum elemental resistances") {
        return ("Good_Res_T1", val.saturating_mul(45));
    }
    if !low.contains("minion") && contains_any(low, MAX_SINGLE_ELE_RES_NEEDLES) {
        return ("Good_Res_T1", val.saturating_mul(15));
    }
    if low.contains("recover ") && low.contains("on kill") {
        return if slot_id == SLOT_JEWEL {
            ("CharmSlots", val.max(1))
        } else {
            ("Good_Life", val.saturating_mul(12))
        };
    }
    if slot_id == SLOT_JEWEL {
        // Route jewel Minions Crit/AS/Dmg/Util mods strictly into MinionSkills (idx 14),
        // never leaking into player crit_multi / crit_chance / attack_speed / bow_proj_dmg.
        if low.contains("minions have ") && low.contains("increased attack and cast speed") {
            return ("MinionSkills", val.saturating_mul(3));
        }
        if (low.contains("minions have ")
            && (contains_any(low, INC_CRIT_CHANCE_NEEDLES)
                || low.contains("increased critical damage bonus")))
            || low.contains("minions deal")
            || low.contains("increased minion damage")
        {
            return ("MinionSkills", val);
        }
        if is_minion_util_line(low) {
            return ("MinionSkills", (val / 2).max(1));
        }
        if low.contains("increased movement speed") && !low.contains("minion") {
            return ("MovementVelocity", val.max(1));
        }
        if is_jewel_generic_aoe(low) {
            return ("SpellDmg", val);
        }
        if is_jewel_phys_ailment_line(low, true) {
            return ("PhysPct", val);
        }
        for &(needles, fam, _) in JEWEL_PATTERNS {
            if contains_any(low, needles) {
                return (fam, val);
            }
        }
    }

    // Quiver-native PoE2 1.0 affixes (Cycle #22 28-feature parity with eval_model.py)
    if slot_id == SLOT_QUIVER {
        if let Some(qv) = parse_quiver_proj_arrow_speed(low, val) {
            return ("MovementVelocity", qv.round() as u16);
        }
        if let Some(pv) = parse_quiver_pierce(low, val) {
            return ("PhysPct", pv.round() as u16);
        }
        if matches_quiver_additional_proj(low) {
            return ("Eldra_S", 1);
        }
        if is_quiver_ulaman_proj_speed_bow_dmg(low) {
            return ("Desec_CB", 1);
        }
    }

    if side == 0 {
        if (low.contains("movement speed") && !low.contains("penalty") && !low.contains("reduced"))
            || raw_fam == "MovementVelocity"
        {
            let v = if val > 0 {
                val
            } else if tier == 1 {
                35
            } else if tier == 2 {
                30
            } else {
                25
            };
            return ("MovementVelocity", v);
        }
        if let Some(res) = classify_skill_level_mod(low, val, slot_id) {
            return res;
        }
        if is_spell_ele_dmg_line(low) && (low.contains("energy shield") || low.contains("more ")) {
            return classify_spell_ele_dmg(low, val, slot_id);
        }
        let primary = low.split(" + ").next().unwrap_or(low);
        if primary.contains("increased global armour, evasion and energy shield")
            || primary.contains("increased global defences")
        {
            return ("PctAREVES", val);
        }
        if cat == CAT_ARMOUR
            && primary.contains("increased")
            && !contains_any(
                primary,
                &[
                    "recharge",
                    "spell damage",
                    "damage while",
                    "armour break",
                    "applies to",
                    "from equipped",
                ],
            )
        {
            match (
                primary.contains("armour"),
                primary.contains("evasion"),
                primary.contains("energy shield"),
            ) {
                (true, true, true) => return ("PctAREVES", val),
                (true, false, true) => return ("PctARES", val),
                (false, true, true) => return ("PctEVES", val),
                (true, true, false) => return ("PctAREV", val),
                _ => {}
            }
        }
        if primary.contains("energy shield")
            && !contains_any(primary, &["recharge", "spell damage", "damage while"])
        {
            if cat == CAT_ARMOUR {
                if raw_fam == "BaseLocalDefencesAndDefencePercent"
                    || (low.contains("to maximum energy shield")
                        && low.contains("increased energy shield"))
                {
                    let pct_val = crate::poe2db::extract_pct_before_increased(low)
                        .or_else(|| {
                            low.split(" + ")
                                .find(|s| s.contains("increased energy shield"))
                                .map(extract_midpoint_int)
                                .filter(|&v| v > 0)
                        })
                        .unwrap_or(val);
                    return ("BaseLocalDefencesAndDefencePercent", pct_val);
                }
                if low.contains("stun threshold") {
                    return ("DefencesPercentAndStunThreshold", val);
                }
                if low.contains("maximum life") && primary.contains("increased") {
                    return ("BaseLocalDefencesAndLife", val);
                }
                if low.contains("maximum mana") && primary.contains("increased") {
                    return ("BaseLocalDefencesAndMana", val);
                }
                if primary.contains("increased") {
                    return ("DefencesPercent", val);
                }
                if primary.contains("to maximum energy shield") {
                    return ("BaseLocalDefences", val);
                }
            } else if primary.contains("increased maximum energy shield") {
                return ("DefencesPercent", val);
            } else if primary.contains("to maximum energy shield") {
                return ("BaseLocalDefences", val);
            }
        }
        if cat == CAT_ARMOUR && primary.contains("evasion") && !primary.contains("from equipped") {
            if primary.contains("increased") {
                return ("PctEV", val);
            }
            if primary.contains("to evasion") {
                return ("FlatEV", val);
            }
        }
        if cat == CAT_ARMOUR
            && (primary.contains("to armour") || primary.contains("increased armour"))
            && !contains_any(primary, &["armour break", "applies to", "from equipped"])
        {
            return if primary.contains("increased") {
                ("PctAR", val)
            } else {
                ("FlatAR", val)
            };
        }
        if !low.contains("reservation") {
            if low.contains("increased spirit") {
                return ("Good_Spirit", ((val as f64) * 1.2).round() as u16);
            }
            if low.contains("to spirit") {
                return ("Good_Spirit", val);
            }
        }
        if low.contains("to maximum life")
            && !low.contains("regen")
            && !low.contains("leech")
            && ((tier > 0 && tier <= 4) || val >= 60)
        {
            return ("Good_Life", val);
        }
        if low.contains("to maximum mana") && !low.contains("regen") && !low.contains("leech") {
            return ("Good_Mana", val);
        }
        if low.contains("increased mana regeneration rate") {
            return (
                "Good_Mana",
                ((val as f64) * mana_regen_mult(slot_id)).round() as u16,
            );
        }
        if low.contains("increased physical damage") {
            return ("PhysPct", val);
        }
        if (low.contains("adds ")
            && low.contains("damage")
            && contains_any(low, &["physical", "fire", "cold", "lightning"]))
            || (low.contains("allies in your presence deal") && low.contains("added"))
        {
            if is_attack_weapon_slot(slot_id)
                && contains_any(low, &["fire", "cold", "lightning"])
            {
                return ("FlatEleDmg", val);
            }
            return ("FlatAtkDmg", val);
        }
        if low.contains("increased maximum mana") {
            return if slot_id == SLOT_RING {
                ("Desec_CB", val)
            } else {
                ("Desec_CB", (val.saturating_mul(25)).max(1))
            };
        }
        if low.contains("mana cost efficiency") && !low.contains("reduced") {
            return if slot_id == SLOT_RING {
                ("Eldra_S", val)
            } else {
                ("SpellDmg", ((val as f64) * 1.2).round() as u16)
            };
        }
        if slot_id == SLOT_RING
            && low.contains("increased area of effect")
            && !low.contains("minion")
        {
            return ("SpellSkills", val);
        }
        if low.contains("spell skills have ") && low.contains("increased area of effect") {
            return ("SpellDmg", val);
        }
        if is_spell_ele_dmg_line(low) {
            return ("SpellDmg", val);
        }
        if low.contains("gain ") && low.contains("damage as extra") && !low.contains("runic ward") {
            return ("SpellDmg", ((val as f64) * 1.5).round() as u16);
        }
        if is_bow_proj_minion_dmg_line(low) {
            if slot_id == SLOT_RING && low.contains("minions deal") {
                return ("BowProjDmg", (((val as f64) * 0.35).round() as u16).max(1));
            }
            return ("BowProjDmg", val);
        }
        // Crossbow & Attack-Weapon Abyssal Lord / Desecrated Prefix modifiers
        if low.contains("grenade skills have") && low.contains("cooldown use") {
            return ("BowProjDmg", val.max(1).saturating_mul(60));
        }
        if low.contains("projectiles deal") && low.contains("increased damage") {
            return ("BowProjDmg", val);
        }
        if low.contains("penetrate") && low.contains("resistance") {
            return ("BowProjDmg", val.saturating_mul(2));
        }
        if low.contains("ballista totem")
            || (is_attack_weapon_slot(slot_id)
                && low.contains("to maximum number of summoned totems"))
        {
            return ("BowProjDmg", val.max(1).saturating_mul(50));
        }
        if low.contains("increased bonuses gained from equipped quiver") {
            return ("BowProjDmg", val.saturating_mul(2));
        }
        if low.contains("chain") && low.contains("additional time") {
            return ("BowProjDmg", if val <= 5 { val.max(1).saturating_mul(45) } else { val });
        }
        if is_attack_weapon_slot(slot_id)
            && contains_any(
                low,
                &[
                    "channelling skills deal",
                    "empowered attacks deal",
                    "buried blades are in your presence",
                    "from ready stance",
                    "while you have a totem",
                    "against enemies with fully broken armour",
                ],
            )
            && low.contains("increased damage")
        {
            return ("BowProjDmg", val);
        }
        if is_minion_util_line(low) && matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
            return ("BowProjDmg", (((val as f64) * 0.5).round() as u16).max(1));
        }
        if low.contains("increased rarity of items") && ((tier > 0 && tier <= 3) || val >= 15) {
            return ("Good_Rarity", val);
        }
        return ("Dead_P", 0);
    }

    // Suffixes
    if let Some(res) = classify_skill_level_mod(low, val, slot_id) {
        return res;
    }
    if low.contains("minions have ") {
        let is_ring = slot_id == SLOT_RING;
        if low.contains("increased attack and cast speed") {
            let mult = if is_ring { 0.2 } else { 1.0 };
            return ("AttackSpeed", (((val as f64) * mult).round() as u16).max(1));
        }
        if contains_any(low, INC_CRIT_CHANCE_NEEDLES) {
            let mult = if is_ring { 0.2 } else { 0.7 };
            return ("CritChance", (((val as f64) * mult).round() as u16).max(1));
        }
        if low.contains("increased critical damage bonus") {
            let mult = if is_ring { 0.2 } else { 0.8 };
            return ("CritMulti", (((val as f64) * mult).round() as u16).max(1));
        }
    }
    if low.contains("mana cost efficiency") && !low.contains("reduced") {
        return if slot_id == SLOT_RING {
            ("Eldra_S", val)
        } else {
            ("SpellDmg", ((val as f64) * 1.2).round() as u16)
        };
    }
    if slot_id == SLOT_RING
        && low.contains("increased area of effect")
        && !low.contains("minion")
    {
        return ("SpellSkills", val);
    }
    if low.contains("increased mana regeneration rate") {
        return (
            "Good_Mana",
            ((val as f64) * mana_regen_mult(slot_id)).round() as u16,
        );
    }
    if is_minion_util_line(low) && matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
        return ("BowProjDmg", (((val as f64) * 0.5).round() as u16).max(1));
    }
    if low.contains("charm slot") {
        return ("CharmSlots", val.max(1));
    }
    if low.contains("increased cast speed") {
        return ("CastSpeed", val);
    }
    let first_part = low.split(" + ").next().unwrap_or(low);
    if first_part.contains("increased attack speed")
        && !contains_any(first_part, &["companion", "runic ward"])
    {
        return ("AttackSpeed", val);
    }
    if !low.contains("minion") && !contains_any(low, &["against you", "reduced critical"]) {
        if low.contains("critical hit chance") || low.contains("critical strike chance") {
            return ("CritChance", val);
        }
        if contains_any(low, CRIT_MULTI_NEEDLES) {
            return ("CritMulti", val);
        }
    }
    if !contains_any(low, &["minion", "enemies", "penetrates"]) {
        if contains_any(
            low,
            &[
                "fire and chaos resistance",
                "cold and chaos resistance",
                "lightning and chaos resistance",
            ],
        ) {
            return ("Desec_S", if val > 0 { val } else { 15 });
        }
        if low.contains("all elemental resistances") {
            let v3 = val.saturating_mul(3);
            if (tier > 0 && tier <= 4) || val >= 12 {
                return ("AllEleRes", v3);
            }
            return ("Dead_S", 0);
        }
        if contains_any(
            low,
            &["fire resistance", "cold resistance", "lightning resistance"],
        ) {
            if low.contains("and chaos resistance") {
                return ("Desec_S", if val > 0 { val } else { 15 });
            }
            if (tier > 0 && tier <= 2) || val >= 36 {
                return ("Good_Res_T1", if val > 0 { val } else { 40 });
            }
            if (tier > 0 && tier <= 6) || val >= 15 {
                return ("Good_Res", if val > 0 { val } else { 25 });
            }
            return ("Dead_S", 0);
        }
        if low.contains("chaos resistance") {
            if (tier > 0 && tier <= 4) || val >= 15 {
                return ("Good_ChaosRes", val);
            }
            return ("Dead_S", 0);
        }
    }
    if low.contains("to all attributes") {
        return if (tier > 0 && tier <= 3) || val >= 12 {
            ("Good_Int", ((val as f64) * 2.5).round() as u16)
        } else {
            ("Dead_S", 0)
        };
    }
    if contains_any(low, SINGLE_ATTR_NEEDLES) {
        return if (tier > 0 && tier <= 3) || val >= 22 {
            ("Good_Int", if val > 0 { val } else { 28 })
        } else {
            ("Dead_S", 0)
        };
    }
    if low.contains("increased rarity of items") && ((tier > 0 && tier <= 3) || val >= 15) {
        return ("Good_Rarity", val);
    }
    if low.contains("increased energy shield recharge rate")
        || low.contains("faster start of energy shield recharge")
    {
        return ("ESRecharge", val);
    }
    if is_spell_ele_dmg_line(low) {
        return classify_spell_ele_dmg(low, val, slot_id);
    }
    if is_bow_proj_minion_dmg_line(low) {
        return ("BowProjDmg", val);
    }
    // Crossbow & Attack-Weapon Abyssal Lord / Desecrated Suffix modifiers
    if low.contains("grenades have") && low.contains("activate a second time") {
        return ("BowProjDmg", val.saturating_mul(3));
    }
    if low.contains("increased reload speed")
        || (low.contains("reload") && low.contains("immediate"))
    {
        return ("BowProjDmg", val);
    }
    if low.contains("attacks chain") || (low.contains("chain") && low.contains("additional time")) {
        return ("BowProjDmg", if val <= 5 { val.max(1).saturating_mul(45) } else { val });
    }
    if low.contains("fire") && low.contains("additional projectile") {
        return ("BowProjDmg", val.saturating_mul(3));
    }
    if is_attack_weapon_slot(slot_id) && low.contains("chance to pierce") {
        return ("BowProjDmg", val);
    }
    ("Dead_S", 0)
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
            || low.contains("to maximum life")
            || low.contains("increased physical damage")
            || low.contains("minions have")
            || low.contains("minions deal")
            || low.contains("increased minion damage")
            || low.contains("increased rarity of items"))
            && !low.contains("recharge")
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

/// Parse `{ [Fractured] [Desecrated] [Crafted] [Forgemarked] [Bloodmarked] [Veiled] Prefix|Suffix Modifier ["Name"] [(Tier: N)] ... }`.
/// Returns `(fractured, desecrated, crafted, forgemarked, bloodmarked, veiled_hdr, side, name, tier)`.
type ModHeaderParsed = (bool, bool, bool, bool, bool, bool, String, String, u8);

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
        } else if rest_low.starts_with("forgemarked ") {
            forgemarked = true;
            rest = rest["forgemarked".len()..].trim_start();
        } else if rest_low.starts_with("bloodmarked ") {
            bloodmarked = true;
            rest = rest["bloodmarked".len()..].trim_start();
        } else if rest_low.starts_with("veiled ") {
            veiled_hdr = true;
            rest = rest["veiled".len()..].trim_start();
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
    ))
}

fn infer_plain_mod_side(low: &str, slot_key: &str) -> &'static str {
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
    if contains_any(
        low,
        &[
            "bloodmarked",
            "resistance",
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
            "effect of socketed augment",
            "charm slot",
            "cannot be frozen",
            "immune to chill",
            "corrupted blood",
            "reservation efficiency",
            "light radius",
            "deflection rating",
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
        || ln == "Corrupted"
        || ln == "Sanctified"
        || ln == "Fractured Item"
        || ln == "Forgemarked"
        || ln == "Unidentified"
        || ln == "Mirrored"
        || ln == "Split"
        || ln == "Unmodifiable"
        || low == "unscalable value"
        || low == "— unscalable value"
        || low == "– unscalable value"
        || low == "- unscalable value"
        || low == "(unscalable value)"
        || low.contains("(implicit)")
        || low.contains("(enchant)")
        || low.contains("(rune)")
        || low.starts_with("grants skill: level ")
        || low == "grants skill: raise shield"
        || low == "grants skill: parry"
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

/// Compute effective `(max_p, max_s)` honoring implicit cap modifiers (e.g. Lament Amulet `-1 Prefix`).
fn implicit_max_ps(slot_id: u8, implicits: &[String]) -> (u8, u8) {
    let (def_max_p, def_max_s) = slot_max_ps(slot_id);
    let mut eff_max_p = def_max_p as i32;
    let mut eff_max_s = def_max_s as i32;
    for imp in implicits {
        let low = imp.to_ascii_lowercase();
        if low.contains("prefix modifier allowed") || low.contains("prefix modifiers allowed") {
            if low.contains("-1") {
                eff_max_p -= 1;
            } else if low.contains("+1") {
                eff_max_p += 1;
            }
        }
        if low.contains("suffix modifier allowed") || low.contains("suffix modifiers allowed") {
            if low.contains("-1") {
                eff_max_s -= 1;
            } else if low.contains("+1") {
                eff_max_s += 1;
            }
        }
    }
    (eff_max_p.clamp(1, 3) as u8, eff_max_s.clamp(1, 3) as u8)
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

    let merge_pair = |it: &mut ParsedItem, i: usize, j: usize, force_side: Option<&str>| {
        let b = it.mods.remove(j);
        let a = &mut it.mods[i];
        if hybrid_primary_rank(&b.text) < hybrid_primary_rank(&a.text) {
            a.text = format!("{} + {}", b.text, a.text);
        } else {
            a.text = format!("{} + {}", a.text, b.text);
        }
        a.fractured |= b.fractured;
        a.desecrated |= b.desecrated;
        a.crafted |= b.crafted;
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
        let mut found: Option<(usize, usize, Option<&'static str>)> = None;
        for i in 0..it.mods.len().saturating_sub(1) {
            let ma = &it.mods[i];
            let mb = &it.mods[i + 1];
            if ma.fractured != mb.fractured
                || ma.desecrated != mb.desecrated
                || ma.crafted != mb.crafted
            {
                continue;
            }
            if let Some((side, exact_fit)) =
                pdb.match_hybrid_pair_template(&it.slot_key, &ma.text, &mb.text)
                && exact_fit
            {
                found = Some((i, i + 1, Some(side)));
                break;
            }
            if is_unambiguous_adjacent_hybrid(slot_id, &ma.text, &mb.text) {
                found = Some((i, i + 1, None));
                break;
            }
        }
        let Some((i, j, side_opt)) = found else {
            break;
        };
        merge_pair(it, i, j, side_opt);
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
        let mut found: Option<(usize, usize, Option<&'static str>)> = None;
        for i in 0..it.mods.len().saturating_sub(1) {
            if let Some((side, _)) =
                pdb.match_hybrid_pair_template(&it.slot_key, &it.mods[i].text, &it.mods[i + 1].text)
            {
                found = Some((i, i + 1, Some(side)));
                break;
            }
            if is_plain_hybrid_pair(slot_id, &it.mods[i].text, &it.mods[i + 1].text) {
                found = Some((i, i + 1, None));
                break;
            }
        }
        if found.is_none() {
            'outer: for i in 0..it.mods.len() {
                for j in (i + 1)..it.mods.len() {
                    if let Some((side, _)) =
                        pdb.match_hybrid_pair_template(&it.slot_key, &it.mods[i].text, &it.mods[j].text)
                    {
                        found = Some((i, j, Some(side)));
                        break 'outer;
                    }
                    if is_plain_hybrid_pair(slot_id, &it.mods[i].text, &it.mods[j].text) {
                        found = Some((i, j, None));
                        break 'outer;
                    }
                }
            }
        }
        // For 1-mod Magic items with multi-line single affixes (e.g. hybrid/compound mod), merge lines 0 & 1
        if found.is_none() && target_cap == 1 && it.mods.len() >= 2 {
            found = Some((0, 1, None));
        }
        let Some((i, j, side_opt)) = found else {
            break;
        };
        merge_pair(it, i, j, side_opt);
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
                let pref = if !in_from_db {
                    5u8
                } else if db_inferred_side == Some(to_side)
                    || (to_side == "prefix" && low.contains("movement speed"))
                {
                    4u8
                } else if is_dual_side_plain_mod(&low) {
                    3u8
                } else if in_to_db {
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
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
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
                it.corrupted = true;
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
        } else if let Some(rest) = ln.strip_prefix("Sockets:") {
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
        let mut in_implicit = false;
        for &ln in &lines {
            if ln.starts_with("--------") || ln.is_empty() {
                in_implicit = false;
                continue;
            }
            let low = ln.to_ascii_lowercase();
            if ln.starts_with('{') {
                in_implicit = low.contains("implicit modifier");
                continue;
            }
            if in_implicit || low.contains("(implicit)") {
                let clean = ln
                    .replace(" (implicit)", "")
                    .replace("(implicit)", "")
                    .trim()
                    .to_string();
                if !clean.is_empty() {
                    let clean_low = clean.to_ascii_lowercase();
                    if clean_low.contains("has ") && clean_low.contains("charm slot") {
                        let v = extract_midpoint_int(&clean).min(10) as u8;
                        if v > it.charm_slots {
                            it.charm_slots = v;
                        }
                    }
                    it.implicits.push(clean);
                }
            }
        }
    }

    // Parse Ctrl+Alt+C advanced modifier blocks
    let mut idx = 0usize;
    let mut saw_advanced_headers = false;
    while idx < lines.len() {
        if let Some((
            fractured,
            desecrated,
            crafted,
            forgemarked,
            bloodmarked,
            veiled_hdr,
            side,
            name,
            mut tier,
        )) = parse_mod_header(lines[idx])
        {
            saw_advanced_headers = true;
            let mut stat_lines: Vec<&str> = Vec::new();
            let mut j = idx + 1;
            while j < lines.len() {
                let nxt = lines[j];
                let nxt_low = nxt.to_ascii_lowercase();
                if nxt.is_empty()
                    || nxt.starts_with("--------")
                    || nxt.starts_with('{')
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
                if nxt_low == "unscalable value"
                    || nxt_low == "— unscalable value"
                    || nxt_low == "– unscalable value"
                    || nxt_low == "- unscalable value"
                    || nxt_low == "(unscalable value)"
                {
                    j += 1;
                    continue;
                }
                stat_lines.push(nxt);
                j += 1;
            }
            let mut stat_txt = stat_lines.join(" + ");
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
                } else if forgemarked && !low_st.contains("forgemark") && !low_st.contains("hide") && !low_st.contains("gold") && !low_st.contains("iron") && !low_st.contains("bloodstone") {
                    stat_txt = format!("Forgemarked {side_cap} ({stat_txt})");
                } else if veiled_hdr && !low_st.contains("veiled") && !low_st.contains("desecrated") {
                    stat_txt = format!("Veiled {side_cap}");
                }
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
            });
            idx = j;
        } else {
            idx += 1;
        }
    }

    // Fallback for plain Ctrl+C pastes (no `{ Prefix/Suffix Modifier ... }` headers).
    // Normal items never have explicit Prefix/Suffix mods, so skip this fallback entirely for them.
    if !saw_advanced_headers && !it.rarity.eq_ignore_ascii_case("normal") {
        let mut after_ilvl = false;
        let mut past_ilvl_sep = false;
        let mut in_non_explicit_block = false;
        for &ln in &lines {
            if ln.starts_with("Item Level:") {
                after_ilvl = true;
                continue;
            }
            if !after_ilvl {
                continue;
            }
            if ln.starts_with("--------") {
                past_ilvl_sep = true;
                in_non_explicit_block = false;
                continue;
            }
            if ln.starts_with('{') {
                let low_hdr = ln.to_ascii_lowercase();
                if low_hdr.contains("implicit modifier")
                    || low_hdr.contains("enhancement")
                    || low_hdr.contains("enchant")
                {
                    in_non_explicit_block = true;
                } else if low_hdr.contains("prefix") || low_hdr.contains("suffix") {
                    in_non_explicit_block = false;
                }
                continue;
            }
            if !past_ilvl_sep || in_non_explicit_block || ln.is_empty() {
                continue;
            }
            if is_plain_header_or_meta_line(ln) {
                continue;
            }
            let low = ln.to_ascii_lowercase();
            let fractured = low.contains("(fractured)");
            let desecrated = low.contains("(desecrated)");
            let crafted = low.contains("(crafted)");
            let clean_txt = ln
                .replace(" (fractured)", "")
                .replace(" (desecrated)", "")
                .replace(" (crafted)", "")
                .trim()
                .to_string();
            if clean_txt.is_empty() {
                continue;
            }
            let clean_low = clean_txt.to_ascii_lowercase();
            let is_explicit_veil_line = clean_low.contains("suffix")
                || clean_low.contains("prefix")
                || clean_low.contains("bloodmarked")
                || clean_low.contains("forgemark")
                || clean_low.contains("veiled")
                || clean_low.contains("unrevealed");
            let (side, fam, mut ilvl, tier) = if !is_explicit_veil_line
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

    // Populate ALL dynamic per-slot poe2db_1_0.json mod-family features (zero dropped mods!).
    let slot_id = slot_key_to_id(&it.slot_key);
    it.slot_n_features = pdb.slot_n_features(slot_id) as u16;
    if pdb.slot_feature_schema(slot_id).is_some() {
        let mut dyn_map: HashMap<u16, f64> = HashMap::new();
        let mut dyn_entries: Vec<(i8, u16, f32)> = Vec::new();
        let mut record_mod_line = |src_idx: i8, family: &str, text: &str| {
            // Try full text first (handles multi-line / exact hybrid templates)
            if let Some(fi) = pdb.match_dynamic_mod_feature(slot_id, family, text) {
                let val = crate::poe2db::extract_mod_rolled_value(text);
                if val.is_finite() && val != 0.0 {
                    *dyn_map.entry(fi).or_insert(0.0) += val;
                    dyn_entries.push((src_idx, fi, val as f32));
                }
                return;
            }
            // If merged 2-line hybrid (`a + b`), try each half independently
            if text.contains(" + ") {
                for part in text.split(" + ") {
                    let p = part.trim();
                    if !p.is_empty()
                        && let Some(fi) = pdb.match_dynamic_mod_feature(slot_id, "", p)
                    {
                        let val = crate::poe2db::extract_mod_rolled_value(p);
                        if val.is_finite() && val != 0.0 {
                            *dyn_map.entry(fi).or_insert(0.0) += val;
                            dyn_entries.push((src_idx, fi, val as f32));
                        }
                    }
                }
            }
        };
        for (mi, m) in it.mods.iter().enumerate() {
            let src_idx = if mi <= i8::MAX as usize {
                mi as i8
            } else {
                -1
            };
            record_mod_line(src_idx, &m.family, &m.text);
        }
        for imp in &it.implicits {
            record_mod_line(-1, "", imp);
        }
        let mut dyn_vec: Vec<(u16, f32)> = dyn_map
            .into_iter()
            .filter(|(_, v)| v.is_finite() && *v != 0.0)
            .map(|(fi, v)| (fi, v as f32))
            .collect();
        dyn_vec.sort_by_key(|&(fi, _)| fi);
        it.dynamic_mods = dyn_vec;
        it.dynamic_mod_entries = dyn_entries;
    }

    Ok(it)
}

// ---------------------------------------------------------------------------
// ParsedItem -> (CraftState, ItemMeta)
// ---------------------------------------------------------------------------

/// Convert one `ParsedMod` into its exact `ModToken` (matching `craft_search.py::_parsed_mod_to_token`).
pub fn parsed_mod_to_token(
    m: &ParsedMod,
    slot_key: &str,
    extra_fams: &mut HashMap<String, u8>,
) -> ModToken {
    let low = m.text.to_ascii_lowercase();
    let side: u8 = if m.side == "prefix" { 0 } else { 1 };
    let mut val = extract_midpoint_int(&m.text);
    let mut fm_veiled = false;
    let is_bloodmark_or_forgemark = contains_any(
        &low,
        &[
            "bloodmarked",
            "forgemark",
            "undying hide",
            "incurable hide",
            "scarlet hide",
            "eternal gold",
            "auric gold",
            "vermilion gold",
            "sovereign iron",
            "sanguine iron",
            "crimson iron",
            "raw bloodstone",
        ],
    );
    let veiled = !is_bloodmark_or_forgemark
        && ((low.contains("desecrated") && (low.contains("suffix") || low.contains("prefix")))
            || low.contains("veiled prefix")
            || low.contains("veiled suffix")
            || low.contains("veiled modifier")
            || low.contains("unrevealed")
            || m.name.eq_ignore_ascii_case("of the veil"));

    let (fam_name, ilvl): (String, u8) = if veiled {
        let name_low = m.name.to_ascii_lowercase();
        let vfam = if name_low.contains("ulaman") || low.contains("ulaman") {
            "Lord_Ulaman_Veil"
        } else if name_low.contains("amanamu") || low.contains("amanamu") {
            "Lord_Amanamu_Veil"
        } else if name_low.contains("kurgal") || low.contains("kurgal") {
            "Lord_Kurgal_Veil"
        } else if side == 0 {
            "Desec_Veil_P"
        } else {
            "Desec_Veil"
        };
        (vfam.to_string(), 65)
    } else if low.contains("bloodmarked by sevira") {
        fm_veiled = true;
        ("Sevira_Veil".to_string(), 65)
    } else if contains_any(
        &low,
        &[
            "bloodmarked by eldra",
            "bloodmarked by rithva",
            "bloodmarked by komaki",
            "bloodmarked",
        ],
    ) {
        fm_veiled = true;
        ("Eldra_Veil".to_string(), 65)
    } else if contains_any(
        &low,
        &[
            "perfect forgemark",
            "eternal gold",
            "sovereign iron",
            "undying hide",
        ],
    ) {
        fm_veiled = true;
        ("Hide50_Veil".to_string(), 50)
    } else if contains_any(
        &low,
        &["scarlet hide", "vermilion gold", "crimson iron"],
    ) {
        fm_veiled = true;
        ("Hide1_Veil".to_string(), 1)
    } else if contains_any(
        &low,
        &[
            "forgemark",
            "incurable hide",
            "auric gold",
            "sanguine iron",
            "raw bloodstone",
        ],
    ) {
        fm_veiled = true;
        ("Hide35_Veil".to_string(), 35)
    } else if low.contains("effect of socketed augment") {
        let eff_v = if val > 0 { val } else { 60 };
        val = eff_v;
        let eff_ilvl = if m.ilvl > 0 {
            m.ilvl
        } else if eff_v <= 35 {
            65
        } else {
            1
        };
        ("Horror".to_string(), eff_ilvl)
    } else if low.contains("melee splash")
        || low.contains("to maximum quality")
        || low.contains("maximum quality is 40%")
        || (slot_key_to_id(slot_key) == SLOT_STAFF && low.contains("additional crafted modifier"))
    {
        val = if low.contains("maximum quality") {
            if val > 0 { val } else { 20 }
        } else {
            1
        };
        ("CraftedChase".to_string(), 1)
    } else if low.contains("cannot be frozen") {
        val = 2;
        ("Eldra_S".to_string(), 65)
    } else if low.contains("immune to chill") {
        val = 1;
        ("Eldra_S".to_string(), 65)
    } else if low.contains("skill reservation efficiency")
        || low.contains("reservation efficiency of skills")
        || low.contains("increased bonuses gained from left equipped ring")
        || low.contains("increased bonuses gained from right equipped ring")
        || m.family.eq_ignore_ascii_case("RingBonuses")
        || low.contains("mage's legacy")
        || m.family.eq_ignore_ascii_case("MagesLegacy")
        || low.contains("critical strikes have culling strike")
        || low.contains("strikes deal splash damage")
        || low.contains("sand disks are vampiric")
        || low.contains("maximum life as extra maximum energy shield")
    {
        val = 2;
        ("Eldra_S".to_string(), 65)
    } else if low.contains("mana cost efficiency") && !low.contains("reduced") {
        if slot_key_to_id(slot_key) == SLOT_RING {
            ("Eldra_S".to_string(), if m.ilvl > 0 { m.ilvl } else { 65 })
        } else if val >= 18 {
            ("Eldra_S".to_string(), 65)
        } else {
            val = ((val as f64) * 1.2).round() as u16;
            ("SpellDmg".to_string(), if m.ilvl > 0 { m.ilvl } else { 50 })
        }
    } else if slot_key_to_id(slot_key) == SLOT_RING
        && low.contains("increased area of effect")
        && !low.contains("minion")
    {
        ("SpellSkills".to_string(), if m.ilvl > 0 { m.ilvl } else { 50 })
    } else if low.contains("grants skill: decompose") {
        ("Eldra_Decomp".to_string(), 65)
    } else if low.contains("grants skill:") && !low.starts_with("grants skill: level ") {
        if slot_key_to_id(slot_key) == SLOT_BODY {
            val = 0;
            ("Eldra_Decomp".to_string(), 65)
        } else {
            val = 0;
            ("Eldra_S".to_string(), 65)
        }
    } else if low.contains("increased maximum mana") {
        ("Desec_CB".to_string(), 65)
    } else if contains_any(
        &low,
        &[
            "corrupted blood",
            "spirit reservation efficiency",
            "onslaught",
            "unholy might",
        ],
    ) {
        val = 0;
        ("Desec_CB".to_string(), 65)
    } else {
        let (cfam, cval) = classify_universal_mod(side, &low, &m.family, m.tier, val, slot_key);
        val = cval;
        let final_fam = if cfam == "Dead_P"
            && !m.family.is_empty()
            && m.family != "Dead_P"
            && m.family != "Dead_S"
            && matches!(
                slot_key,
                "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Focus"
            ) {
            m.family.clone()
        } else {
            cfam.to_string()
        };
        let eff_ilvl = if m.ilvl > 0 {
            m.ilvl
        } else if m.tier >= 8 {
            1
        } else {
            50
        };
        (final_fam, eff_ilvl)
    };

    let fam_id = if let Some(id) = family_name_to_id(&fam_name) {
        id
    } else if side == 0 {
        if let Some(&existing) = extra_fams.get(&fam_name) {
            existing
        } else {
            let next_id = 61usize + extra_fams.len();
            if next_id <= 63 {
                let id = next_id as u8;
                extra_fams.insert(fam_name, id);
                id
            } else {
                FAM_DEAD_P
            }
        }
    } else {
        FAM_DEAD_S
    };

    let mut flags = 0u8;
    if m.fractured {
        flags |= FLG_FRAC;
    }
    if m.crafted || fam_id == FAM_HORROR || fam_id == FAM_CRAFTED_CHASE {
        flags |= FLG_CRAFTED;
    }
    if m.desecrated || veiled {
        flags |= FLG_DESEC;
    }
    if veiled {
        flags |= FLG_VEILED;
    }
    if fm_veiled {
        flags |= FLG_FM_VEILED;
    }

    ModToken::new(
        side,
        fam_id,
        m.tier.min(15),
        ilvl.min(127),
        val.min(1023),
        flags,
    )
}

fn extract_stat_f64(text: &str) -> f64 {
    let clean = strip_paren_ranges(text);
    if let Some(v) = extract_first_f64(&clean) {
        v
    } else {
        extract_midpoint_int(text) as f64
    }
}

/// `(needle, excludes, feature_idx, mult)` for independent additive signals in [`accumulate_extra_line`].
const EXTRA_SIMPLE_RULES: &[(&str, &[&str], usize, f64)] = &[
    ("to level of all minion skills", &[], 14, 1.0),
    ("to level of all projectile skills", &[], 16, 1.0),
    ("to all attributes", &[], 11, 2.5),
    ("to maximum life", &["regen", "leech"], 3, 1.0),
    ("to maximum mana", &["regen", "leech"], 4, 1.0),
    ("to spirit", &["reservation"], 5, 1.0),
    ("increased spirit", &["reservation"], 5, 1.2),
    ("increased rarity of items", &[], 12, 1.0),
    ("increased cast speed", &[], 7, 1.0),
    ("increased attack speed", &["companion", "runic ward"], 8, 1.0),
    ("increased physical damage", &[], 19, 1.0),
    ("increased maximum energy shield", &[], 0, 1.0),
];

/// Accumulate `eval_model.py`-identical 28-feature signals from a single raw mod line
/// (implicits, non-Bonded runes, overflow >6 explicit mods, and merged 2-line hybrid secondaries).
fn accumulate_extra_line(
    line: &str,
    slot_id: u8,
    is_rune: bool,
    extra: &mut [f64; crate::gbdt::N_FEATURES],
    charm_base: &mut u8,
) {
    let low = line.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with("bonded:") {
        return;
    }
    let v = extract_stat_f64(line);

    if contains_any(
        &low,
        &[
            "effect of socketed augment",
            "melee splash",
            "to maximum quality",
            "maximum quality is 40%",
        ],
    ) || (slot_id == SLOT_STAFF && low.contains("additional crafted modifier"))
    {
        extra[25] = 1.0;
    }
    if (contains_any(
        &low,
        &[
            "cannot be frozen",
            "immune to chill",
            "skill reservation efficiency",
            "reservation efficiency of skills",
            "increased bonuses gained from left equipped ring",
            "increased bonuses gained from right equipped ring",
            "mage's legacy",
            "critical strikes have culling strike",
            "strikes deal splash damage",
            "sand disks are vampiric",
            "maximum life as extra maximum energy shield",
        ],
    ) || (slot_id != SLOT_BODY
        && low.contains("grants skill:")
        && !low.starts_with("grants skill: level ")))
        && !low.contains("decompose")
    {
        extra[26] = 1.0;
    }
    if low.contains("increased global armour, evasion and energy shield")
        || low.contains("increased global defences")
    {
        extra[0] += v;
        extra[1] += v;
        extra[2] += v;
    }
    if contains_any(
        &low,
        &[
            "corrupted blood",
            "spirit reservation efficiency",
            "onslaught",
            "unholy might",
        ],
    ) {
        extra[27] = 1.0;
    }
    if low.contains("increased maximum mana") {
        if slot_id == SLOT_RING && v > 0.0 {
            extra[13] += v;
        } else {
            extra[27] = 1.0;
        }
    }
    if low.contains("mana cost efficiency") && !low.contains("reduced") && v > 0.0 {
        if slot_id == SLOT_RING {
            extra[19] += v;
        } else {
            extra[18] += 1.2 * v;
        }
        if v >= 18.0 {
            extra[26] = 1.0;
        }
    }
    if low.contains("increased mana regeneration rate") && v > 0.0 {
        extra[4] += mana_regen_mult(slot_id) * v;
    }
    if low.contains("spell skills have ") && low.contains("increased area of effect") && v > 0.0 {
        extra[if slot_id == SLOT_RING { 15 } else { 18 }] += v;
    } else if slot_id == SLOT_RING
        && !low.contains("minion")
        && low.contains("increased area of effect")
        && v > 0.0
    {
        extra[15] += v;
    }

    if v > 0.0 {
        for &(needle, excludes, feat_idx, mult) in EXTRA_SIMPLE_RULES {
            if low.contains(needle) && !contains_any(&low, excludes) {
                extra[feat_idx] += mult * v;
            }
        }
        if contains_any(&low, SINGLE_ATTR_NEEDLES) {
            extra[11] += v;
        }
        if is_spell_skills_line(&low) {
            let mut lv = v;
            if matches!(slot_id, SLOT_WAND | SLOT_STAFF) && is_rune {
                lv *= 0.5;
            } else if slot_id == SLOT_STAFF && low.contains("to level of all spell skills") {
                lv += 1.5;
            }
            extra[15] += lv;
        }
        if low.contains("to level of all melee skills")
            || low.contains("to level of all attack skills")
        {
            let idx = if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW)
                && low.contains("attack skills")
            {
                16
            } else {
                17
            };
            extra[idx] += v;
        }

        // Resistances (exclude minion-only resistances)
        if !low.contains("minion") {
            if low.contains("to all maximum elemental resistances") {
                extra[9] += 45.0 * v;
            } else if contains_any(&low, MAX_SINGLE_ELE_RES_NEEDLES) {
                extra[9] += 15.0 * v;
            } else if low.contains("to all elemental resistances") {
                extra[9] += 3.0 * v;
            } else if contains_any(
                &low,
                &[
                    "to fire and chaos resistance",
                    "to cold and chaos resistance",
                    "to lightning and chaos resistance",
                ],
            ) {
                extra[9] += v;
                extra[10] += v;
            } else if contains_any(
                &low,
                &[
                    "to fire resistance",
                    "to cold resistance",
                    "to lightning resistance",
                ],
            ) {
                extra[9] += v;
            } else if low.contains("to chaos resistance") {
                extra[10] += v;
            }
        }

        // Charms & Movement Speed
        if low.contains("has ") && low.contains("charm slot") {
            let cv = (v.round() as u8).min(10);
            if cv > *charm_base {
                *charm_base = cv;
            }
        } else if low.contains("charm slot") && low.contains('+') {
            extra[13] += v;
        }
        if low.contains("increased movement speed") && !low.contains("minion") && v > extra[6] {
            extra[6] = v;
        }

        // Spell / Extra / Minion / Bow-Proj / Crit
        if is_spell_ele_dmg_line(&low) && !(matches!(slot_id, SLOT_WAND | SLOT_STAFF) && is_rune) {
            if slot_id == SLOT_STAFF && low.contains("more ") {
                extra[19] += v;
            } else if slot_id == SLOT_WAND && low.contains("more ") {
                extra[18] += 1.5 * v;
            } else {
                extra[18] += v;
            }
        }
        if low.contains("gain ")
            && low.contains("damage as extra")
            && !low.contains("runic ward")
            && !(slot_id == SLOT_STAFF && is_rune)
        {
            extra[18] += 1.5 * v;
        }
        if low.contains("minions have ") && low.contains("increased attack and cast speed") {
            if slot_id == SLOT_JEWEL {
                extra[14] += 3.0 * v;
            } else {
                extra[8] += if slot_id == SLOT_RING { 0.2 * v } else { v };
            }
        } else if low.contains("minions have ") && contains_any(&low, INC_CRIT_CHANCE_NEEDLES) {
            if slot_id == SLOT_JEWEL {
                extra[14] += v;
            } else {
                extra[22] += if slot_id == SLOT_RING { 0.2 * v } else { 0.7 * v };
            }
        } else if low.contains("minions have ") && low.contains("increased critical damage bonus") {
            if slot_id == SLOT_JEWEL {
                extra[14] += v;
            } else {
                extra[23] += if slot_id == SLOT_RING { 0.2 * v } else { 0.8 * v };
            }
        } else if low.contains("minions deal") && low.contains("increased damage") {
            if slot_id == SLOT_JEWEL {
                extra[14] += v;
            } else {
                extra[21] += if slot_id == SLOT_RING { 0.35 * v } else { v };
            }
        } else if is_minion_util_line(&low) && matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
            if slot_id == SLOT_JEWEL {
                extra[14] += ((v as i32 / 2).max(1)) as f64;
            } else {
                extra[21] += 0.5 * v;
            }
        } else if !(low.contains("allies in your presence deal") && low.contains("added"))
            && is_bow_proj_minion_dmg_line(&low)
        {
            extra[if slot_id == SLOT_JEWEL && low.contains("minion") { 14 } else { 21 }] += v;
        }
        if !low.contains("minion") && !contains_any(&low, &["against you", "reduced critical"]) {
            if contains_any(&low, INC_CRIT_CHANCE_NEEDLES) {
                extra[22] += v;
            }
            if contains_any(&low, CRIT_MULTI_NEEDLES) {
                extra[23] += v;
            }
        }

        // Cross-side / Shield / Jewel specials
        if low.contains("increased effect of prefixes")
            || low.contains("increased effect of suffixes")
        {
            extra[27] = 1.0;
            extra[18] += 0.5 * v;
        }
        if slot_id == SLOT_JEWEL && low.contains("to maximum rage") {
            extra[17] += v;
        }
        if low.contains("recover ") && low.contains("on kill") {
            if slot_id == SLOT_JEWEL {
                extra[13] += v;
            } else {
                extra[3] += 12.0 * v;
            }
        }
        if slot_id == SLOT_SHIELD {
            for &(needle, excl_minion, _, feat_idx) in SHIELD_PATTERNS {
                if low.contains(needle) && (!excl_minion || !low.contains("minion")) {
                    extra[feat_idx] += v;
                }
            }
        }
        if slot_id == SLOT_JEWEL {
            if is_jewel_generic_aoe(&low) {
                extra[18] += v;
            }
            if is_jewel_phys_ailment_line(&low, false) {
                extra[19] += v;
            }
            for &(needles, _, feat_idx) in JEWEL_PATTERNS {
                if contains_any(&low, needles) {
                    extra[feat_idx] += v;
                }
            }
        }
    }

    if let Some(mid) = extract_added_range_midpoint_f64(&low)
        && ((low.contains("adds ")
            && contains_any(&low, &["physical", "fire", "cold", "lightning"])
            && low.contains("damage"))
            || (low.contains("allies in your presence deal") && low.contains("added")))
    {
        extra[20] += mid;
    }
    if slot_id == SLOT_QUIVER {
        if let Some(qv) = parse_quiver_proj_arrow_speed(&low, 0) {
            extra[6] += qv;
        }
        if let Some(pv) = parse_quiver_pierce(&low, 0) {
            extra[19] += pv;
        }
        if matches_quiver_additional_proj(&low) {
            extra[26] = 1.0;
        }
        if is_quiver_ulaman_proj_speed_bow_dmg(&low) {
            extra[27] = 1.0;
        }
    }
}

/// Build the solver's `CraftState` and `ItemMeta` from a `ParsedItem`.
pub fn state_from_parsed(it: &ParsedItem) -> (CraftState, ItemMeta) {
    let slot_id = slot_key_to_id(&it.slot_key);
    let cat = slot_category(slot_id);
    let mut extra_fams: HashMap<String, u8> = HashMap::new();
    let kept = it.mods.len().min(6);
    let mut toks: Vec<ModToken> = Vec::with_capacity(kept);
    let mut extra_bonus = [0.0f64; crate::gbdt::N_FEATURES];
    let mut charm_slots = it.charm_slots;

    let mut parsed_es_flat = 0i32;
    let mut parsed_es_inc = 0i32;
    let mut parsed_ev_flat = 0i32;
    let mut parsed_ev_inc = 0i32;
    let mut parsed_ar_flat = 0i32;
    let mut parsed_ar_inc = 0i32;
    let mut extra_flat_es = 0i32;
    let mut extra_flat_ev = 0i32;
    let mut extra_flat_ar = 0i32;
    let mut extra_inc_es = 0i32;
    let mut extra_inc_ev = 0i32;
    let mut extra_inc_ar = 0i32;
    let mut parsed_phys_pct = 0i32;
    let mut parsed_flat_phys = 0i32;
    let mut parsed_flat_ele = 0i32;
    let mut parsed_atk_speed = 0i32;

    // Only keep up to 6 mods in CraftState AND only back-compute weapon/armour bases from kept mods
    // so dropped (>6) mods are never subtracted from base DPS/APS/defences.
    for m in it.mods.iter().take(kept) {
        let tok = parsed_mod_to_token(m, &it.slot_key, &mut extra_fams);
        if tok.side == 0 {
            match tok.fam {
                FAM_FLAT_ES => parsed_es_flat += tok.val as i32,
                FAM_PCT_ES | FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA => {
                    parsed_es_inc += tok.val as i32
                }
                FAM_HYB_ES_FLAT => {
                    let obs_flat = m
                        .text
                        .split(" + ")
                        .find(|s| {
                            let sl = s.to_ascii_lowercase();
                            sl.contains("to maximum energy shield") && !sl.contains("increased")
                        })
                        .map(extract_midpoint_int)
                        .unwrap_or(0) as i32;
                    let est_flat = hybrid_es_flat_from_pct(tok.val);
                    parsed_es_inc += tok.val as i32;
                    parsed_es_flat += obs_flat;
                    // Keep observed flat ES exact while Expectimax adds/removes est_flat cleanly.
                    extra_flat_es += obs_flat - est_flat;
                }
                FAM_FLAT_EV => parsed_ev_flat += tok.val as i32,
                FAM_PCT_EV => parsed_ev_inc += tok.val as i32,
                FAM_FLAT_AR => parsed_ar_flat += tok.val as i32,
                FAM_PCT_AR => parsed_ar_inc += tok.val as i32,
                FAM_PCT_AR_ES => {
                    parsed_ar_inc += tok.val as i32;
                    parsed_es_inc += tok.val as i32;
                }
                FAM_PCT_EV_ES => {
                    parsed_ev_inc += tok.val as i32;
                    parsed_es_inc += tok.val as i32;
                }
                FAM_PCT_AR_EV => {
                    parsed_ar_inc += tok.val as i32;
                    parsed_ev_inc += tok.val as i32;
                }
                FAM_PCT_AR_EV_ES => {
                    parsed_ar_inc += tok.val as i32;
                    parsed_ev_inc += tok.val as i32;
                    parsed_es_inc += tok.val as i32;
                }
                FAM_PHYS_PCT => parsed_phys_pct += tok.val as i32,
                FAM_FLAT_ATK => parsed_flat_phys += tok.val as i32,
                FAM_FLAT_ELE => parsed_flat_ele += tok.val as i32,
                _ => {}
            }
        } else if tok.fam == FAM_ATK_SPEED {
            parsed_atk_speed += tok.val as i32;
        }

        // Staff/Wand/Ring/Sceptre & flat-damage exact f64 fractional adjustments on kept mods
        let ml = m.text.to_ascii_lowercase();
        let first_ml = ml.split(" + ").next().unwrap_or(&ml);
        if slot_id == SLOT_STAFF
            && tok.fam == FAM_SPELL_LVL
            && ml.contains("to level of all spell skills")
        {
            extra_bonus[15] += 1.5;
        }
        if slot_id == SLOT_WAND
            && tok.fam == FAM_SPELL_DMG
            && ml.contains("more ")
            && is_spell_ele_dmg_line(&ml)
        {
            let raw_v = extract_stat_f64(&m.text);
            extra_bonus[18] += 1.5 * raw_v - (tok.val as f64);
        }
        if matches!(tok.fam, FAM_FLAT_ATK | FAM_FLAT_ELE)
            && let Some(mid_f64) = extract_added_range_midpoint_f64(first_ml)
        {
            extra_bonus[20] += mid_f64 - (tok.val as f64);
        }
        if slot_id == SLOT_RING {
            if tok.fam == FAM_BOW_PROJ_DMG && first_ml.contains("minions deal") {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[21] += 0.35 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_ATK_SPEED
                && first_ml.contains("minions have ")
                && first_ml.contains("attack and cast speed")
            {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[8] += 0.20 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_CRIT_CHANCE && first_ml.contains("minions have ") {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[22] += 0.20 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_CRIT_MULTI && first_ml.contains("minions have ") {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[23] += 0.20 * raw_v - (tok.val as f64);
            }
        } else if slot_id != SLOT_JEWEL {
            if tok.fam == FAM_CRIT_CHANCE && first_ml.contains("minions have ") {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[22] += 0.70 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_CRIT_MULTI && first_ml.contains("minions have ") {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[23] += 0.80 * raw_v - (tok.val as f64);
            } else if slot_id == SLOT_SCEPTRE
                && tok.fam == FAM_BOW_PROJ_DMG
                && is_minion_util_line(first_ml)
            {
                let raw_v = extract_stat_f64(&m.text);
                extra_bonus[21] += 0.50 * raw_v - (tok.val as f64);
            }
        }

        // Secondary lines of merged 2/3-line hybrid mods (e.g. "+40 to maximum Life", "+35 to maximum Mana",
        // flat hybrid armour/evasion/ES prefixes like "+69 to Evasion Rating + +23 to maximum Energy Shield",
        // or 3-line Body Armour hybrids like "+45 to Armour + +14 to maximum ES + 41% increased Armour and ES")
        if m.text.contains(" + ") {
            for sub in m.text.split(" + ").skip(1) {
                if cat == CAT_ARMOUR && tok.side == 0 {
                    let sl = sub.to_ascii_lowercase();
                    let valid_def = !sl.contains("recharge")
                        && !sl.contains("spell damage")
                        && !sl.contains("damage while")
                        && !sl.contains("from equipped")
                        && !sl.contains("armour break")
                        && !sl.contains("applies to");
                    if valid_def {
                        if !sl.contains("increased") {
                            if sl.contains("to maximum energy shield") && tok.fam != FAM_HYB_ES_FLAT
                            {
                                let sv = extract_midpoint_int(sub) as i32;
                                extra_flat_es += sv;
                                parsed_es_flat += sv;
                            } else if sl.contains("to evasion") {
                                let sv = extract_midpoint_int(sub) as i32;
                                extra_flat_ev += sv;
                                parsed_ev_flat += sv;
                            } else if sl.contains("to armour") {
                                let sv = extract_midpoint_int(sub) as i32;
                                extra_flat_ar += sv;
                                parsed_ar_flat += sv;
                            }
                        } else if tok.fam != FAM_HYB_ES_FLAT {
                            let sv = extract_midpoint_int(sub) as i32;
                            if sv > 0 {
                                if sl.contains("energy shield") {
                                    extra_inc_es += sv;
                                    parsed_es_inc += sv;
                                }
                                if sl.contains("evasion") {
                                    extra_inc_ev += sv;
                                    parsed_ev_inc += sv;
                                }
                                if sl.contains("armour") {
                                    extra_inc_ar += sv;
                                    parsed_ar_inc += sv;
                                }
                            }
                        }
                    }
                }
                accumulate_extra_line(sub, slot_id, false, &mut extra_bonus, &mut charm_slots);
            }
        }

        toks.push(tok);
    }

    // Overflow (>6) explicit modifiers (e.g., `Can have 1 additional Crafted Modifier` 7-mod items)
    let mut extra_ele_extra_dmg = 0.0f64;
    for m in it.mods.iter().skip(kept) {
        for sub in m.text.split(" + ") {
            let sl = sub.to_ascii_lowercase();
            if sl.contains("gain ")
                && sl.contains("damage as extra")
                && contains_any(&sl, &["as extra fire", "as extra cold", "as extra lightning"])
            {
                extra_ele_extra_dmg += 1.5 * extract_stat_f64(sub);
            }
            accumulate_extra_line(sub, slot_id, false, &mut extra_bonus, &mut charm_slots);
        }
    }

    // All implicit modifiers (without consuming explicit crafting slots)
    for imp in &it.implicits {
        accumulate_extra_line(imp, slot_id, false, &mut extra_bonus, &mut charm_slots);
    }

    // All non-Bonded rune modifiers on non-armour, non-attack-weapon slots (matching eval_model.py#L108-L122)
    if cat != CAT_ARMOUR && !is_attack_weapon_slot(slot_id) {
        for rn in &it.runes {
            let rl = rn.to_ascii_lowercase();
            if slot_id != SLOT_STAFF
                && rl.contains("gain ")
                && rl.contains("damage as extra")
                && contains_any(&rl, &["as extra fire", "as extra cold", "as extra lightning"])
            {
                extra_ele_extra_dmg += 1.5 * extract_stat_f64(rn);
            }
            accumulate_extra_line(rn, slot_id, true, &mut extra_bonus, &mut charm_slots);
        }
    }

    // Anti-synergy parity: Chaos-only spell wands/staves don't scale well with Extra Ele / Spell Crit
    if matches!(slot_id, SLOT_WAND | SLOT_STAFF) {
        let all_lines = it
            .mods
            .iter()
            .map(|m| m.text.as_str())
            .chain(it.implicits.iter().map(String::as_str))
            .chain(it.runes.iter().map(String::as_str));
        let mut has_chaos_sp = false;
        let mut has_other_sp = false;
        for line in all_lines {
            let low = line.to_ascii_lowercase();
            if low.contains("chaos spell") {
                has_chaos_sp = true;
            }
            if is_non_chaos_spell_skills_line(&low) {
                has_other_sp = true;
            }
        }
        if has_chaos_sp && !has_other_sp {
            for (tk, raw_m) in toks.iter_mut().zip(it.mods.iter().take(kept)) {
                let ml = raw_m.text.to_ascii_lowercase();
                if tk.fam == FAM_SPELL_LVL {
                    tk.val = (((tk.val as f64) * 0.75).round() as u16).max(1);
                } else if tk.fam == FAM_SPELL_DMG
                    && contains_any(&ml, &["as extra fire", "as extra cold", "as extra lightning"])
                {
                    tk.val = (((tk.val as f64) * 0.20).round() as u16).max(1);
                } else if tk.fam == FAM_CRIT_CHANCE {
                    tk.val = (((tk.val as f64) * 0.50).round() as u16).max(1);
                }
            }
            if extra_bonus[15] > 0.0 {
                extra_bonus[15] *= 0.75;
            }
            if extra_ele_extra_dmg > 0.0 {
                extra_bonus[18] -= 0.80 * extra_ele_extra_dmg;
            }
            if extra_bonus[22] > 0.0 {
                extra_bonus[22] *= 0.50;
            }
        }
    }

    // Attack weapon base damage/APS back-computation vs Armour base ES/EV/AR
    let base_spec = crate::base_items::lookup_base(&it.base_type);
    let mut base_phys_avg_dmg = 0.0f64;
    let mut base_ele_avg_dmg = 0.0f64;
    let mut base_aps = 0.0f64;
    let mut weapon_rune_phys_inc = 0i32;

    let (base_es, base_ev, base_ar) = if is_attack_weapon_slot(slot_id) {
        weapon_rune_phys_inc = it.rune_phys_inc;
        base_aps = if it.weapon_aps > 0.0 {
            it.weapon_aps / (1.0 + (parsed_atk_speed as f64) * 0.01)
        } else if let Some(s) = base_spec.filter(|s| s.aps > 0.0) {
            s.aps
        } else {
            0.0
        };
        let root_q_mult = 1.0 + (it.quality as f64) * 0.01;
        let root_phys_inc = parsed_phys_pct + it.rune_phys_inc;
        base_phys_avg_dmg = if it.weapon_phys_avg > 0.0 {
            let unscaled =
                it.weapon_phys_avg / (root_q_mult * (1.0 + (root_phys_inc as f64) * 0.01));
            (unscaled - (parsed_flat_phys as f64)).max(0.0)
        } else if let Some(s) = base_spec.filter(|s| s.phys_min > 0.0 || s.phys_max > 0.0) {
            0.5 * (s.phys_min + s.phys_max)
        } else {
            0.0
        };
        base_ele_avg_dmg = if it.weapon_ele_avg > 0.0 {
            (it.weapon_ele_avg - (parsed_flat_ele as f64)).max(0.0)
        } else {
            0.0
        };
        if it.total_dps > 0.0 {
            (
                it.total_dps.round() as i32,
                it.phys_dps.round() as i32,
                it.ele_dps.round() as i32,
            )
        } else {
            (0, 0, 0)
        }
    } else {
        let q_mult = 1.0 + (it.quality as f64) * 0.01;
        let total_es_inc = parsed_es_inc + it.rune_es_inc;
        let total_ev_inc = parsed_ev_inc + it.rune_ev_inc;
        let total_ar_inc = parsed_ar_inc + it.rune_ar_inc;

        let es = if let Some(b) = base_spec
            .filter(|s| s.es > 0.0)
            .map(|s| s.es.round() as i32)
        {
            b
        } else if it.energy_shield > 0
            && it.quality == 0
            && parsed_es_flat == 0
            && total_es_inc == 0
        {
            it.energy_shield
        } else if it.energy_shield > 0 {
            let est = ((it.energy_shield as f64)
                / (q_mult * (1.0 + (total_es_inc as f64) * 0.01))
                - (parsed_es_flat as f64))
                .round() as i32;
            est.max(20)
        } else {
            0
        };

        let ev = if let Some(b) = base_spec
            .filter(|s| s.ev > 0.0)
            .map(|s| s.ev.round() as i32)
        {
            b
        } else if it.evasion > 0
            && it.quality == 0
            && parsed_ev_flat == 0
            && total_ev_inc == 0
        {
            it.evasion
        } else if it.evasion > 0 {
            let est = ((it.evasion as f64) / (q_mult * (1.0 + (total_ev_inc as f64) * 0.01))
                - (parsed_ev_flat as f64))
                .round() as i32;
            est.max(20)
        } else {
            0
        };

        let ar = if let Some(b) = base_spec
            .filter(|s| s.ar > 0.0)
            .map(|s| s.ar.round() as i32)
        {
            b
        } else if it.armour > 0
            && it.quality == 0
            && parsed_ar_flat == 0
            && total_ar_inc == 0
        {
            it.armour
        } else if it.armour > 0 {
            let est = ((it.armour as f64) / (q_mult * (1.0 + (total_ar_inc as f64) * 0.01))
                - (parsed_ar_flat as f64))
                .round() as i32;
            est.max(20)
        } else {
            0
        };
        (es, ev, ar)
    };

    let (actual_es, actual_ev, actual_ar) = if is_attack_weapon_slot(slot_id) {
        if it.weapon_aps > 0.0
            && (it.weapon_phys_avg > 0.0 || it.weapon_ele_avg > 0.0 || it.weapon_chaos_avg > 0.0)
        {
            let pdps = it.weapon_phys_avg * it.weapon_aps;
            let edps = it.weapon_ele_avg * it.weapon_aps;
            let cdps = it.weapon_chaos_avg * it.weapon_aps;
            (pdps + edps + cdps, pdps, edps)
        } else {
            (it.total_dps, it.phys_dps, it.ele_dps)
        }
    } else {
        (it.energy_shield as f64, it.evasion as f64, it.armour as f64)
    };
    let actual_sockets = it.sockets;
    let actual_quality = it.quality;

    let bt_trimmed = it.base_type.trim();
    let is_breach_ring = bt_trimmed.eq_ignore_ascii_case("breach ring");
    let has_max_quality_40 = is_breach_ring
        || (slot_id == SLOT_RING
            && (it.quality >= 40
                || it.mods.iter().any(|m| {
                    let ml = m.text.to_ascii_lowercase();
                    ml.contains("to maximum quality") || ml.contains("maximum quality is 40%")
                })));
    let is_mnemonic_ring = bt_trimmed.eq_ignore_ascii_case("mnemonic ring");

    let packed: Vec<u64> = toks.iter().map(|t| t.pack()).collect();
    let mut root_mod_fam_hashes = [(0u64, 0u64); 6];
    let mut root_mod_minion_scores = [(0u64, 0.0f32); 6];
    let mut root_mod_minion_stats = [(MINION_KIND_NONE, 0.0f32); 6];
    let mut has_melee_splash = false;
    let mut flask_util_score = 0.0f32;
    for (idx, (&p_tok, m)) in packed.iter().zip(it.mods.iter().take(kept)).enumerate().take(6) {
        let h = crate::state::fnv1a_lower_hash(&m.family);
        if h != 0 {
            root_mod_fam_hashes[idx] = (p_tok, h);
        }
        let ml = m.text.to_ascii_lowercase();
        let mv = extract_stat_f64(&m.text) as f32;
        if ml.contains("melee splash") {
            has_melee_splash = true;
            root_mod_minion_scores[idx] = (p_tok, 55.0);
            root_mod_minion_stats[idx] = (MINION_KIND_OTHER, 1.0);
        } else {
            let mscore = compute_mod_minion_score(&ml, mv);
            if mscore > 0.0 {
                root_mod_minion_scores[idx] = (p_tok, mscore);
                root_mod_minion_stats[idx] = (classify_mod_minion_kind(&ml), mv);
            }
        }
        if slot_id == SLOT_BELT {
            flask_util_score += compute_belt_flask_score(&ml, mv);
        }
    }
    if slot_id == SLOT_BELT {
        for imp in &it.implicits {
            let il = imp.to_ascii_lowercase();
            let iv = extract_stat_f64(imp) as f32;
            flask_util_score += compute_belt_flask_score(&il, iv) * 0.6;
        }
    }
    let rarity_id = match it.rarity.trim().to_ascii_lowercase().as_str() {
        "normal" => RARITY_NORMAL,
        "magic" => RARITY_MAGIC,
        "unique" => RARITY_UNIQUE,
        _ => RARITY_RARE,
    };
    let state = CraftState::from_slice(&packed).with_rarity(rarity_id);
    let corrupted = it.corrupted || rarity_id == RARITY_UNIQUE;

    let quality = if corrupted {
        it.quality
    } else {
        it.quality.max(if has_max_quality_40 { 40 } else { 20 })
    };
    let sockets = if corrupted
        || matches!(cat, CAT_JEWELLERY | CAT_QUIVER | CAT_JEWEL)
        || slot_id == SLOT_SCEPTRE
    {
        it.sockets
    } else {
        it.sockets.max(1)
    };

    let mut dynamic_mods = [(0u16, 0.0f32); 16];
    let mut dynamic_mod_origins = [(0u8, 0u8, 0u16); 16];
    let dyn_len = if !it.dynamic_mod_entries.is_empty() {
        // Count kept root mods sharing `(side, fam)` so multi-element mods (e.g. T2 Fire + T5 Cold)
        // disambiguate cleanly by `val` when one is removed during Expectimax.
        let mut side_fam_counts: HashMap<(u8, u8), u8> = HashMap::new();
        for tk in &toks {
            *side_fam_counts.entry((tk.side, tk.fam)).or_insert(0) += 1;
        }
        let mut grouped: HashMap<((u8, u8, u16), u16), f64> = HashMap::new();
        for &(src_idx, fi, val) in &it.dynamic_mod_entries {
            if !val.is_finite() || val == 0.0 {
                continue;
            }
            let origin = if src_idx >= 0 && (src_idx as usize) < toks.len() {
                let tk = toks[src_idx as usize];
                let dup_bit = if side_fam_counts.get(&(tk.side, tk.fam)).copied().unwrap_or(0) > 1 {
                    0x8000u16
                } else {
                    0u16
                };
                (
                    if tk.side == 0 { 1u8 } else { 2u8 },
                    tk.fam,
                    (tk.val & 0x3FF) | dup_bit,
                )
            } else {
                (0u8, 0u8, 0u16)
            };
            *grouped.entry((origin, fi)).or_insert(0.0) += val as f64;
        }
        let mut rows: Vec<(u16, (u8, u8, u16), f32)> = grouped
            .into_iter()
            .filter(|(_, v)| v.is_finite() && *v != 0.0)
            .map(|((origin, fi), v)| (fi, origin, v as f32))
            .collect();
        rows.sort_by_key(|&(fi, origin, _)| (fi, origin));
        let n_take = rows.len().min(16);
        for (idx, &(fi, origin, val)) in rows.iter().take(n_take).enumerate() {
            dynamic_mods[idx] = (fi, val);
            dynamic_mod_origins[idx] = origin;
        }
        n_take
    } else {
        let n_take = it.dynamic_mods.len().min(16);
        dynamic_mods[..n_take].copy_from_slice(&it.dynamic_mods[..n_take]);
        n_take
    };

    let has_astrids_rune = it
        .runes
        .iter()
        .any(|r| r.to_ascii_lowercase().contains("additional crafted modifier"));
    let has_extra_crafted_cap = has_astrids_rune
        || it
            .mods
            .iter()
            .any(|m| m.text.to_ascii_lowercase().contains("additional crafted modifier"));
    let crafted_mod_cap = if has_extra_crafted_cap { 2 } else { 1 };
    let astrids_rune_sockets = u8::from(has_astrids_rune);

    // Parse implicit Prefix/Suffix modifier cap adjustments (e.g. Lament Amulet `-1 Prefix Modifier allowed`)
    let (def_max_p, def_max_s) = slot_max_ps(slot_id);
    let (eff_max_p, eff_max_s) = implicit_max_ps(slot_id, &it.implicits);
    let max_p_override = if eff_max_p != def_max_p { eff_max_p } else { 0 };
    let max_s_override = if eff_max_s != def_max_s { eff_max_s } else { 0 };

    // Track explicit non-crafted single-element Fire/Cold/Lightning resistances for PoE2 1.0 Fluxes:
    // bits 0..=2 = Fire/Cold/Lightning present; bits 4..=6 = unfractured Fire/Cold/Lightning present.
    let mut explicit_ele_mask = 0u8;
    for m in &it.mods {
        if m.crafted {
            continue;
        }
        let low = m.text.to_ascii_lowercase();
        if low.contains("minion") || !low.contains("resistance") {
            continue;
        }
        let unfrac = !m.fractured && !m.desecrated && !low.contains("veiled");
        let is_all = low.contains("all elemental resistance");
        if is_all {
            explicit_ele_mask |= 0b0000_0111;
            continue;
        }
        let has_fire = low.contains("fire resistance") || low.contains("fire and ");
        let has_cold = low.contains("cold resistance") || low.contains("cold and ");
        let has_light = low.contains("lightning resistance") || low.contains("lightning and ");
        if has_fire {
            explicit_ele_mask |= 1 << 0;
            if unfrac && !low.contains("chaos") {
                explicit_ele_mask |= 1 << 4;
            }
        }
        if has_cold {
            explicit_ele_mask |= 1 << 1;
            if unfrac && !low.contains("chaos") {
                explicit_ele_mask |= 1 << 5;
            }
        }
        if has_light {
            explicit_ele_mask |= 1 << 2;
            if unfrac && !low.contains("chaos") {
                explicit_ele_mask |= 1 << 6;
            }
        }
    }

    let meta = ItemMeta {
        slot_id,
        base_es,
        base_ev,
        base_ar,
        ilvl: it.ilvl,
        sockets,
        quality,
        charm_slots,
        corrupted,
        is_breach_ring,
        is_mnemonic_ring,
        base_phys_avg_dmg,
        base_ele_avg_dmg,
        base_aps,
        weapon_rune_phys_inc,
        actual_es,
        actual_ev,
        actual_ar,
        actual_sockets,
        actual_quality,
        extra_bonus,
        extra_flat_es,
        extra_flat_ev,
        extra_flat_ar,
        extra_inc_es,
        extra_inc_ev,
        extra_inc_ar,
        astrids_rune_sockets,
        slot_key_idx: slot_key_to_canonical_idx(&it.slot_key),
        filled_rune_sockets: it.filled_rune_sockets,
        filled_iron_rune_sockets: it.filled_iron_rune_sockets,
        dynamic_mods,
        dynamic_mod_origins,
        dynamic_mods_len: dyn_len as u8,
        slot_n_features: it
            .slot_n_features
            .max(crate::gbdt::N_BASE_FEATURES as u16),
        fractured_item: it.fractured_item,
        crafted_mod_cap,
        explicit_ele_mask,
        actual_rune_es_inc: it.rune_es_inc,
        max_p_override,
        max_s_override,
        sceptre_base_tier: if slot_id == SLOT_SCEPTRE {
            sceptre_base_tier_from_name(bt_trimmed)
        } else {
            0
        },
        root_mod_fam_hashes,
        root_mod_minion_scores,
        root_mod_minion_stats,
        has_melee_splash,
        flask_util_score,
    };
    (state, meta)
}

/// Classify a lowercased modifier line into its `MINION_KIND_*` bucket for exact unscaled
/// root-stat preservation on [`ItemMeta::root_mod_minion_stats`].
pub fn classify_mod_minion_kind(low: &str) -> u8 {
    if low.contains("melee splash") {
        return MINION_KIND_OTHER;
    }
    if low.contains("minions have ") {
        if low.contains("critical hit chance") || low.contains("critical strike chance") {
            return MINION_KIND_CRIT_CHANCE;
        }
        if low.contains("critical damage bonus") || low.contains("critical strike multiplier") {
            return MINION_KIND_CRIT_DAMAGE;
        }
        if low.contains("attack and cast speed") {
            return MINION_KIND_SPEED;
        }
        if low.contains("maximum life") {
            return MINION_KIND_LIFE;
        }
        if low.contains("to all elemental resistances") {
            return MINION_KIND_ALL_RES;
        }
        if low.contains("area of effect") {
            return MINION_KIND_OTHER;
        }
    }
    if (low.contains("minions deal") && low.contains("increased damage"))
        || low.contains("increased minion damage")
    {
        if low.contains("if you've") || low.contains("recently") {
            return MINION_KIND_OTHER;
        }
        return MINION_KIND_DMG;
    }
    if low.contains("offering skills have ") && low.contains("duration") {
        return MINION_KIND_OTHER;
    }
    MINION_KIND_NONE
}

/// Unscaled Minion modifier score for Belt / Ring / Amulet LiveSurface stratification & valuation.
/// Must stay 1:1 with `poe2_merchant::live_surface::parse_trade2_surface_entry`.
pub fn compute_mod_minion_score(low: &str, v: f32) -> f32 {
    if low.contains("melee splash") {
        return 55.0;
    }
    if v <= 0.0 {
        return 0.0;
    }
    if low.contains("minions have ") {
        if low.contains("critical hit chance") || low.contains("critical strike chance") {
            return v * 2.2;
        }
        if low.contains("critical damage bonus") || low.contains("critical strike multiplier") {
            return v * 2.8;
        }
        if low.contains("to all elemental resistances") {
            return v * 1.6;
        }
        if low.contains("maximum life") {
            return v * 1.6;
        }
        if low.contains("area of effect") {
            return v * 1.8;
        }
        if low.contains("attack and cast speed") {
            return v * 8.5;
        }
    }
    if low.contains("offering skills have ") && low.contains("duration") {
        return v * 0.9;
    }
    if (low.contains("minions deal") && low.contains("increased damage"))
        || low.contains("increased minion damage")
    {
        if low.contains("if you've") || low.contains("recently") {
            return v * 1.2;
        }
        return v * 2.4;
    }
    0.0
}

/// Belt Flask / Charm utility score (Life/Mana recovery rate, Flask charges gained/used, Charm duration).
pub fn compute_belt_flask_score(low: &str, v: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    if (low.contains("flask")
        && (low.contains("recovery rate")
            || low.contains("charges gained")
            || low.contains("charges used")
            || low.contains("life recovery")
            || low.contains("mana recovery")))
        || (low.contains("charm") && (low.contains("duration") || low.contains("charges")))
    {
        return v * 0.6;
    }
    0.0
}

// ---------------------------------------------------------------------------
// Visual Plan & Warnings Builder (exact parity with craft_search.py)
// ---------------------------------------------------------------------------

pub fn short_mod_text(text: &str) -> String {
    let mut s = strip_paren_ranges(text);
    // Strip "— Unscalable Value" case-insensitively
    if let Some(pos) = s.to_ascii_lowercase().find("unscalable value") {
        let mut start = pos;
        let bytes = s.as_bytes();
        while start > 0 && (bytes[start - 1].is_ascii_whitespace() || bytes[start - 1] == b'-') {
            start -= 1;
        }
        // Also strip preceding em-dash if present
        let prefix = s[..start].trim_end_matches(['—', '–', '-', ' ']);
        s = prefix.to_string();
    }
    let replacements = [
        ("increased Energy Shield Recharge Rate", "ES Recharge"),
        ("to maximum Energy Shield", "Max ES"),
        ("increased Energy Shield", "ES"),
        ("increased Cast Speed", "Cast Speed"),
        ("increased Attack Speed", "Attack Speed"),
        ("to Level of all Minion Skills", "Minion Skills"),
        ("to Level of all Spell Skills", "Spell Skills"),
        ("to Level of all Projectile Skills", "Proj Skills"),
        ("to Level of all Melee Skills", "Melee Skills"),
        ("to Level of all Attack Skills", "Attack Skills"),
        ("increased Armour", "Armour"),
        ("increased Evasion Rating", "Evasion"),
        ("increased Movement Speed", "Move Speed"),
        ("to maximum Life", "Max Life"),
        ("to maximum Mana", "Max Mana"),
        ("Life Regeneration per second", "Life Regen/s"),
        ("to Fire Resistance", "Fire Res"),
        ("to Cold Resistance", "Cold Res"),
        ("to Lightning Resistance", "Light Res"),
        ("to Chaos Resistance", "Chaos Res"),
        ("to all Elemental Resistances", "All Ele Res"),
        ("to Intelligence", "Int"),
        ("to Strength", "Str"),
        ("to Dexterity", "Dex"),
        (
            "increased effect of Socketed Augment Items",
            "Socket Effect (Horror)",
        ),
        ("increased Rarity of Items found", "Rarity"),
        ("to Stun Threshold", "Stun Thresh"),
    ];
    for (from, to) in replacements {
        s = s.replace(from, to);
    }
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() > 46 {
        let trunc: String = chars[..46].iter().collect();
        format!("{trunc}…")
    } else {
        collapsed
    }
}

fn pick_by_keyword<T: Copy>(low: &str, rules: &[(&str, T)], default: T) -> T {
    rules
        .iter()
        .find(|&&(kw, _)| low.contains(kw))
        .map_or(default, |&(_, val)| val)
}

/// Extract the full PoE2 Catalyst name (e.g. `"Flesh Catalyst"`, `"Chayula's Catalyst"`)
/// from a solver `CATALYSE_P`/`CATALYSE_S` action label.
pub fn extract_catalyst_name_from_action(raw_label: &str) -> Option<&str> {
    for marker in ["20x ", "20× ", "20X "] {
        if let Some((_, rest)) = raw_label.split_once(marker) {
            let head = rest
                .split(" + ")
                .next()
                .unwrap_or(rest)
                .split("->")
                .next()
                .unwrap_or(rest)
                .trim();
            if !head.is_empty() && head.to_ascii_lowercase().contains("catalyst") {
                return Some(head);
            }
        }
    }
    if let Some((_, after)) = raw_label.split_once('(')
        && let Some((inside, _)) = after.split_once(')')
    {
        let trimmed = inside.trim();
        if trimmed.to_ascii_lowercase().contains("catalyst") {
            return Some(trimmed);
        }
    }
    None
}

pub fn short_action_name(kind: &str, raw_label: &str) -> (String, String) {
    let k = kind.to_ascii_uppercase();
    let low = raw_label.to_ascii_lowercase();
    let is_perfect = low.contains("perfect");
    match k.as_str() {
        "STOP" => ("Sell As-Is".into(), "DONE".into()),
        "PE_BATTLE" => ("Perfect Essence of Battle".into(), "+2/+3 ATTACK".into()),
        "PE_SORCERY" => ("Perfect Essence of Sorcery".into(), "+2/+3 SPELL".into()),
        "SOV_ALLOY" => ("Sovereign Alloy".into(), "ALLOY".into()),
        "VOID_FLUX" => ("Void Flux".into(), "→ CHAOS RES".into()),
        "BLAZING_FLUX" => ("Blazing Flux".into(), "→ FIRE RES".into()),
        "CHILLING_FLUX" => ("Chilling Flux".into(), "→ COLD RES".into()),
        "CRACKLING_FLUX" => ("Crackling Flux".into(), "→ LIGHT RES".into()),
        "ANNUL_P" => ("Sinistral Annul".into(), "PREFIX".into()),
        "ANNUL_S" => ("Dextral Annul".into(), "SUFFIX".into()),
        "OMEN_LIGHT" => ("Omen of Light + Annul".into(), "SAFE STRIP".into()),
        "ANNUL" => ("Orb of Annulment".into(), "RANDOM".into()),
        "FRACTURE" => ("Fracturing Orb".into(), "1/4 LOCK".into()),
        "CHAOS_LOOP" => ("Chaos Spam (35% MS)".into(), "LOOP".into()),
        "ALCHEMY" => ("Orb of Alchemy".into(), "TO RARE".into()),
        "ELDRA" => {
            let (nm, badge) = pick_by_keyword(
                &low,
                &[
                    ("rithva", ("Bloodvial of Rithva", "0% BRICK")),
                    ("sevira", ("Bloodvial of Sevira", "0% BRICK")),
                    ("komaki", ("Bloodvial of Komaki", "0% BRICK")),
                ],
                ("Bloodvial of Eldra", "0% BRICK"),
            );
            (nm.into(), badge.into())
        }
        "HIDE_1" | "HIDE_S_1" => (
            pick_by_keyword(
                &low,
                &[
                    ("vermilion", "Vermilion Gold"),
                    ("crimson", "Crimson Iron"),
                    ("bloodstone", "Raw Bloodstone"),
                ],
                "Scarlet Hide",
            )
            .into(),
            "VEIL i1".into(),
        ),
        "HIDE_35" | "HIDE_S_35" => (
            pick_by_keyword(
                &low,
                &[
                    ("auric", "Auric Gold"),
                    ("sanguine", "Sanguine Iron"),
                    ("bloodstone", "Raw Bloodstone"),
                ],
                "Incurable Hide",
            )
            .into(),
            "VEIL".into(),
        ),
        "HIDE_50" | "HIDE_S_50" => (
            pick_by_keyword(
                &low,
                &[("eternal", "Eternal Gold"), ("sovereign", "Sovereign Iron")],
                "Undying Hide",
            )
            .into(),
            "VEIL i50".into(),
        ),
        "HIDE_2X_P" | "HIDE_2X_S" => {
            let is_i50 = low.contains("i50")
                || low.contains("sovereign")
                || low.contains("undying")
                || low.contains("eternal");
            let nm = pick_by_keyword(
                &low,
                &[
                    ("sovereign", "2x Sovereign Iron"),
                    ("sanguine", "2x Sanguine Iron"),
                    ("eternal", "2x Eternal Gold"),
                    ("auric", "2x Auric Gold"),
                    ("undying", "2x Undying Hide"),
                    ("bloodstone", "2x Raw Bloodstone"),
                ],
                "2x Incurable Hide",
            );
            (nm.into(), if is_i50 { "2x VEIL i50" } else { "2x VEIL" }.into())
        }
        "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => {
            let is_p = k == "ESSENCE_DESEC_CYCLE_P";
            let necro_abbr = if is_p { "S.Necro" } else { "D.Necro" };
            let ess_raw = if let Some((_, tail)) = raw_label.split_once("repeat w/ ") {
                tail.split([',', ')']).next().unwrap_or(tail).trim()
            } else if let Some((_, tail)) = raw_label.split_once(": ") {
                tail.split(" -> ")
                    .next()
                    .unwrap_or(tail)
                    .split('(')
                    .next()
                    .unwrap_or(tail)
                    .trim()
            } else {
                ""
            };
            let ess_short = if ess_raw.is_empty() {
                "Perf. Ess".to_string()
            } else {
                crate::solver::abbreviate_cycle_essence(ess_raw)
            };
            let lord_short = if low.contains("omen of the liege") {
                " + Liege"
            } else if low.contains("omen of the sovereign") {
                " + Sovereign"
            } else if low.contains("omen of the blackblooded") {
                " + Kurgal"
            } else {
                ""
            };
            (
                format!("Cycle: {ess_short} + {necro_abbr}{lord_short}"),
                if is_p { "PREFIX LOOP" } else { "SUFFIX LOOP" }.into(),
            )
        }
        "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S" => {
            let core = strip_bracket_tags(raw_label);
            let after_plus = core.rsplit(" + ").next().unwrap_or(&core);
            let name = after_plus.split('(').next().unwrap_or(after_plus).trim();
            let badge = pick_by_keyword(
                &low,
                &[
                    ("dextral crystallisation", "+DEXTRAL"),
                    ("sinistral crystallisation", "+SINISTRAL"),
                    ("no omen", "NO OMEN"),
                    ("alloy", "ALLOY"),
                ],
                "ESSENCE",
            );
            (
                if name.is_empty() { "Essence / Alloy" } else { name }.into(),
                badge.into(),
            )
        }
        "SOCKET_ASTRID" => ("Socket Astrid's Creativity".into(), "2ND CRAFT".into()),
        "HORROR" => (
            "Essence of Horror".into(),
            if low.contains("no omen") { "NO OMEN" } else { "+DEXTRAL" }.into(),
        ),
        "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" | "GNAWED_RIB_P" | "GNAWED_RIB_S" => {
            let tier = if k.starts_with("ANCIENT_") || low.contains("ancient") {
                "Ancient"
            } else if k.starts_with("GNAWED_") || low.contains("gnawed") {
                "Gnawed"
            } else {
                "Preserved"
            };
            let bone_part = pick_by_keyword(
                &low,
                &[
                    ("collarbone", "Collarbone"),
                    ("jawbone", "Jawbone"),
                    ("cranium", "Cranium"),
                ],
                "Rib",
            );
            let badge = if low.contains("no omen") {
                "NO OMEN"
            } else if k.ends_with("_P") {
                "SINISTRAL"
            } else {
                "DEXTRAL"
            };
            (format!("{tier} {bone_part}"), badge.into())
        }
        "LORD_DESEC" => {
            let lord_nm = pick_by_keyword(
                &low,
                &[
                    ("sovereign", "Omen of the Sovereign"),
                    ("liege", "Omen of the Liege"),
                ],
                "Omen of the Blackblooded",
            );
            let is_sin = low.contains("sinistral necromancy") || low.contains("sinistral necro");
            let is_dex = low.contains("dextral necromancy") || low.contains("dextral necro");
            let nm = if is_sin {
                format!("S.Necro + {lord_nm}")
            } else if is_dex {
                format!("D.Necro + {lord_nm}")
            } else {
                lord_nm.to_string()
            };
            let badge = if is_sin {
                "S.NECRO + LORD"
            } else if is_dex {
                "D.NECRO + LORD"
            } else {
                "ABYSS LORD"
            };
            (nm, badge.into())
        }
        "EXALT_P" | "EXALT_S" | "EXALT_P2" | "EXALT_S2" => {
            let grade = if is_perfect { "Perfect" } else { "Greater" };
            let nm = if k.contains('2') {
                format!("2× {grade} Exalt")
            } else {
                format!("{grade} Exalt")
            };
            let badge = if low.contains("no omen") {
                "NO OMEN"
            } else if k.contains('P') {
                "+PREFIX"
            } else {
                "+SUFFIX"
            };
            (nm, badge.into())
        }
        "CATALYSE_P" | "CATALYSE_S" => {
            let nm = if let Some(cat_full) = extract_catalyst_name_from_action(raw_label) {
                let short_cat = cat_full
                    .strip_suffix(" Catalyst")
                    .or_else(|| cat_full.strip_suffix(" catalyst"))
                    .unwrap_or(cat_full)
                    .trim();
                if is_perfect {
                    format!("{short_cat} Catalysing Perf Exalt")
                } else {
                    format!("{short_cat} Catalysing Exalt")
                }
            } else if is_perfect {
                "Catalysing Perfect Exalt".to_string()
            } else {
                "Catalysing Exalt".to_string()
            };
            let badge = if low.contains("no omen") {
                "NO SIDE OMEN"
            } else if k.contains('P') {
                "+PREFIX"
            } else {
                "+SUFFIX"
            };
            (nm, badge.into())
        }
        "UNVEIL_FM" => ("Reveal Forgemark".into(), "LOCKS FRAC".into()),
        "UNVEIL_NO_ECHO" => ("Unveil (No Echo)".into(), "CHOOSE 1/3".into()),
        "UNVEIL_ECHO" => ("Abyssal Echoes -> Unveil".into(), "OMEN BEFORE WELL".into()),
        "WHITTLE" | "WHITTLE_G" | "WHITTLE_P" => (
            if k == "WHITTLE_P" || is_perfect {
                "Whittling + Perfect Chaos"
            } else if low.contains("greater") {
                "Whittling + Greater Chaos"
            } else {
                "Whittling + Chaos"
            }
            .into(),
            "LOWEST iLVL".into(),
        ),
        "UPGRADE_FM" => (
            pick_by_keyword(
                &low,
                &[
                    ("oil", "Sanguar Oil"),
                    ("silver", "Sanguar Oil"),
                    ("resin", "Sanguar Resin"),
                    ("copper", "Sanguar Resin"),
                ],
                "Sanguar Thread",
            )
            .into(),
            "+1 TIER".into(),
        ),
        "ERASURE_P" | "ERASURE_S" => {
            let dir = if k == "ERASURE_P" { "Sinistral" } else { "Dextral" };
            let nm = if is_perfect {
                format!("{dir} Erasure + Perfect Chaos")
            } else if low.contains("greater") {
                format!("{dir} Erasure + Greater Chaos")
            } else {
                format!("{dir} Erasure + Chaos")
            };
            (nm, "STRIP".into())
        }
        "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
            let dir = if k == "WHITTLE_ERASURE_P" { "Sinistral" } else { "Dextral" };
            let grade = if is_perfect {
                "Perfect Chaos"
            } else if low.contains("greater") {
                "Greater Chaos"
            } else {
                "Chaos"
            };
            (format!("Whittling + {dir} Erasure + {grade}"), "SNIPE SIDE".into())
        }
        "CHAOS_1C" => (
            if is_perfect {
                "Perfect Chaos (i50+)"
            } else if low.contains("greater") {
                "Greater Chaos (i35+)"
            } else {
                "Chaos Orb (1c)"
            }
            .into(),
            "REROLL".into(),
        ),
        "G_ESSENCE" => {
            let head = raw_label.split('(').next().unwrap_or(raw_label).trim();
            let preset = pick_by_keyword(
                &low,
                &[
                    ("opulence", "Greater Opulence"),
                    ("haste", "Greater Haste"),
                    ("alacrity", "Greater Alacrity"),
                ],
                "",
            );
            let nm = if !preset.is_empty() {
                preset.to_string()
            } else if !head.is_empty() {
                head.replace("Greater Essence of the ", "Greater ")
                    .replace("Greater Essence of ", "Greater ")
            } else {
                "Greater Essence".to_string()
            };
            (nm, "UPGRADE".into())
        }
        "TRANSMUTE" | "AUGMENT" => {
            let (g, badge) = if is_perfect { ("Perfect", "i70+") } else { ("Greater", "i44+") };
            let verb = if k == "TRANSMUTE" { "Transmute" } else { "Augment" };
            (format!("{g} {verb}"), badge.into())
        }
        "REGAL" => (
            if is_perfect { "Perfect Regal" } else { "Greater Regal" }.into(),
            "TO RARE".into(),
        ),
        _ => {
            let head = raw_label.split('(').next().unwrap_or(raw_label).trim();
            (head.chars().take(32).collect(), k)
        }
    }
}

fn parse_tier_num(tier_str: &str, default_val: u8) -> u8 {
    tier_str
        .strip_prefix('T')
        .and_then(|rest| rest.parse::<u8>().ok())
        .filter(|&t| t > 0)
        .unwrap_or(default_val)
}

fn strip_bracket_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// Attach exact visual P1-P3 / S1-S3 mod slots + per-move target annotations and `< 2c` Vendor verdict.
pub fn build_visual_plan(
    parsed: &ParsedItem,
    meta: &ItemMeta,
    raw_lines: &[RawRankedLine],
    cpd: f64,
    vendor_min_c: f64,
) -> (VisualSlots, Vec<RankedMove>) {
    let (max_p, max_s) = meta.max_ps();
    let mut extra_fams: HashMap<String, u8> = HashMap::new();

    let mut build_side = |prefix_ch: &str, mods: Vec<&ParsedMod>, cap: u8| -> Vec<VisualModSlot> {
        let mut out = Vec::with_capacity(cap as usize);
        for (i, pm) in mods.into_iter().take(cap as usize).enumerate() {
            let tok = parsed_mod_to_token(pm, &parsed.slot_key, &mut extra_fams);
            let is_veiled = tok.is_veiled() || tok.is_fm_veiled();
            let is_good =
                meta.is_good_mod(tok.pack()) || is_good_parsed_mod(&pm.side, &pm.text, pm.tier);
            let status = if pm.fractured {
                "fractured"
            } else if is_veiled {
                "veiled"
            } else if pm.crafted {
                "crafted"
            } else if pm.desecrated {
                "desecrated"
            } else if is_good {
                "keep"
            } else {
                "dead"
            };
            out.push(VisualModSlot {
                id: format!("{prefix_ch}{i}"),
                side: prefix_ch.to_string(),
                slot_num: (i + 1) as u8,
                empty: false,
                text: short_mod_text(&pm.text),
                full_text: pm.text.clone(),
                tier: if pm.tier > 0 {
                    format!("T{}", pm.tier)
                } else {
                    String::new()
                },
                ilvl: if tok.ilvl > 0 { tok.ilvl } else { pm.ilvl },
                val: tok.val,
                status: status.to_string(),
                keep: is_good || pm.fractured || pm.crafted,
                fractured: pm.fractured,
                crafted: pm.crafted,
                desecrated: pm.desecrated,
                veiled: is_veiled,
            });
        }
        while out.len() < cap as usize {
            let idx = out.len();
            out.push(VisualModSlot {
                id: format!("{prefix_ch}{idx}"),
                side: prefix_ch.to_string(),
                slot_num: (idx + 1) as u8,
                empty: true,
                text: "Open Slot".to_string(),
                full_text: String::new(),
                tier: String::new(),
                ilvl: 0,
                val: 0,
                status: "open".to_string(),
                keep: false,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            });
        }
        out
    };

    let p_slots = build_side("P", parsed.prefixes(), max_p);
    let s_slots = build_side("S", parsed.suffixes(), max_s);

    // Map each packed ModToken (matching `state_from_parsed` order) to the pasted item's real short text
    // AND to its exact `(p_slots / s_slots)` index so targeted actions (`HIDE_2X_P/S`, Forgemarks,
    // Bloodvials, Upgrades, Cycles) highlight the EXACT solver-evaluated slot(s) with zero desync!
    let mut tok_extra_fams: HashMap<String, u8> = HashMap::new();
    let mut p_slot_toks: Vec<Option<u64>> = vec![None; p_slots.len()];
    let mut s_slot_toks: Vec<Option<u64>> = vec![None; s_slots.len()];
    let mut p_seen = 0usize;
    let mut s_seen = 0usize;
    let tok_real_texts: Vec<(u64, String, String)> = parsed
        .mods
        .iter()
        .take(6)
        .map(|pm| {
            let tok = parsed_mod_to_token(pm, &parsed.slot_key, &mut tok_extra_fams);
            let packed = tok.pack();
            if pm.side == "prefix" {
                if p_seen < p_slot_toks.len() {
                    p_slot_toks[p_seen] = Some(packed);
                }
                p_seen += 1;
            } else {
                if s_seen < s_slot_toks.len() {
                    s_slot_toks[s_seen] = Some(packed);
                }
                s_seen += 1;
            }
            (
                packed,
                short_mod_text(&pm.text),
                crate::solver::describe_mod_token(packed, meta.slot_id),
            )
        })
        .collect();

    fn resolve_target_slots<'a>(
        side_slots: &'a [VisualModSlot],
        side_toks: &[Option<u64>],
        targets: &[u64],
    ) -> Vec<&'a VisualModSlot> {
        let mut used = [false; 6];
        let mut out: Vec<&'a VisualModSlot> = Vec::with_capacity(targets.len());
        for &tok in targets {
            let exact = side_toks
                .iter()
                .enumerate()
                .find(|&(i, t)| !used[i] && *t == Some(tok))
                .map(|(i, _)| i);
            let matched = exact.or_else(|| {
                let s = mod_side(tok);
                let f = mod_fam(tok);
                let flg = mod_flags(tok);
                let v = mod_val(tok);
                let tr = mod_tier(tok);
                side_toks
                    .iter()
                    .enumerate()
                    .find(|&(i, t)| {
                        !used[i]
                            && t.is_some_and(|cand| {
                                mod_side(cand) == s
                                    && mod_fam(cand) == f
                                    && mod_flags(cand) == flg
                                    && mod_val(cand) == v
                                    && mod_tier(cand) == tr
                            })
                    })
                    .map(|(i, _)| i)
            });
            if let Some(i) = matched
                && i < side_slots.len()
            {
                used[i] = true;
                out.push(&side_slots[i]);
            }
        }
        out.sort_by_key(|s| s.slot_num);
        out
    }

    fn resolve_real_mod_text(tok: u64, tok_texts: &[(u64, String, String)]) -> Option<&str> {
        if let Some((_, txt, _)) = tok_texts.iter().find(|(t, _, _)| *t == tok) {
            return Some(txt.as_str());
        }
        let s = mod_side(tok);
        let f = mod_fam(tok);
        let v = mod_val(tok);
        let flg = mod_flags(tok);
        if let Some((_, txt, _)) = tok_texts.iter().find(|(t, _, _)| {
            mod_side(*t) == s && mod_fam(*t) == f && mod_flags(*t) == flg && mod_val(*t) == v
        }) {
            return Some(txt.as_str());
        }
        tok_texts
            .iter()
            .find(|(t, _, _)| mod_side(*t) == s && mod_fam(*t) == f && mod_flags(*t) == flg)
            .map(|(_, txt, _)| txt.as_str())
    }

    fn enrich_outcome_labels(
        outcomes: &[ActionOutcome],
        tok_texts: &[(u64, String, String)],
    ) -> Vec<ActionOutcome> {
        outcomes
            .iter()
            .map(|o| {
                let mut out = o.clone();
                if let Some(rem) = out.removed_mod
                    && let Some(real_txt) = resolve_real_mod_text(rem, tok_texts)
                {
                    let prefixes = [
                        "Removes ",
                        "Fractures ",
                        "Rerolls ",
                        "Converts ",
                        "Upgrades ",
                        "Veils ",
                    ];
                    for verb in prefixes {
                        if out.label.starts_with(verb) {
                            if let Some(arrow_pos) = out.label.find(" -> ") {
                                let rhs = &out.label[arrow_pos..];
                                out.label = format!("{verb}{real_txt}{rhs}");
                            } else {
                                out.label = format!("{verb}{real_txt}");
                            }
                            break;
                        }
                    }
                }
                let removed_pos = out.removed_mod.and_then(|rem| {
                    tok_texts.iter().position(|(t, _, _)| *t == rem).or_else(|| {
                        let (s, f, v, flg) =
                            (mod_side(rem), mod_fam(rem), mod_val(rem), mod_flags(rem));
                        tok_texts.iter().position(|(t, _, _)| {
                            mod_side(*t) == s
                                && mod_fam(*t) == f
                                && mod_flags(*t) == flg
                                && mod_val(*t) == v
                        })
                    })
                });
                let rem_is_dead_reroll = out
                    .removed_mod
                    .is_some_and(|rem| matches!(mod_fam(rem), FAM_DEAD_P | FAM_DEAD_S))
                    && out
                        .added_mod
                        .is_none_or(|add| matches!(mod_fam(add), FAM_DEAD_P | FAM_DEAD_S));
                for step in &mut out.next_steps {
                    if let (Some(open), Some(close)) = (step.rfind(" ("), step.rfind(')'))
                        && close > open + 2
                    {
                        let inner = &step[(open + 2)..close];
                        let is_generic_dead_label = matches!(
                            inner,
                            "Low-tier Suffix"
                                | "Low-tier Prefix"
                                | "Off-stat Suffix"
                                | "Off-stat Prefix"
                        );
                        if is_generic_dead_label && rem_is_dead_reroll {
                            continue;
                        }
                        if let Some((_, (_, real_txt, _))) = tok_texts
                            .iter()
                            .enumerate()
                            .find(|(idx, (_, _, desc))| Some(*idx) != removed_pos && desc == inner)
                        {
                            *step = format!("{} ({real_txt})", &step[..open]);
                        }
                    }
                }
                out
            })
            .collect()
    }
    let all_filled: Vec<&VisualModSlot> = p_slots
        .iter()
        .chain(s_slots.iter())
        .filter(|x| !x.empty)
        .collect();

    fn visual_dead_rank(slot: &VisualModSlot) -> u8 {
        if slot.keep {
            return 10;
        }
        let low = slot.full_text.to_ascii_lowercase();
        if low.contains("life regeneration")
            || low.contains("stun threshold")
            || low.contains("reduced chill")
            || low.contains("reduced shock")
            || low.contains("reduced ignite")
            || low.contains("reduced freeze")
            || low.contains("ailment duration")
            || low.contains("attribute requirements")
            || low.contains("light radius")
            || low.contains("thorns")
        {
            return 0;
        }
        if low.contains("resistance") {
            return 5;
        }
        2
    }

    fn sorted_worst(side_slots: &[VisualModSlot]) -> Vec<&VisualModSlot> {
        let mut cands: Vec<&VisualModSlot> = side_slots
            .iter()
            .filter(|x| !x.empty && !x.fractured && !x.desecrated && !x.veiled)
            .collect();
        cands.sort_by_key(|x| {
            let tier_neg = -(parse_tier_num(&x.tier, 9) as i16);
            // Only protect ilvl<=1 crafted chase mods (e.g. Essence of Horror), NOT weak T5 crafted resists
            // like +9% Chaos Res (i30) — matching `orbs::emit_forgemarks` which picks lowest tier (`tier >= 4`).
            let protect_crafted_chase = u8::from(x.crafted && x.ilvl <= 1);
            if x.keep {
                (1u8, 10u8, protect_crafted_chase, tier_neg, x.val)
            } else {
                (
                    0u8,
                    visual_dead_rank(x),
                    protect_crafted_chase,
                    x.val as i16,
                    parse_tier_num(&x.tier, 9) as u16,
                )
            }
        });
        cands
    }

    fn pick_worst(side_slots: &[VisualModSlot]) -> Option<&VisualModSlot> {
        sorted_worst(side_slots).first().copied()
    }

    fn fmt_visual_target(tgt: &VisualModSlot) -> String {
        if tgt.tier.is_empty() {
            tgt.text.clone()
        } else {
            format!("{} ({})", tgt.text, tgt.tier)
        }
    }

    let pick_whittle = || -> Option<&VisualModSlot> {
        let mut cands: Vec<&VisualModSlot> = all_filled
            .iter()
            .copied()
            .filter(|x| !x.fractured && !x.veiled && x.ilvl > 0)
            .collect();
        cands.sort_by_key(|x| (x.ilvl, u8::from(x.keep)));
        cands.first().copied()
    };

    let pick_upgrade = || -> Option<&VisualModSlot> {
        let mut cands: Vec<&VisualModSlot> = all_filled
            .iter()
            .copied()
            .filter(|x| {
                !x.fractured
                    && !x.desecrated
                    && !x.veiled
                    && x.keep
                    && parse_tier_num(&x.tier, 1) >= 2
            })
            .collect();
        cands.sort_by_key(|x| -(parse_tier_num(&x.tier, 1) as i16));
        cands.first().copied()
    };

    let eff_cpd = if cpd > 0.0 { cpd } else { 22.0 };
    let mut enriched = Vec::with_capacity(raw_lines.len());

    for ln in raw_lines {
        let k = ln.kind.as_str();
        let (mut short_nm, mut badge) = short_action_name(k, &ln.action);
        let mut t_id = String::new();
        let mut t_txt = String::new();
        let mut t_mode = "remove".to_string();

        match k {
            "HIDE_1" | "HIDE_35" | "HIDE_50" => {
                let exact = resolve_target_slots(&p_slots, &p_slot_toks, &ln.target_mods);
                if let Some(tgt) = exact.first().copied().or_else(|| pick_worst(&p_slots)) {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                }
            }
            "ELDRA" | "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50" => {
                let exact = resolve_target_slots(&s_slots, &s_slot_toks, &ln.target_mods);
                if let Some(tgt) = exact.first().copied().or_else(|| pick_worst(&s_slots)) {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                }
            }
            "HIDE_2X_P" | "HIDE_2X_S" => {
                let (side_slice, side_toks) = if k == "HIDE_2X_P" {
                    (&p_slots, &p_slot_toks)
                } else {
                    (&s_slots, &s_slot_toks)
                };
                let exact = resolve_target_slots(side_slice, side_toks, &ln.target_mods);
                let chosen = if exact.len() >= 2 {
                    exact
                } else {
                    sorted_worst(side_slice)
                };
                if chosen.len() >= 2 {
                    t_id = format!("{}+{}", chosen[0].id, chosen[1].id);
                    t_txt = format!(
                        "{} + {}",
                        fmt_visual_target(chosen[0]),
                        fmt_visual_target(chosen[1])
                    );
                } else if let Some(tgt) = chosen.first() {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                }
            }
            "WHITTLE" | "WHITTLE_G" | "WHITTLE_P" => {
                if let Some(tgt) = pick_whittle() {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} (i{})", tgt.text, tgt.ilvl);
                }
            }
            "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
                let want_p = k == "WHITTLE_ERASURE_P";
                let side_slice = if want_p { &p_slots } else { &s_slots };
                if let Some(tgt) = side_slice
                    .iter()
                    .filter(|s| !s.empty && !s.fractured && !s.veiled && s.ilvl > 0)
                    .min_by_key(|s| s.ilvl)
                {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} (i{})", tgt.text, tgt.ilvl);
                }
            }
            "UPGRADE_FM" => {
                let exact_p = resolve_target_slots(&p_slots, &p_slot_toks, &ln.target_mods);
                let exact_s = resolve_target_slots(&s_slots, &s_slot_toks, &ln.target_mods);
                if let Some(tgt) = exact_p
                    .first()
                    .copied()
                    .or_else(|| exact_s.first().copied())
                    .or_else(pick_upgrade)
                {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} ({}→+1)", tgt.text, tgt.tier);
                    t_mode = "add".to_string();
                }
            }
            "OMEN_LIGHT" => {
                if let Some(tgt) = all_filled
                    .iter()
                    .copied()
                    .find(|x| (x.desecrated || x.veiled) && !x.fractured)
                {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} (Desecrated)", tgt.text);
                }
            }
            "ERASURE_P" | "ERASURE_S" | "ANNUL_P" | "ANNUL_S" => {
                t_mode = "random".to_string();
                let is_p = k == "ERASURE_P" || k == "ANNUL_P";
                t_id = if is_p { "RAND_P" } else { "RAND_S" }.to_string();
                t_txt = if is_p {
                    "1 random Prefix"
                } else {
                    "1 random Suffix"
                }
                .to_string();
            }
            "VOID_FLUX" | "BLAZING_FLUX" | "CHILLING_FLUX" | "CRACKLING_FLUX" => {
                t_mode = "random".to_string();
                t_id = "RAND_S".to_string();
                t_txt = match k {
                    "VOID_FLUX" => "1 explicit Ele Res → Chaos Res (same tier)".to_string(),
                    "BLAZING_FLUX" => "1 other Ele Res → Fire Res (same tier)".to_string(),
                    "CHILLING_FLUX" => "1 other Ele Res → Cold Res (same tier)".to_string(),
                    _ => "1 other Ele Res → Lightning Res (same tier)".to_string(),
                };
            }
            "EXALT_P" | "EXALT_P2" | "CATALYSE_P" | "RIB_P" | "ANCIENT_RIB_P" | "GNAWED_RIB_P" => {
                if let Some(open_p) = p_slots.iter().find(|x| x.empty) {
                    t_id = open_p.id.clone();
                    t_txt = "Open Prefix Slot".to_string();
                    t_mode = "add".to_string();
                } else {
                    let unfrac_p: Vec<&VisualModSlot> = p_slots
                        .iter()
                        .filter(|x| !x.empty && !x.fractured)
                        .collect();
                    if unfrac_p.len() == 1 {
                        t_id = unfrac_p[0].id.clone();
                        t_txt = fmt_visual_target(unfrac_p[0]);
                        t_mode = "remove".to_string();
                    } else {
                        t_id = "RAND_P".to_string();
                        t_txt = format!("1 random Prefix ({max_p}/{max_p} full)");
                        t_mode = "random".to_string();
                    }
                }
            }
            "EXALT_S" | "EXALT_S2" | "CATALYSE_S" | "RIB_S" | "ANCIENT_RIB_S" | "GNAWED_RIB_S" => {
                if let Some(open_s) = s_slots.iter().find(|x| x.empty) {
                    t_id = open_s.id.clone();
                    t_txt = "Open Suffix Slot".to_string();
                    t_mode = "add".to_string();
                } else {
                    let unfrac_s: Vec<&VisualModSlot> = s_slots
                        .iter()
                        .filter(|x| !x.empty && !x.fractured)
                        .collect();
                    if unfrac_s.len() == 1 {
                        t_id = unfrac_s[0].id.clone();
                        t_txt = fmt_visual_target(unfrac_s[0]);
                        t_mode = "remove".to_string();
                    } else {
                        t_id = "RAND_S".to_string();
                        t_txt = format!("1 random Suffix ({max_s}/{max_s} full)");
                        t_mode = "random".to_string();
                    }
                }
            }
            "LORD_DESEC" => {
                if ln.action.to_ascii_lowercase().contains("prefix desecration") {
                    if let Some(open_p) = p_slots.iter().find(|x| x.empty) {
                        t_id = open_p.id.clone();
                        t_txt = "Open Prefix Slot".to_string();
                        t_mode = "add".to_string();
                    } else {
                        t_id = "RAND_P".to_string();
                        t_txt = format!("1 random Prefix ({max_p}/{max_p} full)");
                        t_mode = "random".to_string();
                    }
                } else if let Some(open_s) = s_slots.iter().find(|x| x.empty) {
                    t_id = open_s.id.clone();
                    t_txt = "Open Suffix Slot".to_string();
                    t_mode = "add".to_string();
                } else {
                    t_id = "RAND_S".to_string();
                    t_txt = format!("1 random Suffix ({max_s}/{max_s} full)");
                    t_mode = "random".to_string();
                }
            }
            "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => {
                let (side_slots, side_toks) = if k == "ESSENCE_DESEC_CYCLE_P" {
                    (&p_slots, &p_slot_toks)
                } else {
                    (&s_slots, &s_slot_toks)
                };
                let exact = resolve_target_slots(side_slots, side_toks, &ln.target_mods);
                if let Some(tgt) = exact
                    .first()
                    .copied()
                    .or_else(|| side_slots.iter().find(|s| !s.empty && !s.fractured))
                {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                    t_mode = "remove".to_string();
                }
            }
            "ESSENCE_RARE"
            | "ESSENCE_RARE_CROSS_P"
            | "ESSENCE_RARE_CROSS_S"
            | "HORROR"
            | "PE_BATTLE"
            | "PE_SORCERY"
            | "SOV_ALLOY" => {
                let act_low = ln.action.to_ascii_lowercase();
                let p_full_tag = format!("{max_p}/{max_p} p full");
                let is_prefix = k == "ESSENCE_RARE_CROSS_P"
                    || (k != "ESSENCE_RARE_CROSS_S"
                        && (k == "PE_SORCERY"
                            || act_low.contains("sinistral crystallisation")
                            || act_low.contains(&p_full_tag)
                            || act_low.contains("3/3 p full")
                            || act_low.ends_with("(p)")));
                let side_slots = if is_prefix { &p_slots } else { &s_slots };
                let unfrac: Vec<&VisualModSlot> = side_slots
                    .iter()
                    .filter(|s| !s.empty && !s.fractured)
                    .collect();
                if unfrac.len() == 1 {
                    t_id = unfrac[0].id.clone();
                    t_mode = "remove".to_string();
                    t_txt = fmt_visual_target(unfrac[0]);
                } else {
                    t_id = if is_prefix { "RAND_P" } else { "RAND_S" }.to_string();
                    t_mode = "random".to_string();
                    t_txt = if is_prefix {
                        "Replaces 1 random Prefix"
                    } else {
                        "Replaces 1 random Suffix"
                    }
                    .to_string();
                }
            }
            "SOCKET_ASTRID" => {
                t_id = "SOCKET".to_string();
                t_mode = "add".to_string();
                t_txt = "1 Rune Socket (Crafted cap 1 -> 2)".to_string();
            }
            "UNVEIL_FM" | "UNVEIL_NO_ECHO" | "UNVEIL_ECHO" => {
                if k == "UNVEIL_FM" {
                    let veiled_ids: Vec<&str> = all_filled
                        .iter()
                        .copied()
                        .filter(|x| x.veiled)
                        .map(|x| x.id.as_str())
                        .collect();
                    if !veiled_ids.is_empty() {
                        t_id = veiled_ids.join("+");
                    }
                } else if let Some(v_slot) = all_filled.iter().copied().find(|x| x.veiled) {
                    t_id = v_slot.id.clone();
                }
                t_txt = if k == "UNVEIL_FM" {
                    "All pending veiled mods"
                } else {
                    "Desecrated mod (pick 1 of 3)"
                }
                .to_string();
                t_mode = "unveil".to_string();
            }
            "ANNUL" | "FRACTURE" | "CHAOS_1C" => {
                t_mode = "random".to_string();
                t_txt = format!("1 random mod of {}", all_filled.len());
            }
            "AUGMENT" => {
                let p_cnt = p_slots.iter().filter(|x| !x.empty).count();
                let s_cnt = s_slots.iter().filter(|x| !x.empty).count();
                if p_cnt == 0 {
                    t_id = "P0".to_string();
                } else if s_cnt == 0 {
                    t_id = "S0".to_string();
                } else if let Some(open_any) = p_slots.iter().chain(s_slots.iter()).find(|x| x.empty) {
                    t_id = open_any.id.clone();
                }
                t_mode = "add".to_string();
                t_txt = "Add 2nd Magic Mod".to_string();
            }
            "G_ESSENCE" | "REGAL" | "TRANSMUTE" | "ALCHEMY" => {
                if k == "G_ESSENCE" {
                    if let Some(open_s) = s_slots.iter().chain(p_slots.iter()).find(|x| x.empty) {
                        t_id = open_s.id.clone();
                    }
                } else if let Some(open_any) = p_slots.iter().chain(s_slots.iter()).find(|x| x.empty) {
                    t_id = open_any.id.clone();
                }
                t_mode = "add".to_string();
                t_txt = match k {
                    "G_ESSENCE" => "Upgrade Magic → Rare (+Guaranteed Mod)",
                    "TRANSMUTE" => "Upgrade Normal → Magic (+1 Mod)",
                    "ALCHEMY" => "Upgrade Normal → 4-mod Rare",
                    _ => "Upgrade Magic → Rare (+1 Mod)",
                }
                .to_string();
            }
            "STOP" => {
                let val_c = ln.ev_d * eff_cpd;
                if val_c < vendor_min_c {
                    short_nm = "Vendor for Gold".to_string();
                    badge = "< 2c".to_string();
                    t_mode = "vendor".to_string();
                    t_txt = format!("Worth ~{val_c:.1}c — sell to NPC for Gold (no Q20/Runes)");
                } else {
                    t_mode = "none".to_string();
                    let uses_iron = ln.action.contains("Greater Iron");
                    t_txt = if ln.ev_d < 0.85 {
                        if uses_iron {
                            format!("List ~{val_c:.0}c (Q20 + cheap Greater Iron <1c)")
                        } else {
                            format!("List ~{val_c:.0}c as-is")
                        }
                    } else if uses_iron {
                        "List after Q20 + cheap Greater Iron (<1c; skip Perfect unless warned)"
                            .to_string()
                    } else {
                        "Ready to list as-is".to_string()
                    };
                }
            }
            _ => {}
        }

        let next_step_short = if k != "STOP"
            && let Some(top_o) = ln
                .outcomes
                .iter()
                .max_by(|a, b| a.prob.total_cmp(&b.prob))
        {
            let nxt_raw = top_o.next_best.as_str();
            let nxt_low = nxt_raw.to_ascii_lowercase();
            if nxt_low.contains("incurable") {
                "Incurable Hide".to_string()
            } else if nxt_low.contains("eldra") {
                "Bloodvial of Eldra".to_string()
            } else if nxt_low.contains("unveil") {
                "Unveil".to_string()
            } else if nxt_low.contains("horror") {
                "Essence of Horror".to_string()
            } else if nxt_low.contains("rib") || nxt_low.contains("collarbone") {
                "Desecrate".to_string()
            } else {
                let nxt_clean = strip_bracket_tags(nxt_raw);
                if nxt_clean.eq_ignore_ascii_case("STOP") {
                    "Sell".to_string()
                } else {
                    short_action_name("", &nxt_clean).0
                }
            }
        } else {
            String::new()
        };

        let mut action_str = ln.action.clone();
        if k == "STOP" && t_mode == "vendor" {
            action_str = "Vendor for Gold (<2c — no Q20/Runes)".to_string();
        }
        let enriched_outcomes = enrich_outcome_labels(&ln.outcomes, &tok_real_texts);
        enriched.push(RankedMove {
            action: action_str,
            kind: ln.kind.clone(),
            short_name: short_nm,
            badge,
            cost_d: ln.cost_d,
            ev_d: ln.ev_d,
            floor_ev_d: ln.floor_ev_d,
            gain_d: ln.gain_d,
            exp_total_spend_d: ln.exp_total_spend_d,
            std_d: ln.std_d,
            target_slot_id: t_id,
            target_mod_text: t_txt,
            target_mode: t_mode,
            next_step_short,
            outcomes: enriched_outcomes,
            unveil_picks: ln.unveil_picks.clone(),
            unveil_pick_hint: ln.unveil_pick_hint.clone(),
        });
    }

    (
        VisualSlots {
            prefixes: p_slots,
            suffixes: s_slots,
            max_p,
            max_s,
        },
        enriched,
    )
}

/// Build PoE2 1.0 crafting rule warnings for an item state (without valuation; finishing
/// profitability tips require an explicit valuation via [`build_item_warnings_with_val`]).
pub fn build_item_warnings(
    slot_key: &str,
    root: &CraftState,
    meta: &ItemMeta,
    es_g: i32,
    es_p: i32,
    prices: &SolverPrices,
    unk_weights: usize,
) -> Vec<String> {
    build_item_warnings_with_val(slot_key, root, meta, es_g, es_p, prices, unk_weights, 0.0)
}

/// Build PoE2 1.0 crafting rule warnings for an item state, gating rune arbitrage on `cur_val_d >= 5.0`
/// (when called directly without a [`LeafValuator`]; [`crate::CraftSolverEngine`] uses exact
/// valuator-backed finishing optimization via [`crate::finishing_tips_with_valuator`]).
#[allow(clippy::too_many_arguments)]
pub fn build_item_warnings_with_val(
    slot_key: &str,
    root: &CraftState,
    meta: &ItemMeta,
    es_g: i32,
    es_p: i32,
    prices: &SolverPrices,
    unk_weights: usize,
    cur_val_d: f64,
) -> Vec<String> {
    let _ = (es_g, es_p);
    let mut warnings = Vec::new();
    // Corrupted / Sanctified / Mirrored / Unmodifiable / Unique items cannot be crafted or socketed.
    if meta.corrupted || root.is_unique() {
        return warnings;
    }
    let (max_p, max_s) = meta.max_ps();
    let (open_p, open_s) = root.open_ps_for(meta);
    let cat = slot_category(meta.slot_id);
    let flg = root.flags_union();
    let crafted_cap = meta.crafted_mod_cap.max(1);
    let crafted_cnt = (0..(root.len as usize))
        .filter(|&i| (mod_flags(root.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    let crafted_at_cap = crafted_cnt >= crafted_cap;
    let has_fm_veiled = (flg & FLG_FM_VEILED) != 0;

    if meta.fractured_item && (flg & FLG_FRAC) == 0 {
        warnings.push(
            "Fractured Item detected from footer without per-mod (fractured) tag — Forgemarks, Bloodvials & Fracturing Orbs are blocked; paste with Ctrl+Alt+C for exact fractured-mod targeting."
                .into(),
        );
    }
    if cat == CAT_JEWEL {
        warnings.push("Rare Jewel 4-mod cap (2 Prefixes / 2 Suffixes) — Raw Bloodstone Forgemark & Preserved Cranium Desecration ARE legal; Bloodvials & Fracturing Orbs are NOT legal.".into());
    }
    let has_ilvl1_horror = (0..(root.len as usize)).any(|i| {
        let m = root.mods[i];
        mod_fam(m) == FAM_HORROR && mod_ilvl(m) <= 1 && (mod_flags(m) & FLG_FRAC) == 0
    });
    let has_ilvl1_crafted_other = !has_ilvl1_horror
        && (0..(root.len as usize)).any(|i| {
            let m = root.mods[i];
            (mod_flags(m) & FLG_CRAFTED) != 0
                && (mod_flags(m) & FLG_FRAC) == 0
                && mod_ilvl(m) <= 1
        });
    if has_ilvl1_horror {
        warnings.push(
            "Essence of Horror is ilvl 1 — DO NOT Omen of Whittling (it will delete Horror!)."
                .into(),
        );
    } else if has_ilvl1_crafted_other {
        warnings.push(
            "Crafted/Essence mod is ilvl 1 — DO NOT Omen of Whittling (it will delete the crafted mod!)."
                .into(),
        );
    } else if crafted_at_cap {
        warnings.push(format!(
            "{crafted_cnt}/{crafted_cap} Crafted/Essence mod cap active — remove an existing Crafted mod before applying another Essence."
        ));
    }
    let unfrac_p = (0..(root.len as usize))
        .filter(|&i| {
            let m = root.mods[i];
            mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) == 0
        })
        .count() as u8;
    let unfrac_s = (0..(root.len as usize))
        .filter(|&i| {
            let m = root.mods[i];
            mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0
        })
        .count() as u8;
    if open_s == 0 && open_p > 0 {
        warnings.push(format!(
            "{max_s}/{max_s} Suffixes full — NO Sinistral Omen needed for Prefix Exalt/Desecrate!"
        ));
    }
    if open_p == 0 && open_s > 0 {
        warnings.push(format!(
            "{max_p}/{max_p} Prefixes full — NO Dextral Omen needed for Suffix Exalt/Desecrate!"
        ));
    }
    if open_s == 0 && unfrac_s == 0 {
        warnings.push(format!(
            "{max_s}/{max_s} Suffixes Fractured — Essence of Horror / Suffix Essences are impossible!"
        ));
    } else if open_s == 0
        && unfrac_s > 0
        && !crafted_at_cap
        && matches!(meta.slot_id, SLOT_BOOTS | SLOT_GLOVES)
        && matches!(slot_key, "Boots (INT)" | "Gloves (INT)")
    {
        warnings.push(format!(
            "{max_s}/{max_s} Suffixes full — Essence of Horror needs NO Dextral Crystallisation!"
        ));
    }
    if open_p == 0 && unfrac_p == 0 {
        warnings.push(format!(
            "{max_p}/{max_p} Prefixes Fractured — Prefix Essences are impossible!"
        ));
    }
    let is_atk_wep = is_attack_weapon_slot(meta.slot_id);
    let is_iron_armour = cat == CAT_ARMOUR
        && meta.slot_id != SLOT_FOCUS
        && (meta.base_es > 0 || meta.base_ev > 0 || meta.base_ar > 0);
    let eff_iron_socks = meta.sockets.saturating_sub(meta.astrids_rune_sockets);
    let perf_pct = iron_rune_pct_per_socket(false, !is_atk_wep && root.has_horror(), true);
    let already_perf_runes = if is_atk_wep {
        meta.weapon_rune_phys_inc >= (eff_iron_socks as i32) * PERFECT_IRON_RUNE_PCT
    } else {
        meta.actual_rune_es_inc >= (eff_iron_socks as i32) * perf_pct
    };
    if (is_iron_armour || is_atk_wep)
        && eff_iron_socks >= 1
        && !already_perf_runes
        && cur_val_d >= 5.0
        && let (Some(gir), Some(mwr), Some(pir)) = (
            prices.price_chaos("Greater Iron Rune"),
            prices.price_chaos("Masterwork Rune"),
            prices.price_chaos("Perfect Iron Rune"),
        )
    {
        let mw_c = gir + mwr;
        let perf_c = pir;
        if perf_c - mw_c >= 3.0 {
            let save_d = (perf_c - mw_c) * (eff_iron_socks as f64) / prices.effective_cpd();
            warnings.push(format!(
                "MASTERWORK RUNE ARBITRAGE: Socket Greater Iron Rune + Masterwork Rune ({mw_c:.1}c/ea vs {perf_c:.1}c Perfect Iron) — saves ~{save_d:.2}d on {eff_iron_socks}S!"
            ));
        }
    }
    if has_fm_veiled {
        warnings.push("Pending Forgemark/Bloodmark veil — NOT fractured yet! Annul, Chaos, Essence, or 6-mod Desecrate CAN delete it; unveil at Reforging Bench first unless stacking another Forgemark.".into());
    }
    if unk_weights > 0 {
        warnings.push(format!(
            "poe2db.tw marks {unk_weights} mod tiers as weight=unknown on {slot_key} — solver uses uniform prior weights."
        ));
    }
    warnings
}

#[cfg(test)]
mod target_highlight_tests {
    use super::*;

    #[test]
    fn forgemark_target_highlights_t5_crafted_chaos_over_t3_fire_res() {
        let clip = "\
Item Class: Boots
Rarity: Rare
Dusk Spark
Sekhema Sandals
--------
Energy Shield: 209 (augmented)
--------
Requires: Level 80, 108 Int
--------
Sockets: S
--------
Item Level: 80
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
95(92-100)% increased Energy Shield
{ Prefix Modifier \"Virile\" (Tier: 2) — Life }
+127(120-139) to maximum Life
{ Desecrated Prefix Modifier \"Shining\" (Tier: 7) — Energy Shield }
+15(10-17) to maximum Energy Shield
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+31(31-35)% to Fire Resistance
{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Elemental, Lightning, Resistance }
+40(36-40)% to Lightning Resistance
{ Crafted Suffix Modifier \"of Banishment\" (Tier: 5) — Chaos, Resistance }
+9(8-11)% to Chaos Resistance
";
        let parsed = parse_poe2_item(clip, &crate::poe2db::Poe2Db::empty()).expect("parse Dusk Spark");
        let (_root, meta) = state_from_parsed(&parsed);
        let raw_lines = vec![RawRankedLine {
            action: "Bloodvial of Eldra".into(),
            kind: "ELDRA".into(),
            cost_d: 0.3,
            ev_d: 1.0,
            floor_ev_d: Some(0.5),
            gain_d: 0.7,
            exp_total_spend_d: Some(0.3),
            std_d: Some(0.2),
            outcomes: Vec::new(),
            target_mods: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        }];
        let (_slots, ranked) = build_visual_plan(&parsed, &meta, &raw_lines, 23.0, 2.0);
        assert_eq!(ranked.len(), 1);
        assert!(
            ranked[0].target_mod_text.contains("Chaos") && ranked[0].target_mod_text.contains("T5"),
            "Bloodvial target highlight must pick T5 Crafted +9% Chaos Res (matching orbs::emit_forgemarks), got: {}",
            ranked[0].target_mod_text
        );
    }

    #[test]
    fn conditional_alloy_and_defensive_crit_essence_never_inflate_offensive_features() {
        // Adaptive Alloy (Gloves) — conditional Runic Ward Attack Speed must NOT map to unconditional AttackSpeed
        let (fam_as, _) = classify_universal_mod(
            1,
            "(10—15)% increased attack speed while missing runic ward",
            "IncreasedAttackSpeed",
            1,
            13,
            "Gloves (STR/INT)",
        );
        assert_eq!(fam_as, "Dead_S", "Adaptive Alloy Runic Ward AS must not map to AttackSpeed");

        // Adaptive Alloy (Weapon/Prefix) — conditional Runic Ward Extra Fire must NOT map to SpellDmg
        let (fam_ef, _) = classify_universal_mod(
            0,
            "gain (21—26)% of damage as extra fire damage while you are missing runic ward",
            "FireDamage",
            1,
            24,
            "Wand",
        );
        assert_eq!(fam_ef, "Dead_P", "Adaptive Alloy Runic Ward extra fire must not map to SpellDmg");

        // Perfect Essence of Seeking (Armour) — defensive reduced crit dmg taken must NOT map to offensive CritMulti
        let (fam_cm, _) = classify_universal_mod(
            1,
            "hits against you have (40—50)% reduced critical damage bonus",
            "ReducedExtraDamageFromCriticals",
            1,
            45,
            "Body Armour (INT)",
        );
        assert_eq!(fam_cm, "Dead_S", "Essence of Seeking defensive crit reduction must not map to CritMulti");

        // Genuine unconditional mods MUST still classify normally
        assert_eq!(
            classify_universal_mod(1, "13% increased attack speed", "IncreasedAttackSpeed", 1, 13, "Gloves (STR/INT)").0,
            "AttackSpeed"
        );
        assert_eq!(
            classify_universal_mod(0, "gain 15% of damage as extra cold damage", "ExtraCold", 1, 15, "Wand").0,
            "SpellDmg"
        );
        assert_eq!(
            classify_universal_mod(1, "+35% to critical damage bonus", "CriticalStrikeMultiplier", 1, 35, "Gloves (STR/INT)").0,
            "CritMulti"
        );
    }

    #[test]
    fn hybrid_skill_level_mod_extracts_skill_clause_not_preceding_stat_value() {
        // Celestial Alloy on Wand: `+(142—188) to maximum Mana+1 to Level of all Spell Skills`
        // Passing midpoint `165` from the Mana clause MUST extract `+1` Spell Skills, NEVER `+165`!
        let (fam, val) = classify_universal_mod(
            0,
            "+(142—188) to maximum mana+1 to level of all spell skills",
            "IncreasedMana",
            1,
            165,
            "Wand",
        );
        assert_eq!(fam, "SpellSkills");
        assert_eq!(val, 1, "hybrid Mana + +1 Spell Skills must extract 1, not Mana midpoint 165");

        // Multi-line hybrid with range `(1—2)`
        let (fam2, val2) = classify_universal_mod(
            0,
            "+(80—100) to maximum life + +(1—2) to level of all minion skills",
            "MinionSkills",
            1,
            90,
            "Sceptre",
        );
        assert_eq!(fam2, "MinionSkills");
        assert!(val2 <= 2, "hybrid Life + +(1-2) Minion Skills must extract <= 2, got {val2}");

        // Pure +5 Spell Skills mod still extracts 5
        let (fam3, val3) = classify_universal_mod(
            0,
            "+5 to level of all spell skills",
            "SpellSkills",
            1,
            5,
            "Wand",
        );
        assert_eq!(fam3, "SpellSkills");
        assert_eq!(val3, 5);
    }

    #[test]
    fn normal_item_implicit_block_never_parsed_as_explicit_prefix() {
        let clip = concat!(
            "Item Class: Two Hand Swords\n",
            "Rarity: Normal\n",
            "Greatsword\n",
            "--------\n",
            "Physical Damage: 58-107\n",
            "Critical Hit Chance: 5.00%\n",
            "Attacks per Second: 1.25\n",
            "--------\n",
            "Requires: Level 72, 163 Str\n",
            "--------\n",
            "Item Level: 82\n",
            "--------\n",
            "{ Implicit Modifier — Attack }\n",
            "25% increased Melee Strike Range with this weapon\n",
        );
        let parsed = parse_poe2_item(clip, &crate::poe2db::Poe2Db::empty())
            .expect("parse Normal Greatsword");
        assert!(
            parsed.mods.is_empty(),
            "Normal item implicit must NEVER be parsed as an explicit P/S mod, got: {:?}",
            parsed.mods
        );
        assert_eq!(
            parsed.implicits.len(),
            1,
            "Normal Greatsword must preserve its 1 implicit, got: {:?}",
            parsed.implicits
        );
        assert!(parsed.implicits[0].contains("Melee Strike Range"));

        // Also verify plain-fallback non-explicit block guard on a Rare item with an
        // `{ Implicit Modifier }` block and plain explicit mod after `--------`.
        let rare_mixed = concat!(
            "Item Class: Two Hand Swords\n",
            "Rarity: Rare\n",
            "Doom Edge\n",
            "Greatsword\n",
            "--------\n",
            "Item Level: 82\n",
            "--------\n",
            "{ Implicit Modifier — Attack }\n",
            "25% increased Melee Strike Range with this weapon\n",
            "--------\n",
            "+42% to Fire Resistance\n",
        );
        let parsed_rare = parse_poe2_item(rare_mixed, &crate::poe2db::Poe2Db::empty())
            .expect("parse mixed Rare Greatsword");
        assert_eq!(parsed_rare.implicits.len(), 1);
        assert_eq!(
            parsed_rare.mods.len(),
            1,
            "Only the post-separator explicit Fire Resistance should be parsed, got: {:?}",
            parsed_rare.mods
        );
        assert!(parsed_rare.mods[0].text.contains("Fire Resistance"));
    }

    #[test]
    fn behemoth_grip_3_fractured_suffixes_blocks_horror_and_suppresses_bogus_warning() {
        let behemoth_grip = concat!(
            "Item Class: Gloves\n",
            "Rarity: Rare\n",
            "Behemoth Grip\n",
            "Vaal Gloves\n",
            "--------\n",
            "Quality: +20% (augmented)\n",
            "Energy Shield: 245 (augmented)\n",
            "--------\n",
            "Sockets: S S\n",
            "--------\n",
            "Item Level: 82\n",
            "--------\n",
            "{ Prefix Modifier \"Incandescent\" (Tier: 1) }\n",
            "+48 to maximum Energy Shield\n",
            "{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
            "95% increased Energy Shield\n",
            "{ Fractured Suffix Modifier \"of the Walrus\" (Tier: 2) }\n",
            "+33% to Cold Resistance\n",
            "{ Fractured Suffix Modifier \"of the Tempest\" (Tier: 2) }\n",
            "+34% to Lightning Resistance\n",
            "{ Fractured Suffix Modifier \"of the Genius\" (Tier: 2) }\n",
            "+25 to Intelligence\n",
            "--------\n",
            "Fractured Item\n",
        );

        let pdb = crate::poe2db::Poe2Db::empty();
        let parsed = parse_poe2_item(behemoth_grip, &pdb).expect("parse Behemoth Grip");
        assert_eq!(parsed.slot_key, "Gloves (INT)");
        let frac_suffixes = parsed
            .mods
            .iter()
            .filter(|m| m.side == "suffix" && m.fractured)
            .count();
        assert_eq!(frac_suffixes, 3, "all 3 suffixes must parse as fractured");

        let (root, meta) = state_from_parsed(&parsed);
        let prices = SolverPrices::test_fixture()
            .with_price("Essence of Horror", 6.0)
            .with_price("Omen of Dextral Crystallisation", 10.0)
            .with_price("Omen of Sinistral Crystallisation", 6.0);
        let warnings = build_item_warnings(&parsed.slot_key, &root, &meta, 0, 0, &prices, 0);
        assert!(
            !warnings
                .iter()
                .any(|w| w.contains("needs NO Dextral Crystallisation")),
            "3/3 fractured suffixes MUST NOT emit bogus 'needs NO Dextral Crystallisation' warning, got: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w
                == "3/3 Suffixes Fractured — Essence of Horror / Suffix Essences are impossible!"),
            "3/3 fractured suffixes MUST emit explicit fractured-suffix warning, got: {warnings:?}"
        );

        let mut engine = crate::CraftSolverEngine::from_parts(None, pdb.clone(), prices);
        let lm = engine
            .list_legal_moves(behemoth_grip)
            .expect("list_legal_moves on Behemoth Grip");
        assert!(
            !lm.legal_moves
                .iter()
                .any(|m| m.name.to_ascii_lowercase().contains("essence of horror")),
            "Essence of Horror must NOT appear in legal_moves when 3/3 suffixes are fractured: {:?}",
            lm.legal_moves
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
        );
        assert!(
            lm.illegal_reasons
                .iter()
                .any(|b| b.category.contains("Essence of Horror")),
            "legal_moves.illegal_reasons should explain why Suffix Essences / Essence of Horror are blocked: {:?}",
            lm.illegal_reasons
        );

        // Symmetric check: 3/3 fractured prefixes emits the prefix fractured warning.
        let frac_prefixes = concat!(
            "Item Class: Gloves\n",
            "Rarity: Rare\n",
            "Stone Hold\n",
            "Vaal Gloves\n",
            "--------\n",
            "Sockets: S S\n",
            "--------\n",
            "Item Level: 82\n",
            "--------\n",
            "{ Fractured Prefix Modifier \"Incandescent\" (Tier: 1) }\n",
            "+48 to maximum Energy Shield\n",
            "{ Fractured Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
            "95% increased Energy Shield\n",
            "{ Fractured Prefix Modifier \"Seraphim's\" (Tier: 1) }\n",
            "42% increased Energy Shield\n",
            "+30 to Stun Threshold\n",
            "{ Suffix Modifier \"of the Walrus\" (Tier: 2) }\n",
            "+33% to Cold Resistance\n",
            "--------\n",
            "Fractured Item\n",
        );
        let parsed_p = parse_poe2_item(frac_prefixes, &pdb).expect("parse 3x fractured prefix gloves");
        let (root_p, meta_p) = state_from_parsed(&parsed_p);
        let warns_p = build_item_warnings(
            &parsed_p.slot_key,
            &root_p,
            &meta_p,
            0,
            0,
            &SolverPrices::test_fixture(),
            0,
        );
        assert!(
            warns_p
                .iter()
                .any(|w| w == "3/3 Prefixes Fractured — Prefix Essences are impossible!"),
            "3/3 fractured prefixes must emit explicit fractured-prefix warning, got: {warns_p:?}"
        );
    }
}
