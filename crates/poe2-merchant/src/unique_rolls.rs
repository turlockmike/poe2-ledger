//! High-roll Unique item analysis for PoE2 1.0 (`Rarity: Unique`).
//!
//! Prevents merchant repricing and craft-stash triage from blindly undercutting
//! high-roll or high-variance Unique items down to the `poe.ninja` floor price.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Embedded PoE2 1.0.1 unique Divine-orb & variant catalog generated directly from
/// `pob2-ggpk` (`Mods.datc64` + `stat_descriptions.csd`).
const UNIQUE_DIVINE_RULES_JSON: &str = include_str!("../../../data/unique_divine_rules_1_0.json");

#[derive(Default, Deserialize)]
struct RawUniqueDivineRules {
    #[serde(default)]
    divine_rerolls_mod_identity: HashMap<String, Vec<String>>,
    #[serde(default)]
    variant_uniques: Vec<String>,
}

struct UniqueDivineIndex {
    divine_rerolls: HashMap<String, Vec<String>>,
    variant_names: HashSet<String>,
}

fn unique_divine_index() -> &'static UniqueDivineIndex {
    static INDEX: OnceLock<UniqueDivineIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let raw: RawUniqueDivineRules =
            serde_json::from_str(UNIQUE_DIVINE_RULES_JSON).unwrap_or_default();
        let divine_rerolls = raw
            .divine_rerolls_mod_identity
            .into_iter()
            .map(|(k, v)| (normalize_unique_name(&k), v))
            .collect();
        let variant_names = raw
            .variant_uniques
            .into_iter()
            .map(|n| normalize_unique_name(&n))
            .collect();
        UniqueDivineIndex {
            divine_rerolls,
            variant_names,
        }
    })
}

/// Known high-variance PoE2 1.0 Unique items whose value depends heavily on
/// explicit rolls, socket counts, or variable keystone/skill outcomes.
///
/// Supplemented automatically by `data/unique_divine_rules_1_0.json` (generated from
/// `Mods.datc64` + `stat_descriptions.csd`), which covers all variant-pool and
/// Divine-identity-rerolling Uniques such as `Mageblood` and `Pale Sovereign's Demand`.
pub const ROLL_SENSITIVE_UNIQUES: &[&str] = &[
    "Ventor's Gamble",
    "Bones of Ullr",
    "Constricting Command",
    "The Hammer of Faith",
    "Astramentis",
    "Ingenuity",
    "Morior Invictus",
    "Against the Darkness",
    "Megalomaniac",
    "Prism of Belief",
    "Heart of the Well",
    "Headhunter",
    "Rite of Passage",
    "Temporalis",
    "Alpha's Howl",
    "The Adorned",
    "Kalandra's Touch",
    "Polcirkeln",
    "Dream Fragments",
    "Hand of Wisdom and Action",
    "Greentusk",
];

/// Parsed roll percentile for a single explicit modifier line on a Unique item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UniqueModRoll {
    pub line: String,
    pub rolled_value: f64,
    pub min: f64,
    pub max: f64,
    pub percentile: f64,
}

/// Summary of explicit roll quality on a `Rarity: Unique` PoE2 item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UniqueRollReport {
    pub name: String,
    pub base_type: String,
    pub roll_pct: f64,
    pub max_mod_pct: f64,
    pub range_mod_count: usize,
    pub is_roll_sensitive_unique: bool,
    pub is_high_roll: bool,
    /// True when client `Mods.datc64` + `stat_descriptions.csd` prove that using a Divine Orb on
    /// this Unique rerolls discrete identity-selecting modifier stats (`lo < hi`), wiping chosen
    /// Legacy / Affinity / Ring-radius / Keystone / Leader mods alongside numeric rolls.
    #[serde(default)]
    pub divine_rerolls_mod_identity: bool,
    /// Client `Mods.datc64` provenance entries for `divine_rerolls_mod_identity`.
    #[serde(default)]
    pub divine_reroll_sources: Vec<String>,
    /// Actionable warning emitted when `divine_rerolls_mod_identity` is true.
    #[serde(default)]
    pub divine_warning: Option<String>,
    #[serde(default)]
    pub mod_rolls: Vec<UniqueModRoll>,
}

/// Normalize apostrophes and outer whitespace for case-insensitive Unique name comparison.
fn normalize_unique_name(name: &str) -> String {
    name.trim()
        .replace(['\u{2019}', '\u{2018}', '`'], "'")
        .to_ascii_lowercase()
}

/// Return client `Mods.datc64` provenance lines if Divining `name` rerolls discrete
/// identity-selecting modifier stats (e.g. `Mageblood`, `Pale Sovereign's Demand`,
/// `Controlled Metamorphosis`, `Flesh Crucible`, `Heroic Tragedy`, `Undying Hate`).
pub fn divine_rerolls_mod_identity_sources(name: &str) -> &'static [String] {
    let norm = normalize_unique_name(name);
    if norm.is_empty() {
        return &[];
    }
    unique_divine_index()
        .divine_rerolls
        .get(&norm)
        .map_or(&[], Vec::as_slice)
}

/// Returns `true` if `name` matches one of PoE2 1.0's high-variance [`ROLL_SENSITIVE_UNIQUES`]
/// or any variant-pool / Divine-identity-rerolling Unique from `unique_divine_rules_1_0.json`.
pub fn is_roll_sensitive_unique_name(name: &str) -> bool {
    let norm = normalize_unique_name(name);
    if norm.is_empty() {
        return false;
    }
    let idx = unique_divine_index();
    idx.variant_names.contains(&norm)
        || idx.divine_rerolls.contains_key(&norm)
        || ROLL_SENSITIVE_UNIQUES
            .iter()
            .any(|&u| normalize_unique_name(u) == norm)
}

/// Parse a leading signed decimal number from `s`, returning `(value, rest)`.
fn parse_signed_number_prefix(s: &str) -> Option<(f64, &str)> {
    let trimmed = s.trim_start();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0usize;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let num_start = i;
    let mut saw_dot = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            i += 1;
        } else if bytes[i] == b'.' && !saw_dot {
            saw_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if i == num_start || (i == num_start + 1 && saw_dot) {
        return None;
    }
    let val = trimmed[..i].parse::<f64>().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some((val, &trimmed[i..]))
}

/// Parse a parenthetical `(min-max)` / `(min–max)` / `(min—max)` range, supporting negative
/// bounds (e.g. `(-25-25)`, `(-25--10)`) and decimals (e.g. `(1.5-3)`).
fn parse_paren_range(inner: &str) -> Option<(f64, f64)> {
    let (lo_raw, rest) = parse_signed_number_prefix(inner)?;
    let rest = rest.trim_start();
    let sep_len = if rest.starts_with('-') {
        1
    } else if rest.starts_with('\u{2013}') {
        '\u{2013}'.len_utf8()
    } else if rest.starts_with('\u{2014}') {
        '\u{2014}'.len_utf8()
    } else {
        return None;
    };
    let after_sep = &rest[sep_len..];
    let (hi_raw, tail) = parse_signed_number_prefix(after_sep)?;
    if !tail.trim().is_empty() {
        return None;
    }
    let (lo, hi) = if lo_raw <= hi_raw {
        (lo_raw, hi_raw)
    } else {
        (hi_raw, lo_raw)
    };
    if (hi - lo).abs() <= 1e-9 {
        return None;
    }
    Some((lo, hi))
}

/// Extract the signed rolled value immediately preceding an opening parenthesis at byte index `open`.
fn parse_rolled_value_before_paren(line: &str, open: usize) -> Option<f64> {
    let bytes = line.as_bytes();
    let mut end = open;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    let mut saw_dot = false;
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_digit() {
            start -= 1;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
            start -= 1;
        } else {
            break;
        }
    }
    if start == end {
        return None;
    }
    // Include leading '+' or '-' sign when it immediately prefixes this number.
    if start > 0 && (bytes[start - 1] == b'+' || bytes[start - 1] == b'-') {
        let sign_is_standalone = start == 1
            || bytes[start - 2].is_ascii_whitespace()
            || matches!(bytes[start - 2], b':' | b'(' | b',');
        if sign_is_standalone {
            start -= 1;
        }
    }
    let val = line[start..end].parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

/// Parse all `val(min-max)` occurrences on a single modifier line.
///
/// Handles negative ranges (`-10(-25-25)`), decimal ranges (`2.4(1.5-3)`),
/// Unicode en/em dashes (`15(10–20)`), and multi-range lines
/// (`Adds 10(8-12) to 25(20-30) Fire Damage`).
pub fn parse_mod_roll_ranges(line: &str) -> Vec<(f64, f64, f64)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while cursor < line.len() {
        let Some(rel_open) = line[cursor..].find('(') else {
            break;
        };
        let open = cursor + rel_open;
        let Some(rel_close) = line[open + 1..].find(')') else {
            break;
        };
        let close = open + 1 + rel_close;
        let inner = &line[open + 1..close];
        if let Some((lo, hi)) = parse_paren_range(inner)
            && let Some(val) = parse_rolled_value_before_paren(line, open)
        {
            out.push((val, lo, hi));
        }
        cursor = close + 1;
    }
    out
}

/// Compute clamped `[0.0, 100.0]` percentile for `val` inside `[min, max]`.
pub fn roll_percentile(val: f64, min: f64, max: f64) -> f64 {
    let span = max - min;
    if !val.is_finite() || !span.is_finite() || span.abs() <= 1e-9 {
        return 0.0;
    }
    ((val - min) / span).clamp(0.0, 1.0) * 100.0
}

fn is_non_explicit_metadata_line(line: &str) -> bool {
    let low = line.to_ascii_lowercase();
    low.starts_with("item class:")
        || low.starts_with("rarity:")
        || low.starts_with("item level:")
        || low.starts_with("requires:")
        || low.starts_with("quality:")
        || low.starts_with("sockets:")
        || low.starts_with("armour:")
        || low.starts_with("evasion rating:")
        || low.starts_with("energy shield:")
        || low.starts_with("spirit:")
        || low.starts_with("block chance:")
        || low.starts_with("physical damage:")
        || low.starts_with("elemental damage:")
        || low.starts_with("chaos damage:")
        || low.starts_with("critical hit chance:")
        || low.starts_with("attacks per second:")
        || low.starts_with("weapon range:")
        || low.starts_with("radius:")
        || low.starts_with("note:")
        || low.starts_with("place into ")
        || low.starts_with("right click ")
        || low.starts_with("bonded:")
        || matches!(
            low.as_str(),
            "corrupted" | "unidentified" | "mirrored" | "split" | "sanctified" | "fractured item"
        )
}

fn is_non_explicit_tagged_line(line: &str) -> bool {
    let low = line.to_ascii_lowercase();
    low.ends_with("(implicit)")
        || low.ends_with("(rune)")
        || low.ends_with("(enchant)")
        || low.ends_with("(augmented)")
}

/// Extract `(name, base_type, explicit_mod_lines)` from PoE2 clipboard text for a `Rarity: Unique`
/// item. Returns `None` for non-Unique items.
pub(crate) fn extract_unique_header_and_explicit_lines(
    item_text: &str,
) -> Option<(String, String, Vec<String>)> {
    let clean = item_text.strip_prefix('\u{FEFF}').unwrap_or(item_text);
    let sections: Vec<Vec<&str>> = clean
        .split("--------")
        .map(|sec| {
            sec.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|sec| !sec.is_empty())
        .collect();
    if sections.is_empty() {
        return None;
    }

    // Header is the first section containing `Rarity: Unique`.
    let header_idx = sections.iter().position(|sec| {
        sec.iter().any(|l| {
            l.strip_prefix("Rarity:")
                .is_some_and(|r| r.trim().eq_ignore_ascii_case("unique"))
        })
    })?;

    let header = &sections[header_idx];
    let rarity_pos = header
        .iter()
        .position(|l| l.starts_with("Rarity:"))
        .unwrap_or(0);
    let title_lines: Vec<&str> = header[rarity_pos + 1..]
        .iter()
        .copied()
        .filter(|l| !l.starts_with("Item Class:"))
        .collect();
    let name = title_lines.first().copied().unwrap_or("").to_string();
    let base_type = title_lines
        .get(1)
        .copied()
        .or_else(|| title_lines.first().copied())
        .unwrap_or("")
        .to_string();

    let mut explicit_lines: Vec<String> = Vec::new();
    for sec in sections.iter().skip(header_idx + 1) {
        // Skip purely metadata/property sections (Item Level, Requirements, Defences, etc.)
        let non_brace: Vec<&str> = sec
            .iter()
            .copied()
            .filter(|l| !(l.starts_with('{') && l.ends_with('}')))
            .collect();
        if non_brace.is_empty() {
            continue;
        }
        if non_brace.iter().all(|l| is_non_explicit_metadata_line(l)) {
            continue;
        }
        if non_brace.iter().all(|l| is_non_explicit_tagged_line(l)) {
            continue;
        }

        let mut skip_under_header = false;
        for &ln in sec {
            if ln.starts_with('{') && ln.ends_with('}') {
                let low = ln.to_ascii_lowercase();
                skip_under_header = low.contains("implicit")
                    || low.contains("enchant")
                    || low.contains("rune")
                    || low.contains("socketed");
                continue;
            }
            if skip_under_header
                || is_non_explicit_metadata_line(ln)
                || is_non_explicit_tagged_line(ln)
            {
                continue;
            }
            explicit_lines.push(ln.to_string());
        }
    }

    Some((name, base_type, explicit_lines))
}

/// Analyze explicit modifier roll percentiles for a `Rarity: Unique` PoE2 item.
///
/// Returns `None` if `item_text` is not a `Rarity: Unique` item.
pub fn analyze_unique_rolls(item_text: &str) -> Option<UniqueRollReport> {
    let (name, base_type, explicit_lines) = extract_unique_header_and_explicit_lines(item_text)?;
    let mut mod_rolls: Vec<UniqueModRoll> = Vec::new();

    for line in explicit_lines {
        let ranges = parse_mod_roll_ranges(&line);
        if ranges.is_empty() {
            continue;
        }
        let n = ranges.len() as f64;
        let avg_pct = ranges
            .iter()
            .map(|&(v, lo, hi)| roll_percentile(v, lo, hi))
            .sum::<f64>()
            / n;
        let avg_val = ranges.iter().map(|&(v, _, _)| v).sum::<f64>() / n;
        let avg_min = ranges.iter().map(|&(_, lo, _)| lo).sum::<f64>() / n;
        let avg_max = ranges.iter().map(|&(_, _, hi)| hi).sum::<f64>() / n;
        mod_rolls.push(UniqueModRoll {
            line,
            rolled_value: avg_val,
            min: avg_min,
            max: avg_max,
            percentile: avg_pct,
        });
    }

    let range_mod_count = mod_rolls.len();
    let roll_pct = if range_mod_count > 0 {
        mod_rolls.iter().map(|m| m.percentile).sum::<f64>() / (range_mod_count as f64)
    } else {
        0.0
    };
    let max_mod_pct = mod_rolls
        .iter()
        .map(|m| m.percentile)
        .fold(0.0f64, f64::max);
    let is_roll_sensitive_unique = is_roll_sensitive_unique_name(&name);
    let divine_reroll_sources = divine_rerolls_mod_identity_sources(&name).to_vec();
    let divine_rerolls_mod_identity = !divine_reroll_sources.is_empty();
    let divine_warning = divine_rerolls_mod_identity.then(|| {
        format!(
            "DO NOT Divine {name}: Divine Orb rerolls discrete modifier identity ({}) alongside numeric rolls.",
            divine_reroll_sources.join(", ")
        )
    });
    let is_high_roll = (range_mod_count >= 2 && roll_pct >= 78.0)
        || (range_mod_count >= 1 && max_mod_pct >= 90.0)
        || is_roll_sensitive_unique;

    Some(UniqueRollReport {
        name,
        base_type,
        roll_pct,
        max_mod_pct,
        range_mod_count,
        is_roll_sensitive_unique,
        is_high_roll,
        divine_rerolls_mod_identity,
        divine_reroll_sources,
        divine_warning,
        mod_rolls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_unique_items_return_none() {
        let rare = "Item Class: Boots\nRarity: Rare\nGrim Tread\nSekhema Sandals\n--------\nItem Level: 82\n--------\n35(35-35)% increased Movement Speed\n+48(40-50) to maximum Energy Shield";
        assert!(analyze_unique_rolls(rare).is_none());
    }

    #[test]
    fn parses_negative_decimal_unicode_and_multi_range_unique_mods() {
        let txt = "\
Item Class: Rings
Rarity: Unique
Ventor's Gamble
Gold Ring
--------
Item Level: 82
--------
{ Implicit Modifier }
15(6-15)% increased Rarity of Items found (implicit)
--------
+65(0-80) to maximum Life
+22(-25-25)% to Fire Resistance
-5(-25–25)% to Cold Resistance
2.7(1.5-3)% increased Spirit
Adds 11(8-12) to 28(20-30) Fire Damage";

        let rep = analyze_unique_rolls(txt).expect("parse unique");
        assert_eq!(rep.name, "Ventor's Gamble");
        assert_eq!(rep.base_type, "Gold Ring");
        assert!(rep.is_roll_sensitive_unique);
        assert!(rep.is_high_roll);
        // Implicit line MUST be excluded; 5 explicit lines parsed
        assert_eq!(rep.range_mod_count, 5);

        // +65(0-80) -> 81.25%
        assert!((rep.mod_rolls[0].percentile - 81.25).abs() < 1e-6);
        // +22(-25-25) -> (47 / 50) * 100 = 94.0%
        assert!((rep.mod_rolls[1].percentile - 94.0).abs() < 1e-6);
        // -5(-25–25) -> (20 / 50) * 100 = 40.0%
        assert!((rep.mod_rolls[2].percentile - 40.0).abs() < 1e-6);
        // 2.7(1.5-3) -> (1.2 / 1.5) * 100 = 80.0%
        assert!((rep.mod_rolls[3].percentile - 80.0).abs() < 1e-6);
        // Adds 11(8-12) to 28(20-30) -> avg(75%, 80%) = 77.5%
        assert!((rep.mod_rolls[4].percentile - 77.5).abs() < 1e-6);

        assert!((rep.max_mod_pct - 94.0).abs() < 1e-6);
        let expected_avg = (81.25 + 94.0 + 40.0 + 80.0 + 77.5) / 5.0;
        assert!((rep.roll_pct - expected_avg).abs() < 1e-6);
    }

    #[test]
    fn high_roll_thresholds_trigger_on_avg_78_max_90_or_roll_sensitive_name() {
        // 1) Generic unique with low/mid rolls -> is_high_roll == false
        let low_txt = "\
Item Class: Boots
Rarity: Unique
Wanderlust
Wrapped Sandals
--------
Item Level: 70
--------
+15(10-20) to maximum Energy Shield
20(15-25)% increased Movement Speed";
        let low = analyze_unique_rolls(low_txt).unwrap();
        assert!(!low.is_roll_sensitive_unique);
        assert_eq!(low.range_mod_count, 2);
        assert!((low.roll_pct - 50.0).abs() < 1e-6);
        assert!(!low.is_high_roll);

        // 2) Generic unique with >=2 mods and avg >= 78% (both 80%) -> is_high_roll == true
        let avg_hi_txt = "\
Item Class: Boots
Rarity: Unique
Wanderlust
Wrapped Sandals
--------
Item Level: 70
--------
+18(10-20) to maximum Energy Shield
23(15-25)% increased Movement Speed";
        let avg_hi = analyze_unique_rolls(avg_hi_txt).unwrap();
        assert!((avg_hi.roll_pct - 80.0).abs() < 1e-6);
        assert!((avg_hi.max_mod_pct - 80.0).abs() < 1e-6);
        assert!(avg_hi.is_high_roll);

        // 3) Generic unique with 1 mod >= 90% (even if another mod is 10%) -> is_high_roll == true
        let peak_hi_txt = "\
Item Class: Boots
Rarity: Unique
Wanderlust
Wrapped Sandals
--------
Item Level: 70
--------
+19(10-20) to maximum Energy Shield
16(15-25)% increased Movement Speed";
        let peak_hi = analyze_unique_rolls(peak_hi_txt).unwrap();
        assert!((peak_hi.max_mod_pct - 90.0).abs() < 1e-6);
        assert!(peak_hi.roll_pct < 78.0);
        assert!(peak_hi.is_high_roll);

        // 4) Roll-sensitive unique without Ctrl+Alt+C ranges still triggers is_high_roll == true
        let sensitive_txt = "\
Item Class: Amulets
Rarity: Unique
Astramentis
Stellar Amulet
--------
Item Level: 82
--------
+95 to all Attributes";
        let sens = analyze_unique_rolls(sensitive_txt).unwrap();
        assert_eq!(sens.range_mod_count, 0);
        assert!(sens.is_roll_sensitive_unique);
        assert!(sens.is_high_roll);
    }

    #[test]
    fn reduced_magnitude_positive_range_scores_higher_magnitude_near_100() {
        let txt = "\
Item Class: Helmets
Rarity: Unique
Alpha’s Howl
Armoured Cap
--------
Item Level: 82
--------
19(10-20)% reduced Spirit Reservation of Skills";
        let rep = analyze_unique_rolls(txt).unwrap();
        assert!(rep.is_roll_sensitive_unique);
        assert!((rep.roll_pct - 90.0).abs() < 1e-6);
        assert!(rep.is_high_roll);
        assert!(!rep.divine_rerolls_mod_identity);
        assert!(rep.divine_warning.is_none());
    }

    #[test]
    fn divine_identity_reroll_uniques_flagged_from_client_data() {
        let mb = "\
Item Class: Belts
Rarity: Unique
Mageblood
Utility Belt
--------
Item Level: 82
--------
Has 2 Charm Slots (implicit)
--------
20% of Flask Recovery applied Instantly
All Mage's Legacies have 36(25-50)% increased effect per duplicate Mage's Legacy you have
Legacy of Basalt
Legacy of Gold
Legacy of Bismuth
Legacy of Gold";
        let rep = analyze_unique_rolls(mb).expect("parse mageblood");
        assert!(rep.is_roll_sensitive_unique);
        assert!(rep.is_high_roll);
        assert!(rep.divine_rerolls_mod_identity);
        assert_eq!(rep.divine_reroll_sources.len(), 4);
        assert!(rep
            .divine_warning
            .as_deref()
            .is_some_and(|w| w.contains("DO NOT Divine Mageblood")));

        let psd = "\
Item Class: Jewels
Rarity: Unique
Pale Sovereign's Demand
Diamond
--------
Item Level: 82
--------
Grants Moderate Resilience Affinity
Grants Greater Resilience Affinity";
        let rep_psd = analyze_unique_rolls(psd).expect("parse pale sovereign");
        assert!(rep_psd.is_roll_sensitive_unique);
        assert!(rep_psd.divine_rerolls_mod_identity);
        assert_eq!(rep_psd.divine_reroll_sources.len(), 3);

        // Fixed-identity Uniques (e.g. Ventor's Gamble, Prism of Belief) must NOT be flagged.
        assert!(divine_rerolls_mod_identity_sources("Ventor's Gamble").is_empty());
        assert!(divine_rerolls_mod_identity_sources("Prism of Belief").is_empty());
        assert!(!divine_rerolls_mod_identity_sources("Controlled Metamorphosis").is_empty());
        assert!(!divine_rerolls_mod_identity_sources("Undying Hate").is_empty());
    }
}
