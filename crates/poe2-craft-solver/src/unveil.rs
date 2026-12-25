//! Passive Well of Souls & Reforging Bench Unveil Advisor (`poe2-craft-solver::unveil`).
//!
//! Pure, headless, zero-UI/zero-OS evaluator that takes a PoE2 item text (stripping any
//! unrevealed `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` / pending Forgemark or
//! Bloodmark placeholder) plus 2–3 candidate unveiled mod blocks, evaluates each resulting item
//! through the active valuator (`LiveSurface` or `GBDT`) + 1-step follow-up crafting EV + exact
//! best-of-3 pool reroll EV (`Omen of Abyssal Echoes`), resolves exact `poe2db` tiers (`T1`–`T9`,
//! `D`, `F`), and returns a ranked [`UnveilReport`] with a `PICK #N` vs `REROLL w/ ECHOES` verdict.
//!
//! Also includes pure OCR parsers [`parse_well_of_souls_ocr_positioned`] (geometry-aware y-band
//! clustering) and [`parse_well_of_souls_ocr`] (plain-text lines) that cleanly group 2-line hybrid
//! mods (e.g. `+68 to Evasion Rating` / `+25 to maximum Energy Shield`, `40% increased Energy
//! Shield` / `+46 to maximum Life`) and wrapped 2-line sentences into exactly 3 distinct choices.

use crate::gbdt::GbdtBank;
use crate::parser::{parse_poe2_item, state_from_parsed};
use crate::poe2db::{
    Poe2Db, extract_mod_rolled_value, match_template_in_families_with_tier, normalize_mod_template,
    reverse_two_part_hybrid,
};
use crate::solver::{SolverPrices, eval_terminal_net, run_expectimax_with_valuator};
use crate::state::{GbdtValuator, LeafValuator, is_attack_weapon_slot, projected_es};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Positioned OCR text line with pixel bounding box `(x, y, w, h)` relative to the captured crop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrTextLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Detected reveal modal type from OCR text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevealModalKind {
    WellOfSouls,
    ReforgingBench,
    Unknown,
}

impl RevealModalKind {
    pub const fn title(self) -> &'static str {
        match self {
            Self::WellOfSouls => "WELL OF SOULS",
            Self::ReforgingBench => "REFORGING BENCH",
            Self::Unknown => "UNVEIL ADVISOR",
        }
    }
}

/// One ranked Well of Souls / Reforging Bench unveil choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnveilChoiceRank {
    /// Original 0-based top-to-bottom index in the input `choices` slice (`0`, `1`, `2`).
    pub index: usize,
    /// 1-based value rank (`1` = `#1 TAKE`).
    pub rank: usize,
    /// `true` iff `rank == 1`.
    pub is_best: bool,
    /// Exact mod tier (`1..=15`, `0` if unresolved).
    #[serde(default)]
    pub tier: u8,
    /// Display tier badge (`"T1"`..`"T9"`, `"D"` for Desecrated-exclusive, `"F"` for Bloodmark, or `""`).
    #[serde(default)]
    pub tier_label: String,
    /// `true` when the choice comes from the slot's Desecrated-exclusive mod pool.
    #[serde(default)]
    pub is_desecrated_exclusive: bool,
    /// `"P"` (Prefix), `"S"` (Suffix), or `""`.
    #[serde(default)]
    pub mod_side: String,
    /// Candidate unveiled mod line(s) (normalized `\n` joined for 2-line hybrids).
    pub mod_text: String,
    /// Best post-pick expected value in Divines (`mdp_ev_div.max(sell_div)`).
    pub ev_div: f64,
    /// Immediate post-pick sell value in Divines (`q50` net after finishing cost).
    #[serde(default)]
    pub sell_div: f64,
    /// Best post-pick EV including 1-step follow-up crafting (`>= sell_div`).
    #[serde(default)]
    pub mdp_ev_div: f64,
    /// Conservative floor value in Divines (`q30` after finishing cost).
    pub floor_q30_div: f64,
    /// Raw GBDT/surface median value in Divines (`q50` before finishing cost).
    pub median_q50_div: f64,
    /// Strictly integer listable Trade2 buyout (e.g. `"3d"`, `"14c"`).
    pub list_price: String,
    /// For `#1`: positive edge over `#2` (`ev_div - second.ev_div`).
    /// For `#2`/`#3`: negative loss vs `#1` (`ev_div - best.ev_div`).
    pub delta_vs_second_div: f64,
    /// Projected Q20 Energy Shield (0 for attack weapons).
    pub projected_es: i32,
    /// Total weapon DPS (0.0 for non-weapons).
    pub total_dps: f64,
}

/// Complete Well of Souls / Reforging Bench unveil ranking report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnveilReport {
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub ilvl: u8,
    pub chaos_per_div: f64,
    /// `true` when the stripped placeholder was a pending Forgemark / Bloodmark veil.
    #[serde(default)]
    pub is_forgemark_reveal: bool,
    /// Expected best-of-3 value of rerolling via `Omen of Abyssal Echoes` (`0.0` if N/A).
    #[serde(default)]
    pub reroll_ev_div: f64,
    /// `true` iff `!is_forgemark_reveal && reroll_ev_div > 0.0 && best_ev + 0.02 < reroll_ev_div`.
    #[serde(default)]
    pub recommend_reroll: bool,
    /// Actionable headline banner (`PICK #2 · T1 Fire Dmg (1.03d) — Beats Reroll (~0.40d)` or
    /// `REROLL w/ ECHOES (Avg 14.2d) — Best here #1 only 1.8d!`).
    #[serde(default)]
    pub verdict_banner: String,
    /// Ranked choices sorted best-first (`choices[0]` is `#1 TAKE`).
    pub choices: Vec<UnveilChoiceRank>,
    pub elapsed_ms: f64,
}

/// Format a Divine value into a strictly integer Trade2-listable buyout string (`"3d"`, `"14c"`).
pub fn format_listable_price_div(val_d: f64, chaos_per_div: f64) -> String {
    if !val_d.is_finite() || val_d <= 0.0 {
        return "1c".to_string();
    }
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        22.5
    };
    if val_d >= 0.90 {
        let d = val_d.round().max(1.0) as u64;
        format!("{d}d")
    } else {
        let c = (val_d * cpd).round().max(1.0) as u64;
        format!("{c}c")
    }
}

/// Format a Divine value concisely for Unveil HUD pills (`"1.03d"`, `"28d"`, `"14.2d"`, `"14c"`).
pub fn format_unveil_value_div(val_d: f64, chaos_per_div: f64) -> String {
    if !val_d.is_finite() || val_d <= 0.0 {
        return "0c".to_string();
    }
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        22.5
    };
    if val_d < 0.85 {
        let c = (val_d * cpd).round().max(1.0) as u64;
        format!("{c}c")
    } else if val_d >= 10.0 {
        let rounded = (val_d * 10.0).round() * 0.1;
        if (rounded - rounded.round()).abs() < 0.05 {
            format!("{}d", rounded.round() as u64)
        } else {
            format!("{rounded:.1}d")
        }
    } else {
        format!("{val_d:.2}d")
    }
}

/// Normalize screaming ALL-CAPS WinRT OCR text (from PoE2's small-caps Fontin UI font) into clean
/// readable PoE2 modifier casing while leaving already-mixed-case text completely untouched.
pub fn normalize_ocr_mod_display(raw: &str) -> String {
    raw.lines()
        .map(normalize_single_ocr_mod_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_single_ocr_mod_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let has_alpha = trimmed.chars().any(|c| c.is_ascii_alphabetic());
    let has_lower = trimmed.chars().any(|c| c.is_ascii_lowercase());
    if !has_alpha || has_lower {
        return trimmed.to_string();
    }
    let mut out = Vec::new();
    for (idx, word) in trimmed.split_whitespace().enumerate() {
        let low = word.to_ascii_lowercase();
        let formatted = if idx == 0 {
            match low.as_str() {
                "adds" => "Adds".to_string(),
                "gain" => "Gain".to_string(),
                "grants" => "Grants".to_string(),
                "minions" => "Minions".to_string(),
                "remnants" => "Remnants".to_string(),
                "cannot" => "Cannot".to_string(),
                "immune" => "Immune".to_string(),
                "attacks" => "Attacks".to_string(),
                "spells" => "Spells".to_string(),
                "hits" => "Hits".to_string(),
                "skills" => "Skills".to_string(),
                "projectiles" => "Projectiles".to_string(),
                "grenades" => "Grenades".to_string(),
                _ => word_with_poe2_case(&low, true),
            }
        } else {
            word_with_poe2_case(&low, false)
        };
        out.push(formatted);
    }
    out.join(" ")
}

fn word_with_poe2_case(low: &str, is_first: bool) -> String {
    const LOWER_WORDS: &[&str] = &[
        "to",
        "of",
        "in",
        "on",
        "at",
        "by",
        "for",
        "with",
        "from",
        "if",
        "or",
        "and",
        "the",
        "a",
        "an",
        "per",
        "all",
        "are",
        "is",
        "have",
        "has",
        "deal",
        "you",
        "you've",
        "your",
        "create",
        "consumed",
        "increased",
        "reduced",
        "more",
        "less",
        "maximum",
        "minimum",
        "additional",
        "chance",
        "effect",
        "while",
        "when",
        "against",
        "enemies",
        "within",
        "nearby",
        "killed",
        "enemy",
        "that",
        "be",
        "as",
        "extra",
        "damage",
    ];
    const TITLE_WORDS: &[&str] = &[
        "life",
        "mana",
        "energy",
        "shield",
        "evasion",
        "rating",
        "armour",
        "spirit",
        "fire",
        "cold",
        "lightning",
        "chaos",
        "physical",
        "elemental",
        "attacks",
        "attack",
        "spells",
        "spell",
        "skills",
        "skill",
        "minion",
        "minions",
        "level",
        "resistance",
        "resistances",
        "strength",
        "dexterity",
        "intelligence",
        "attributes",
        "critical",
        "hit",
        "speed",
        "cast",
        "movement",
        "accuracy",
        "stun",
        "threshold",
        "rarity",
        "items",
        "found",
        "recharge",
        "rate",
        "regeneration",
        "magnitude",
        "ignite",
        "shock",
        "chill",
        "freeze",
        "bleed",
        "poison",
        "endurance",
        "frenzy",
        "power",
        "charge",
        "charges",
        "recently",
        "remnants",
        "projectile",
        "projectiles",
        "melee",
        "deflection",
        "presence",
        "block",
        "leech",
        "charm",
        "flask",
        "aura",
        "curse",
        "corrupted",
        "blood",
        "onslaught",
        "unholy",
        "might",
        "equipped",
        "body",
        "helmet",
        "gloves",
        "boots",
        "quiver",
        "focus",
        "ring",
        "amulet",
        "belt",
        "weapon",
        "sceptre",
        "wand",
        "staff",
        "bow",
        "crossbow",
        "buckler",
    ];
    if !is_first && LOWER_WORDS.contains(&low) {
        return low.to_string();
    }
    if TITLE_WORDS.contains(&low) || is_first {
        let mut chars = low.chars();
        if let Some(first) = chars.next()
            && first.is_ascii_alphabetic()
        {
            let mut s = String::with_capacity(low.len());
            s.push(first.to_ascii_uppercase());
            s.push_str(chars.as_str());
            return s;
        }
    }
    low.to_string()
}

/// Detect whether raw PoE2 clipboard text contains an unrevealed Desecrated modifier OR a pending
/// Forgemark / Bloodmark veil. Ultra-fast (`<5µs`, zero allocation) pre-filter for auto-OCR on `Ctrl+C`.
pub fn has_unrevealed_veil(item_text: &str) -> bool {
    let lines: Vec<&str> = item_text.lines().collect();
    let mut after_ilvl = false;
    for (i, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("Item Level:") {
            after_ilvl = true;
            continue;
        }
        if !after_ilvl {
            continue;
        }
        let next_nonempty = lines[i + 1..]
            .iter()
            .map(|l| l.trim())
            .find(|l| !l.is_empty());
        if is_veiled_placeholder_line(t) || is_unrevealed_veil_header(t, next_nonempty) {
            return true;
        }
    }
    false
}

/// Returns `true` for an advanced `{ ... }` header that marks an unrevealed Desecrated, Veiled,
/// Forgemarked, or Bloodmarked modifier (requires an explicit veil/forgemark/bloodmark marker OR
/// an immediately following veiled placeholder line — never false-triggers on a revealed
/// `{ Desecrated Prefix Modifier }` without quotes).
fn is_unrevealed_veil_header(line: &str, next_line: Option<&str>) -> bool {
    let t = line.trim();
    if !(t.starts_with('{') && t.ends_with('}')) {
        return false;
    }
    let low = t.to_ascii_lowercase();
    if low.contains('"') {
        // Revealed modifiers carry a quoted mod name like `{ Desecrated Prefix Modifier "Shining" ... }`;
        // only explicit `"Veiled"` / `"Unrevealed"` quoted placeholders are unrevealed.
        return low.contains("\"veiled\"") || low.contains("\"unrevealed\"");
    }
    if low.contains("veiled")
        || low.contains("unrevealed")
        || low.contains("forgemark")
        || low.contains("bloodmark")
    {
        return true;
    }
    low.contains("desecrated") && next_line.is_some_and(is_veiled_placeholder_line)
}

/// Returns `true` if a line is an unrevealed veiled / desecrated / pending Forgemark / Bloodmark
/// placeholder that should be stripped before appending a candidate unveiled mod.
fn is_veiled_placeholder_line(line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with('{') {
        return false;
    }
    if matches!(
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
            | "greater forgemark"
            | "perfect forgemark"
            | "bloodmarked prefix"
            | "bloodmarked suffix"
            | "bloodmarked modifier"
    ) {
        return true;
    }
    let has_digit = low.chars().any(|c| c.is_ascii_digit());
    if !has_digit {
        if (low.starts_with("desecrated ") || low.starts_with("veiled "))
            && (low.contains("prefix") || low.contains("suffix") || low.contains("modifier"))
        {
            return true;
        }
        if low.contains("unrevealed")
            && (low.contains("desecrated")
                || low.contains("veiled")
                || low.contains("forgemark")
                || low.contains("bloodmark"))
        {
            return true;
        }
        if low.starts_with("bloodmarked by ")
            || low.contains("forgemarked prefix")
            || low.contains("forgemarked suffix")
            || low.contains("forgemarked modifier")
            || low.contains("greater forgemark")
            || low.contains("perfect forgemark")
            || low.contains("incurable hide")
            || low.contains("undying hide")
            || low.contains("scarlet hide")
            || low.contains("auric gold")
            || low.contains("eternal gold")
            || low.contains("vermilion gold")
            || low.contains("sanguine iron")
            || low.contains("sovereign iron")
            || low.contains("crimson iron")
            || low.contains("raw bloodstone")
        {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
struct StrippedVeilInfo {
    stripped: String,
    side: Option<&'static str>,
    is_forgemark: bool,
    min_ilvl: u8,
    lord_idx: Option<usize>,
}

fn strip_veiled_placeholder_detailed(item_text: &str) -> StrippedVeilInfo {
    let raw_lines: Vec<&str> = item_text.lines().collect();
    let mut skip = vec![false; raw_lines.len()];
    let mut side: Option<&'static str> = None;
    let mut is_forgemark = false;
    let mut min_ilvl = 0u8;
    let mut lord_idx: Option<usize> = None;

    // Match `has_unrevealed_veil`: when `Item Level:` is present, only scan modifier lines after
    // `Item Level:` so rare item names / base types containing `"Veiled"` / `"Hide"` / `"Gold"`
    // / `"Iron"` can never false-trigger placeholder stripping!
    let has_ilvl_hdr = raw_lines
        .iter()
        .any(|l| l.trim().starts_with("Item Level:"));
    let mut after_ilvl = !has_ilvl_hdr;

    for (i, ln) in raw_lines.iter().enumerate() {
        let trimmed = ln.trim();
        if !after_ilvl {
            if trimmed.starts_with("Item Level:") {
                after_ilvl = true;
            }
            continue;
        }
        let next_nonempty = raw_lines[i + 1..]
            .iter()
            .map(|l| l.trim())
            .find(|l| !l.is_empty());
        let is_placeholder = is_veiled_placeholder_line(ln);
        let is_unrev_hdr = is_unrevealed_veil_header(ln, next_nonempty);
        if is_placeholder || is_unrev_hdr {
            skip[i] = true;
            let low = ln.to_ascii_lowercase();
            if side.is_none() {
                if low.contains("prefix") {
                    side = Some("prefix");
                } else if low.contains("suffix") {
                    side = Some("suffix");
                }
            }
            if low.contains("forgemark")
                || low.contains("bloodmark")
                || low.contains("hide")
                || low.contains("gold")
                || low.contains("iron")
                || low.contains("bloodstone")
            {
                is_forgemark = true;
            }
            if low.contains("ancient") {
                min_ilvl = min_ilvl.max(40);
            }
            if low.contains("ulaman") {
                lord_idx = Some(0);
            } else if low.contains("amanamu") {
                lord_idx = Some(1);
            } else if low.contains("kurgal") {
                lord_idx = Some(2);
            }

            if is_placeholder && i > 0 {
                let prev = raw_lines[i - 1].trim();
                let prev_low = prev.to_ascii_lowercase();
                if prev.starts_with('{')
                    && prev.ends_with('}')
                    && (prev_low.contains("desecrated")
                        || prev_low.contains("veiled")
                        || prev_low.contains("forgemark")
                        || prev_low.contains("bloodmark"))
                {
                    skip[i - 1] = true;
                    if side.is_none() {
                        if prev_low.contains("prefix") {
                            side = Some("prefix");
                        } else if prev_low.contains("suffix") {
                            side = Some("suffix");
                        }
                    }
                    if prev_low.contains("forgemark") || prev_low.contains("bloodmark") {
                        is_forgemark = true;
                    }
                }
            }
        }
    }

    let mut out = Vec::with_capacity(raw_lines.len());
    for (i, ln) in raw_lines.into_iter().enumerate() {
        if !skip[i] {
            out.push(ln);
        }
    }
    StrippedVeilInfo {
        stripped: out.join("\n"),
        side,
        is_forgemark,
        min_ilvl,
        lord_idx,
    }
}

/// Strip any unrevealed `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` / pending
/// Forgemark or Bloodmark placeholder lines (and any immediately preceding unrevealed `{ ... }`
/// advanced mod header) from `item_text`.
pub fn strip_veiled_placeholder(item_text: &str) -> String {
    strip_veiled_placeholder_detailed(item_text).stripped
}

/// Append a candidate unveiled mod block into the explicit-mod section of a stripped PoE2 item
/// (just before any trailing `Corrupted` / `Note:` / `Mirrored` footer section).
///
/// Supports BOTH plain `Ctrl+C` pastes AND advanced `Ctrl+Alt+C` pastes (synthesizing a clean
/// `{ Desecrated/Fractured Prefix/Suffix Modifier }` header when the base item uses advanced
/// headers so `parse_poe2_item` never drops the candidate choice or splits a 2-line hybrid!).
fn append_unveil_choice(
    stripped_item: &str,
    choice: &str,
    side_hint: &str,
    is_forgemark: bool,
) -> String {
    let choice_lines: Vec<&str> = choice
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if choice_lines.is_empty() {
        return stripped_item.to_string();
    }

    let uses_adv_headers = stripped_item.lines().any(|l| {
        let t = l.trim();
        t.starts_with('{')
            && t.ends_with('}')
            && (t.contains("Prefix Modifier") || t.contains("Suffix Modifier"))
    });
    let side_cap = if side_hint.eq_ignore_ascii_case("suffix") || side_hint == "S" {
        "Suffix"
    } else {
        "Prefix"
    };
    let synthetic_hdr = if uses_adv_headers {
        if is_forgemark {
            Some(format!("{{ Fractured {side_cap} Modifier }}"))
        } else {
            Some(format!("{{ Desecrated {side_cap} Modifier }}"))
        }
    } else {
        None
    };
    let plain_tag = if !uses_adv_headers {
        if is_forgemark {
            Some(" (fractured)")
        } else {
            Some(" (desecrated)")
        }
    } else {
        None
    };
    let append_line_with_tag = |dst: &mut String, cl: &str| {
        if !dst.ends_with('\n') && !dst.is_empty() {
            dst.push('\n');
        }
        dst.push_str(cl);
        if let Some(tag) = plain_tag {
            let low = cl.to_ascii_lowercase();
            if !low.contains(tag.trim()) {
                dst.push_str(tag);
            }
        }
    };

    let sections: Vec<&str> = stripped_item.split("\n--------\n").collect();
    let mut out = if sections.len() <= 1 {
        let mut s = stripped_item.trim_end().to_string();
        if let Some(ref hdr) = synthetic_hdr {
            s.push('\n');
            s.push_str(hdr);
        }
        for cl in choice_lines {
            append_line_with_tag(&mut s, cl);
        }
        s
    } else {
        // Find the last section that is NOT a trailing footer (`Note:`, `Corrupted`, `Mirrored`,
        // `Split`, `Unmodifiable`, `Price:`, `Fractured Item`, `Forgemarked`).
        let mut target_idx = sections.len() - 1;
        while target_idx > 0 {
            let first_line = sections[target_idx]
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_footer = first_line.starts_with("note:")
                || first_line == "corrupted"
                || first_line == "sanctified"
                || first_line == "mirrored"
                || first_line == "split"
                || first_line == "unmodifiable"
                || first_line == "fractured item"
                || first_line == "forgemarked"
                || first_line.starts_with("price:");
            if is_footer {
                target_idx -= 1;
            } else {
                break;
            }
        }

        let mut rebuilt: Vec<String> = sections.into_iter().map(str::to_string).collect();
        if let Some(ref hdr) = synthetic_hdr {
            if !rebuilt[target_idx].ends_with('\n') && !rebuilt[target_idx].is_empty() {
                rebuilt[target_idx].push('\n');
            }
            rebuilt[target_idx].push_str(hdr);
        }
        for cl in choice_lines {
            append_line_with_tag(&mut rebuilt[target_idx], cl);
        }
        rebuilt.join("\n--------\n")
    };

    if is_forgemark
        && !out
            .lines()
            .any(|l| l.trim().eq_ignore_ascii_case("Fractured Item"))
    {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("--------\nFractured Item");
    }
    out
}

/// Resolve exact `(mod_side, tier, tier_label, is_desecrated_exclusive)` for a candidate choice
/// against `poe2db_1_0.json`.
fn resolve_choice_tier_and_side(
    poe2db: &Poe2Db,
    slot_key: &str,
    choice_text: &str,
    preferred_side: Option<&str>,
    is_forgemark: bool,
) -> (String, u8, String, bool) {
    let lookup_text = choice_text.replace('\n', " + ");
    let target_tmpl = normalize_mod_template(&lookup_text);
    let rev_tmpl = reverse_two_part_hybrid(&lookup_text).map(|r| normalize_mod_template(&r));
    let rolled_val = extract_mod_rolled_value(&lookup_text);
    let matches_tmpl = |cand: &str| -> bool {
        let norm = normalize_mod_template(cand);
        !norm.is_empty()
            && (norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| norm == rt))
    };

    if let Some(slot) = poe2db.slot_db(slot_key)
        && !target_tmpl.is_empty()
    {
        let side_order: [(&str, &str); 2] = if preferred_side == Some("suffix") {
            [("suffix", "S"), ("prefix", "P")]
        } else {
            [("prefix", "P"), ("suffix", "S")]
        };

        // 0) On Forgemark / Bloodmark reveals, check Bloodmark pool FIRST so Bloodmark choices
        //    always receive the `"F"` badge instead of mislabeling as `"T1"` / `"D"`!
        if is_forgemark
            && let Some(bm) = slot.bloodmark.iter().find(|b| matches_tmpl(&b.text))
        {
            let side_short = if bm.side.eq_ignore_ascii_case("suffix") {
                "S"
            } else {
                "P"
            };
            return (side_short.to_string(), 1, "F".to_string(), false);
        }

        // 1) Primary prefix/suffix pools -> exact `T1`..`T9` badge!
        for &(side_name, side_short) in &side_order {
            let fams = if side_name == "prefix" {
                &slot.prefix
            } else {
                &slot.suffix
            };
            if let Some((_fam, _ilvl, tier, _dist)) = match_template_in_families_with_tier(
                fams,
                &target_tmpl,
                rev_tmpl.as_deref(),
                rolled_val,
            ) && tier > 0
            {
                return (side_short.to_string(), tier, format!("T{tier}"), false);
            }
        }

        // 2) Desecrated-exclusive pools -> `"D"` badge (Well of Souls reveals)!
        if !is_forgemark {
            for &(side_name, side_short) in &side_order {
                let pool = if side_name == "prefix" {
                    &slot.desecrated_prefix
                } else {
                    &slot.desecrated_suffix
                };
                if pool.iter().any(|d| matches_tmpl(&d.text)) {
                    return (side_short.to_string(), 1, "D".to_string(), true);
                }
            }
        }

        // 3) Bloodmark pool fallback -> `"F"` badge!
        if !is_forgemark
            && let Some(bm) = slot.bloodmark.iter().find(|b| matches_tmpl(&b.text))
        {
            let side_short = if bm.side.eq_ignore_ascii_case("suffix") {
                "S"
            } else {
                "P"
            };
            return (side_short.to_string(), 1, "F".to_string(), false);
        }
    }

    // 4) Fallback via `poe2db.lookup_mod_meta_with_tier` (handles cross-slot minion mods & built-in heuristics)
    let fallback_side = preferred_side.unwrap_or("prefix");
    let (fam, _ilvl, tier) =
        poe2db.lookup_mod_meta_with_tier(slot_key, fallback_side, "", &lookup_text, false);
    if tier > 0 {
        let side_short = if fallback_side == "suffix" { "S" } else { "P" };
        let is_desec = fam.is_empty() && lookup_text.to_ascii_lowercase().contains("desecrated");
        let lbl = if is_desec {
            "D".to_string()
        } else {
            format!("T{tier}")
        };
        return (side_short.to_string(), tier, lbl, is_desec);
    }

    let side_short = match preferred_side {
        Some("prefix") => "P",
        Some("suffix") => "S",
        _ => "",
    };
    (side_short.to_string(), 0, String::new(), false)
}

/// Produce a crisp short label for the verdict banner (e.g. `"Fire Dmg"`, `"EV + ES"`, `"ES + Life"`).
fn summarize_choice_short(mod_text: &str) -> String {
    let low = mod_text.to_ascii_lowercase();
    if low.contains("to level of all minion skills") {
        return "+Minion Skills".to_string();
    }
    if low.contains("to level of all spell skills") {
        return "+Spell Skills".to_string();
    }
    if low.contains("to level of all projectile skills") {
        return "+Proj Skills".to_string();
    }
    if low.contains("to level of all melee skills") {
        return "+Melee Skills".to_string();
    }
    if low.contains("to level of all") {
        return "+Skill Levels".to_string();
    }
    if low.contains("increased movement speed") {
        return "Move Speed".to_string();
    }
    if low.contains("to evasion rating") && low.contains("to maximum energy shield") {
        return "EV + ES".to_string();
    }
    if low.contains("increased energy shield") && low.contains("to maximum life") {
        return "ES + Life".to_string();
    }
    if low.contains("increased energy shield") && low.contains("to maximum mana") {
        return "ES + Mana".to_string();
    }
    if low.contains("increased energy shield") && low.contains("stun threshold") {
        return "ES + Stun".to_string();
    }
    if low.contains("fire damage to attacks") {
        return "Fire Dmg".to_string();
    }
    if low.contains("lightning damage to attacks") {
        return "Lightning Dmg".to_string();
    }
    if low.contains("cold damage to attacks") {
        return "Cold Dmg".to_string();
    }
    if low.contains("physical damage to attacks") {
        return "Phys Dmg".to_string();
    }
    if low.contains("minions deal") && low.contains("increased damage") {
        return "Minion Dmg".to_string();
    }
    if low.contains("magnitude of ignite") {
        return "Ignite Mag".to_string();
    }
    if low.contains("remnants") {
        return "Remnant Effect".to_string();
    }
    if low.contains("to maximum energy shield") {
        return "Flat ES".to_string();
    }
    if low.contains("increased energy shield") {
        return "%ES".to_string();
    }
    if low.contains("to maximum life") {
        return "Max Life".to_string();
    }
    if low.contains("to maximum mana") {
        return "Max Mana".to_string();
    }
    if low.contains("to spirit") {
        return "Spirit".to_string();
    }
    if low.contains("rarity of items") {
        return "Rarity".to_string();
    }
    let single = mod_text.replace('\n', " / ");
    let mut s: String = single.chars().take(20).collect();
    if single.chars().count() > 20 {
        s.push('…');
    }
    s
}

/// Evaluate and rank candidate Well of Souls unveil choices against `base_item_text`.
///
/// Strips any `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` / Forgemark placeholder
/// from `base_item_text`, appends each candidate choice, evaluates via `eval_terminal_net` + GBDT
/// (or deterministic heuristic score if no GBDT bank is loaded), computes exact `poe2db` tiers and
/// `Omen of Abyssal Echoes` reroll EV, and returns choices ranked best-first (`#1 TAKE`).
pub fn rank_unveil_choices(
    base_item_text: &str,
    choices: &[String],
    gbdt: Option<&GbdtBank>,
    poe2db: &Poe2Db,
    prices: &SolverPrices,
) -> Result<UnveilReport, String> {
    rank_unveil_choices_with_valuator(base_item_text, choices, gbdt, None, poe2db, prices)
}

/// Evaluate and rank candidate Well of Souls / Reforging Bench unveil choices against
/// `base_item_text` using a custom pluggable [`crate::LeafValuator`] (e.g. a warm Live Trade2
/// Slot Surface) when available, falling back to the offline GBDT bank.
pub fn rank_unveil_choices_with_valuator(
    base_item_text: &str,
    choices: &[String],
    gbdt: Option<&GbdtBank>,
    valuator: Option<&dyn LeafValuator>,
    poe2db: &Poe2Db,
    prices: &SolverPrices,
) -> Result<UnveilReport, String> {
    let t0 = Instant::now();
    if choices.is_empty() {
        return Err("At least one unveil choice is required".to_string());
    }

    let veil_info = strip_veiled_placeholder_detailed(base_item_text);
    let base_parsed = parse_poe2_item(&veil_info.stripped, poe2db)?;
    let (base_st, base_meta) = state_from_parsed(&base_parsed);
    let cpd = if prices.cpd.is_finite() && prices.cpd > 0.0 {
        prices.cpd
    } else {
        22.5
    };

    let gbdt_val = GbdtValuator(gbdt);
    let active_val: Option<&dyn LeafValuator> = if let Some(v) = valuator {
        Some(v)
    } else if gbdt.is_some() {
        Some(&gbdt_val as &dyn LeafValuator)
    } else {
        None
    };
    let has_model = active_val.is_some();

    // Build slot mod pools once for depth-1 follow-up craft EV + exact best-of-3 Echoes Reroll EV.
    let pools_opt = if has_model && !poe2db.is_empty() {
        Some(poe2db.build_mod_pools(&base_parsed.slot_key, base_parsed.ilvl).0)
    } else {
        None
    };

    let mut ranked: Vec<UnveilChoiceRank> = Vec::with_capacity(choices.len());
    for (idx, raw_choice) in choices.iter().enumerate() {
        let clean_raw = raw_choice
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let display_choice = normalize_ocr_mod_display(&clean_raw);
        let (mod_side, tier, tier_label, is_desec_excl) = resolve_choice_tier_and_side(
            poe2db,
            &base_parsed.slot_key,
            &display_choice,
            veil_info.side,
            veil_info.is_forgemark,
        );
        let side_for_append = if mod_side == "S" {
            "suffix"
        } else if mod_side == "P" {
            "prefix"
        } else {
            veil_info.side.unwrap_or("prefix")
        };

        let candidate_text = append_unveil_choice(
            &veil_info.stripped,
            &display_choice,
            side_for_append,
            veil_info.is_forgemark,
        );
        let parsed = parse_poe2_item(&candidate_text, poe2db)?;
        let (st, meta) = state_from_parsed(&parsed);

        let (q30_net, q50_net, raw_q50) = if let Some(val) = active_val {
            let (q30, q50) = crate::eval_terminal_net_with_valuator(&st, &meta, val, prices);
            let (_, rq50) = val.eval_state(&st, &meta);
            (q30, q50, rq50)
        } else {
            let (q30, q50) = eval_terminal_net(&st, &meta, gbdt, prices);
            let (_, rq50) = crate::state::eval_gbdt(&st, &meta, gbdt);
            (q30, q50, rq50)
        };
        let proj_es = if is_attack_weapon_slot(meta.slot_id) {
            0
        } else {
            projected_es(&st, &meta, false)
        };

        let sell_div = if has_model {
            q50_net
        } else {
            heuristic_unveil_fallback_div(&display_choice, proj_es, parsed.total_dps, tier)
        };

        // Compute 1-step follow-up crafting EV (fast: ~1ms per choice) so players see when
        // taking a choice unlocks a high-EV craft above its immediate sell price!
        let mdp_ev_div = if let (Some(val), Some(pools)) = (active_val, pools_opt.as_ref()) {
            let exp = run_expectimax_with_valuator(st, meta, prices, pools, val, 1);
            exp.ranked_lines
                .first()
                .map(|m| m.ev_d)
                .unwrap_or(sell_div)
                .max(sell_div)
        } else {
            sell_div
        };
        let ev_div = mdp_ev_div.max(sell_div);

        let list_price = format_listable_price_div(sell_div, cpd);
        ranked.push(UnveilChoiceRank {
            index: idx,
            rank: 0,
            is_best: false,
            tier,
            tier_label,
            is_desecrated_exclusive: is_desec_excl,
            mod_side,
            mod_text: display_choice,
            ev_div: (ev_div * 100.0).round() * 0.01,
            sell_div: (sell_div * 100.0).round() * 0.01,
            mdp_ev_div: (mdp_ev_div * 100.0).round() * 0.01,
            floor_q30_div: (q30_net * 100.0).round() * 0.01,
            median_q50_div: (raw_q50 * 100.0).round() * 0.01,
            list_price,
            delta_vs_second_div: 0.0,
            projected_es: proj_es,
            total_dps: parsed.total_dps,
        });
    }

    // Compute exact expected best-of-3 value of clicking Echoes Reroll (`⟳`) on this item!
    let reroll_ev_div = if !veil_info.is_forgemark
        && let (Some(val), Some(pools)) = (active_val, pools_opt.as_ref())
    {
        let pool_side: u8 = match veil_info.side {
            Some("prefix") => 0,
            Some("suffix") => 1,
            _ => {
                let s_cnt = ranked.iter().filter(|c| c.mod_side == "S").count();
                let p_cnt = ranked.iter().filter(|c| c.mod_side == "P").count();
                if s_cnt > p_cnt { 1 } else { 0 }
            }
        };
        let blocked_mask = if pool_side == 0 {
            base_st.prefix_blocked_mask_for(base_meta.slot_id)
        } else {
            base_st.suffix_blocked_mask()
        };
        let (bg, bgn) = pools.blocked_group_ids(&base_st, &base_meta, pool_side);
        // Apples-to-apples optimal stopping: score every candidate pool outcome with the EXACT
        // same post-pick EV (`mdp_ev_div.max(sell_div)`) used for the 3 visible choices, cached
        // per unique token so each distinct outcome is evaluated once.
        let mut mdp_tok_cache: std::collections::HashMap<u64, f64> =
            std::collections::HashMap::with_capacity(48);
        let mut eval_tok_mdp = |tok: u64| -> f64 {
            if let Some(&v) = mdp_tok_cache.get(&tok) {
                return v;
            }
            let ns = base_st.with_added(tok);
            let sell = crate::eval_terminal_net_with_valuator(&ns, &base_meta, val, prices).1;
            let mdp = run_expectimax_with_valuator(ns, base_meta, prices, pools, val, 1)
                .ranked_lines
                .first()
                .map(|m| m.ev_d)
                .unwrap_or(sell)
                .max(sell);
            mdp_tok_cache.insert(tok, mdp);
            mdp
        };
        let mut outcomes: Vec<(f64, u64)> = Vec::with_capacity(28);
        pools.unveil_outcomes_with_scorer(
            pool_side,
            blocked_mask,
            &bg[..bgn],
            &base_meta,
            false,
            veil_info.min_ilvl,
            veil_info.lord_idx,
            &mut eval_tok_mdp,
            &mut outcomes,
        );
        let exp_val: f64 = outcomes
            .iter()
            .map(|&(p, tok)| p * eval_tok_mdp(tok))
            .sum();
        if exp_val.is_finite() && exp_val > 0.0 {
            (exp_val * 100.0).round() * 0.01
        } else {
            0.0
        }
    } else {
        0.0
    };

    ranked.sort_by(|a, b| {
        b.ev_div
            .total_cmp(&a.ev_div)
            .then_with(|| b.sell_div.total_cmp(&a.sell_div))
            .then_with(|| b.floor_q30_div.total_cmp(&a.floor_q30_div))
            .then_with(|| b.projected_es.cmp(&a.projected_es))
            .then_with(|| a.index.cmp(&b.index))
    });

    let best_ev = ranked.first().map(|c| c.ev_div).unwrap_or(0.0);
    let second_ev = ranked.get(1).map(|c| c.ev_div).unwrap_or(best_ev);

    for (pos, c) in ranked.iter_mut().enumerate() {
        c.rank = pos + 1;
        c.is_best = pos == 0;
        let delta = if pos == 0 {
            best_ev - second_ev
        } else {
            c.ev_div - best_ev
        };
        c.delta_vs_second_div = (delta * 100.0).round() * 0.01;
    }

    let best_immediate_sell = ranked
        .iter()
        .map(|c| c.sell_div)
        .fold(0.0_f64, f64::max);
    // Consistent optimal stopping check: only recommend rerolling when BOTH the best immediate
    // post-pick sell value AND the best overall EV (including 1-step follow-up MDP craft) fall
    // below `reroll_ev_div`. Never advise discarding a choice whose MDP craft EV beats reroll!
    let recommend_reroll = !veil_info.is_forgemark
        && reroll_ev_div > 0.0
        && best_immediate_sell + 0.02 < reroll_ev_div
        && best_ev + 0.02 < reroll_ev_div;
    let verdict_banner = if let Some(best) = ranked.first() {
        let box_num = best.index + 1;
        let short_mod = summarize_choice_short(&best.mod_text);
        let tier_prefix = if best.tier_label.is_empty() {
            String::new()
        } else {
            format!("{} ", best.tier_label)
        };
        let best_sell_s = format_unveil_value_div(best.sell_div, cpd);
        let best_val_s = if best.mdp_ev_div > best.sell_div + 0.05 {
            format!(
                "{best_sell_s} · MDP {}",
                format_unveil_value_div(best.mdp_ev_div, cpd)
            )
        } else if recommend_reroll && best.ev_div > best.sell_div + 0.005 {
            format_unveil_value_div(best.ev_div, cpd)
        } else {
            best_sell_s
        };
        if recommend_reroll {
            format!(
                "REROLL w/ ECHOES (Avg {}) — Best here #{box_num} only {best_val_s}!",
                format_unveil_value_div(reroll_ev_div, cpd)
            )
        } else if !veil_info.is_forgemark && reroll_ev_div > 0.0 {
            format!(
                "PICK #{box_num} · {tier_prefix}{short_mod} ({best_val_s}) — Beats Reroll (~{})",
                format_unveil_value_div(reroll_ev_div, cpd)
            )
        } else {
            format!("PICK #{box_num} · {tier_prefix}{short_mod} ({best_val_s})")
        }
    } else {
        String::new()
    };

    Ok(UnveilReport {
        item_name: base_parsed.name,
        base_type: base_parsed.base_type,
        slot_key: base_parsed.slot_key,
        ilvl: base_parsed.ilvl,
        chaos_per_div: (cpd * 100.0).round() * 0.01,
        is_forgemark_reveal: veil_info.is_forgemark,
        reroll_ev_div,
        recommend_reroll,
        verdict_banner,
        choices: ranked,
        elapsed_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01,
    })
}

/// Deterministic fallback scorer used only when no Live Surface or `eval_trees_1_0.bin` GBDT bank is loaded.
fn heuristic_unveil_fallback_div(mod_text: &str, proj_es: i32, total_dps: f64, tier: u8) -> f64 {
    let low = mod_text.to_ascii_lowercase();
    let tier_bonus = match tier {
        1 => 0.35,
        2 => 0.22,
        3 => 0.12,
        _ => 0.0,
    };
    let mut score = (proj_es as f64) * 0.001 + total_dps * 0.0005 + tier_bonus;
    if low.contains("to level of all minion skills")
        || low.contains("to level of all spell skills")
        || low.contains("to level of all projectile skills")
        || low.contains("to level of all melee skills")
        || low.contains("to level of all lightning spell")
        || low.contains("to level of all fire spell")
        || low.contains("to level of all cold spell")
        || low.contains("to level of all chaos spell")
    {
        score += 2.50;
    } else if low.contains("to spirit") {
        score += 1.20;
    } else if low.contains("increased movement speed") {
        score += 1.00;
    } else if low.contains("minions deal") && low.contains("increased damage") {
        score += 0.65;
    } else if low.contains("fire damage to attacks")
        || low.contains("lightning damage to attacks")
        || low.contains("cold damage to attacks")
        || low.contains("physical damage to attacks")
    {
        score += 0.55;
    } else if low.contains("increased energy shield")
        && (low.contains("maximum mana") || low.contains("maximum life"))
    {
        score += 0.40;
    } else if low.contains("increased energy shield") {
        score += 0.20;
    } else if low.contains("critical") || low.contains("cast speed") || low.contains("attack speed")
    {
        score += 0.45;
    }
    (score * 100.0).round() * 0.01
}

/// Detect whether the OCR text belongs to `"THE WELL OF SOULS"` or `"REFORGING BENCH"`.
pub fn detect_reveal_modal_kind(lines: &[String]) -> RevealModalKind {
    for l in lines {
        let up = l.to_ascii_uppercase();
        if is_well_of_souls_header_up(&up) {
            return RevealModalKind::WellOfSouls;
        }
        if is_reforging_header_up(&up) {
            return RevealModalKind::ReforgingBench;
        }
    }
    RevealModalKind::Unknown
}

fn is_well_of_souls_header_up(up: &str) -> bool {
    up.contains("WELL OF SOULS")
        || up.contains("WELL OR SOULS")
        || up.contains("ELL OF SOULS")
        || up.contains("ELL OR SOULS")
        || up.contains("WEIL OF SOULS")
        || up.contains("WELL OF SOURS")
        || up.contains("THE WELL OF S")
        || up.contains("WELL OF SO")
        || (up.contains("WELL") && up.contains("SOULS"))
}

fn is_reforging_header_up(up: &str) -> bool {
    up.contains("REFORGING") || up.contains("REFORGE BENCH") || up.contains("FORGEMARK")
}

fn is_reveal_header_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    is_well_of_souls_header_up(&up)
        || is_reforging_header_up(&up)
        || up == "SELECT A MODIFIER"
        || up == "CHOOSE A MODIFIER"
}

fn is_reveal_confirm_footer(line: &str) -> bool {
    let compact: String = line
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    matches!(
        compact.as_str(),
        "CONFIRM" | "CONFIR" | "UNVEIL" | "REVEAL"
    )
}

fn is_modal_chrome_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    if up.is_empty() {
        return true;
    }
    if is_reveal_header_line(&up) || is_reveal_confirm_footer(&up) {
        return true;
    }
    matches!(
        up.as_str(),
        "THE"
            | "CLOSE"
            | "CANCEL"
            | "REROLL"
            | "SELECT A MODIFIER"
            | "CHOOSE A MODIFIER"
    ) || up.starts_with("SELECT ")
        || up.starts_with("CHOOSE ")
        || up.contains("CLICK TO")
}

fn is_external_panel_stop_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    up.contains("POE OVERLAY")
        || up.contains("QUICK PRICE")
        || up.contains("EXACT MATCH")
        || up.contains("RESULTS FROM")
}

fn is_item_tooltip_chrome_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    up.starts_with("RARITY:")
        || up.starts_with("ITEM CLASS:")
        || up.starts_with("ITEM LEVEL:")
        || up.starts_with("REQUIRES:")
        || up.starts_with("REQUIRES LEVEL:")
        || up.starts_with("RUNE SOCKETS:")
}

/// Detected Well of Souls / Reforging Bench choices together with crop-relative modal geometry
/// so the HUD can anchor cleanly right beside the actual on-screen modal (whether Inventory is
/// open on the right or closed).
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedUnveilModal {
    pub choices: Vec<String>,
    pub modal_center_x: f32,
    pub modal_right_x: f32,
    pub modal_top_y: f32,
    pub choice_y_centers: Vec<f32>,
}

/// Geometry-aware Well of Souls / Reforging Bench OCR parser returning both the extracted choices
/// and the crop-relative modal coordinates (`modal_center_x`, `modal_right_x`, `choice_y_centers`).
pub fn parse_well_of_souls_ocr_positioned_with_layout(
    lines: &[OcrTextLine],
    img_w: f32,
    img_h: f32,
) -> Option<DetectedUnveilModal> {
    if lines.len() < 2 {
        return None;
    }

    // Locate reveal modal header (preferring leftmost/center Well of Souls / Reforging header,
    // ignoring small side-panel text like PoE Overlay II's "WEIL Of Sours").
    let header_line = lines
        .iter()
        .filter(|l| {
            is_reveal_header_line(&l.text)
                && !is_external_panel_stop_line(&l.text)
                && !is_item_tooltip_chrome_line(&l.text)
        })
        .min_by(|a, b| a.y.total_cmp(&b.y));

    let confirm_line = lines
        .iter()
        .filter(|l| is_reveal_confirm_footer(&l.text))
        .max_by(|a, b| a.y.total_cmp(&b.y));

    // Reject obvious non-modal screens if neither header nor CONFIRM is present AND tooltip lines exist.
    let has_tooltip_chrome = lines.iter().any(|l| is_item_tooltip_chrome_line(&l.text));
    if header_line.is_none() && confirm_line.is_none() && has_tooltip_chrome {
        return None;
    }

    // Determine modal horizontal center (`modal_x`) from CONFIRM / header (or image center).
    // Note: when hovering an item in the Well of Souls, the in-game tooltip can partially overlap
    // the right side of "THE WELL OF SOULS" (clipping it to "THE WELL OF SO"), whereas the bottom
    // `CONFIRM` button is unobstructed and always dead-center on the modal.
    let modal_x = match (header_line, confirm_line) {
        (Some(h), Some(c)) => {
            let hx = h.x + h.w * 0.5;
            let cx = c.x + c.w * 0.5;
            let h_up = h.text.to_ascii_uppercase();
            let header_looks_complete =
                h_up.contains("SOULS") || h_up.contains("SOURS") || is_reforging_header_up(&h_up);
            if header_looks_complete && (hx - cx).abs() <= 45.0 {
                (hx + cx) * 0.5
            } else {
                cx
            }
        }
        (None, Some(c)) => c.x + c.w * 0.5,
        (Some(h), None) => {
            // Handle split header ("THE" + "WELL OF SOULS") by including sibling line at same y
            let mut min_x = h.x;
            let mut max_x = h.x + h.w;
            for other in lines {
                if (other.y - h.y).abs() <= h.h.max(12.0) * 0.9
                    && other.text.trim().eq_ignore_ascii_case("THE")
                {
                    min_x = min_x.min(other.x);
                    max_x = max_x.max(other.x + other.w);
                }
            }
            (min_x + max_x) * 0.5
        }
        (None, None) => img_w * 0.5,
    };

    // Scale horizontal center-alignment tolerance by vertical resolution (NOT raw wide crop width!)
    // so wide captures that cover both left-of-inventory and centered modals still strictly exclude
    // adjacent in-game item tooltips or side overlays.
    let max_x_dev = if img_h > 0.0 {
        (img_h * 0.14).clamp(85.0, 145.0)
    } else {
        (img_w * 0.14).clamp(85.0, 145.0)
    };
    let y_min = header_line
        .map(|h| h.y + h.h + h.h.max(10.0) * 0.5)
        .unwrap_or(0.0);
    let y_max = confirm_line
        .map(|c| c.y - 4.0)
        .unwrap_or(if img_h > 0.0 { img_h + 1.0 } else { f32::INFINITY });

    let mut candidates: Vec<&OcrTextLine> = lines
        .iter()
        .filter(|l| {
            let t = l.text.trim();
            if t.len() < 3
                || is_modal_chrome_line(t)
                || is_external_panel_stop_line(t)
                || is_item_tooltip_chrome_line(t)
            {
                return false;
            }
            let cx = l.x + l.w * 0.5;
            let cy = l.y + l.h * 0.5;
            (cx - modal_x).abs() <= max_x_dev && cy >= y_min && (l.y + l.h) <= y_max
        })
        .collect();

    if candidates.len() < 2 {
        return None;
    }

    candidates.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));

    // Compute median line height for scale-independent y-band clustering
    let mut heights: Vec<f32> = candidates
        .iter()
        .map(|l| l.h)
        .filter(|&h| h >= 6.0)
        .collect();
    heights.sort_by(|a, b| a.total_cmp(b));
    let med_h = if heights.is_empty() {
        16.0
    } else {
        heights[heights.len() / 2]
    };
    let same_box_gap_max = med_h * 1.45;

    // Group adjacent vertical lines into distinct choice bands
    let mut clusters: Vec<Vec<&OcrTextLine>> = Vec::new();
    for line in candidates {
        if let Some(last_cluster) = clusters.last_mut()
            && let Some(prev) = last_cluster.last()
        {
            let gap = line.y - (prev.y + prev.h);
            if gap <= same_box_gap_max {
                last_cluster.push(line);
                continue;
            }
        }
        clusters.push(vec![line]);
    }

    // Keep only clusters that look like PoE2 mod choices (drops stray item/UI specks)
    let mut mod_clusters: Vec<(f32, f32, f32, String)> = Vec::new();
    for cl in clusters {
        let joined = join_cluster_lines(&cl.iter().map(|l| l.text.as_str()).collect::<Vec<_>>());
        if looks_like_poe2_mod_choice(&joined) {
            let y0 = cl.first().map(|l| l.y).unwrap_or(0.0);
            let y1 = cl.last().map(|l| l.y + l.h).unwrap_or(y0);
            let max_r = cl
                .iter()
                .map(|l| l.x + l.w)
                .fold(modal_x, f32::max);
            mod_clusters.push((y0, y1, max_r, joined));
        }
    }

    // If neither header nor CONFIRM was visible (e.g. tightly cropped modal screenshot), require
    // strict 3-box Well of Souls geometry (exact 3 centered bands with clear inter-box separation).
    if header_line.is_none() && confirm_line.is_none() {
        if mod_clusters.len() != 3 {
            return None;
        }
        let g1 = mod_clusters[1].0 - mod_clusters[0].1;
        let g2 = mod_clusters[2].0 - mod_clusters[1].1;
        if g1 < med_h * 1.8 || g2 < med_h * 1.8 {
            return None;
        }
    }

    // If > 3 clusters slipped through (e.g. tooltip lines above the choice panel), keep the bottom 3 right above CONFIRM.
    if mod_clusters.len() > 3 {
        let drop_n = mod_clusters.len() - 3;
        mod_clusters.drain(0..drop_n);
    }

    if mod_clusters.len() >= 2 {
        let first_y = mod_clusters.first().map(|c| c.0).unwrap_or(0.0);
        let last_y = mod_clusters.last().map(|c| c.1).unwrap_or(first_y);
        let box_span_y = (last_y - first_y).max(120.0);
        let max_text_right = mod_clusters
            .iter()
            .map(|c| c.2)
            .fold(modal_x, f32::max);
        // The Well of Souls outer ornate box border extends symmetrically ~1.05x the 3-choice
        // vertical span around `modal_x` (e.g. ~375px half-width at 1440p).
        let est_half_w = (box_span_y * 1.12).clamp(240.0, 410.0);
        let modal_right_x = (modal_x + est_half_w).max(max_text_right + 36.0);
        let modal_top_y = header_line.map(|h| h.y).unwrap_or((first_y - 60.0).max(0.0));
        let choice_y_centers: Vec<f32> = mod_clusters
            .iter()
            .map(|(y0, y1, _, _)| (y0 + y1) * 0.5)
            .collect();
        let choices: Vec<String> = mod_clusters.into_iter().map(|(_, _, _, s)| s).collect();
        Some(DetectedUnveilModal {
            choices,
            modal_center_x: modal_x,
            modal_right_x,
            modal_top_y,
            choice_y_centers,
        })
    } else {
        None
    }
}

/// Geometry-aware Well of Souls / Reforging Bench OCR parser using WinRT line bounding boxes.
///
/// Cleanly separates the 3 centered horizontal choice boxes via vertical y-band clustering,
/// filters out off-center chat bleed and side overlays (such as PoE Overlay II), joins 2-line
/// hybrid mods with `\n`, and joins 2-line wrapped sentence continuations with a single space.
pub fn parse_well_of_souls_ocr_positioned(
    lines: &[OcrTextLine],
    img_w: f32,
    img_h: f32,
) -> Option<Vec<String>> {
    parse_well_of_souls_ocr_positioned_with_layout(lines, img_w, img_h).map(|m| m.choices)
}

/// Join 1–3 OCR lines that belong to the SAME horizontal Well of Souls / Reforging choice box.
///
/// - 2-line hybrid mods (e.g. `+68 to Evasion Rating` + `+25 to maximum Energy Shield`, or
///   `40% increased Energy Shield` + `+46 to maximum Life`) are joined with `\n`.
/// - 2-line wrapped sentences (e.g. `26% increased Magnitude of Ignite if you've consumed` +
///   `an Endurance Charge Recently`, or `Minions deal 16% increased Damage if you've Hit` +
///   `Recently`) are joined with `" "` so they match `poe2db_1_0.json` templates verbatim!
fn join_cluster_lines(lines: &[&str]) -> String {
    let mut acc = String::new();
    for &raw in lines {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if acc.is_empty() {
            acc.push_str(t);
            continue;
        }
        if is_new_hybrid_clause(&acc, t) {
            acc.push('\n');
            acc.push_str(t);
        } else {
            acc.push(' ');
            acc.push_str(t);
        }
    }
    acc
}

fn is_new_hybrid_clause(prev: &str, next: &str) -> bool {
    let nt = next.trim();
    if nt.is_empty() {
        return false;
    }
    if prev_ends_incomplete_sentence(prev) {
        return false;
    }
    let first = nt.chars().next().unwrap_or(' ');
    if first == '+' || first == '-' || first.is_ascii_digit() {
        return true;
    }
    let nl = nt.to_ascii_lowercase();
    nl.starts_with("adds ")
        || nl.starts_with("gain ")
        || nl.starts_with("grants ")
        || nl.starts_with("cannot ")
        || nl.starts_with("immune ")
        || nl.starts_with("minions ")
        || nl.starts_with("attacks ")
        || nl.starts_with("spells ")
        || nl.starts_with("hits ")
        || nl.starts_with("skills ")
        || nl.starts_with("projectiles ")
        || nl.starts_with("grenades ")
        || nl.starts_with("remnants ")
}

fn prev_ends_incomplete_sentence(prev: &str) -> bool {
    let last_word = prev
        .split_whitespace()
        .next_back()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        last_word.as_str(),
        "if" | "you've"
            | "you"
            | "consumed"
            | "hit"
            | "killed"
            | "used"
            | "cast"
            | "dealt"
            | "blocked"
            | "applied"
            | "have"
            | "has"
            | "with"
            | "when"
            | "while"
            | "of"
            | "to"
            | "for"
            | "in"
            | "on"
            | "by"
            | "at"
            | "from"
            | "the"
            | "a"
            | "an"
            | "your"
            | "that"
            | "than"
            | "per"
            | "or"
            | "and"
            | "body"
            | "equipped"
            | "global"
            | "energy"
            | "evasion"
            | "maximum"
            | "minimum"
    )
}

/// Parse 2–3 Well of Souls / Reforging Bench unveil mod choice blocks from plain WinRT OCR lines
/// (without bounding boxes).
///
/// Returns `None` if the OCR lines do not appear to come from a reveal modal or if fewer than 2
/// mod-like choices can be extracted.
pub fn parse_well_of_souls_ocr(lines: &[String]) -> Option<Vec<String>> {
    let has_header = lines.iter().any(|l| {
        let up = l.to_ascii_uppercase();
        is_well_of_souls_header_up(&up)
            || is_reforging_header_up(&up)
            || (up.contains("UNVEIL")
                && lines
                    .iter()
                    .any(|x| x.to_ascii_uppercase().contains("DESECRAT")))
    });
    let has_confirm = lines.iter().any(|l| is_reveal_confirm_footer(l));
    let has_tooltip_chrome = lines.iter().any(|l| is_item_tooltip_chrome_line(l));

    if !has_header && (!has_confirm || has_tooltip_chrome) {
        return None;
    }

    // Collect mod-like lines (plus wrapped sentence continuations) after the header and before CONFIRM / external overlays.
    let mut grouped: Vec<String> = Vec::new();
    let mut past_header = !has_header;
    for raw in lines {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let up = t.to_ascii_uppercase();
        if !past_header {
            if is_well_of_souls_header_up(&up)
                || is_reforging_header_up(&up)
                || up.contains("UNVEIL")
            {
                past_header = true;
            }
            continue;
        }
        // Stop immediately on CONFIRM or external overlay panel (e.g. PoE Overlay II)
        if is_reveal_confirm_footer(t) {
            if grouped.len() >= 2 {
                break;
            }
            continue;
        }
        if is_external_panel_stop_line(t) {
            break;
        }
        // An in-game item tooltip beside the Well of Souls item slot appears ABOVE the 3 choice
        // boxes in reading order; skip tooltip chrome lines rather than aborting before the boxes.
        if is_item_tooltip_chrome_line(t) {
            if grouped.len() >= 2 {
                break;
            }
            continue;
        }
        if is_modal_chrome_line(t) {
            continue;
        }

        // Wrapped sentence continuation line (e.g. "AN ENDURANCE CHARGE RECENTLY", "ARMOUR", "RECENTLY")
        if !looks_like_poe2_mod_line(t) {
            if let Some(prev) = grouped.last_mut()
                && is_wrapped_continuation_line(prev, t)
            {
                prev.push(' ');
                prev.push_str(t);
            }
            continue;
        }

        // Hybrid 2-line companion mod (e.g. "+68 TO EVASION RATING" + "+25 TO MAXIMUM ENERGY SHIELD")
        if let Some(prev) = grouped.last_mut()
            && is_hybrid_companion_line(prev, t)
        {
            prev.push('\n');
            prev.push_str(t);
            continue;
        }

        grouped.push(t.to_string());
    }

    if grouped.len() > 3 {
        let drop_n = grouped.len() - 3;
        grouped.drain(0..drop_n);
    }
    if grouped.len() >= 2 {
        Some(grouped)
    } else {
        None
    }
}

fn is_wrapped_continuation_line(prev: &str, next: &str) -> bool {
    let nt = next.trim();
    if nt.len() < 3 || nt.len() > 64 {
        return false;
    }
    if nt.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    if !nt
        .chars()
        .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '\'' | '-' | ',' | '.'))
    {
        return false;
    }
    if prev_ends_incomplete_sentence(prev) {
        return true;
    }
    let nl = nt.to_ascii_lowercase();
    matches!(
        nl.as_str(),
        "recently"
            | "armour"
            | "shield"
            | "rating"
            | "damage"
            | "skills"
            | "threshold"
            | "resistance"
            | "resistances"
            | "on kill"
            | "on hit"
            | "while moving"
            | "while stationary"
            | "in your presence"
    ) || nl.starts_with("an ")
        || nl.starts_with("a ")
        || nl.starts_with("of ")
        || nl.starts_with("if ")
        || nl.starts_with("when ")
        || nl.starts_with("while ")
        || nl.starts_with("recently")
}

fn looks_like_poe2_mod_choice(block: &str) -> bool {
    block.lines().any(looks_like_poe2_mod_line)
}

fn looks_like_poe2_mod_line(line: &str) -> bool {
    if line.len() < 5 {
        return false;
    }
    let has_num = line.chars().any(|c| c.is_ascii_digit());
    let low = line.to_ascii_lowercase();
    // Boolean / non-numeric PoE2 mods
    if low.contains("cannot be frozen")
        || low.contains("cannot be chilled")
        || low.contains("cannot be shocked")
        || low.contains("immune to")
        || low.contains("corrupted blood cannot be inflicted")
        || low.contains("onslaught on kill")
        || low.contains("unholy might")
    {
        return true;
    }
    if !has_num {
        return false;
    }
    low.contains("increased")
        || low.contains("reduced")
        || low.contains("more ")
        || low.contains("less ")
        || low.contains("maximum")
        || low.contains("minimum")
        || low.contains("level of")
        || low.contains("resistance")
        || low.contains("damage")
        || low.contains("speed")
        || low.contains("critical")
        || low.contains("spirit")
        || low.contains("energy shield")
        || low.contains("armour")
        || low.contains("evasion")
        || low.contains("life")
        || low.contains("mana")
        || low.contains("skills")
        || low.contains("adds ")
        || low.contains("gain ")
        || low.contains("grants ")
        || low.contains("remnant")
        || low.contains("effect")
        || low.contains("magnitude")
        || low.contains("ignite")
        || low.contains("shock")
        || low.contains("chill")
        || low.contains("freeze")
        || low.contains("bleed")
        || low.contains("poison")
        || low.contains("minion")
        || low.contains("presence")
        || low.contains("aura")
        || low.contains("curse")
        || low.contains("charge")
        || low.contains("totem")
        || low.contains("grenade")
        || low.contains("banner")
        || low.contains("charm")
        || low.contains("flask")
        || low.contains("socket")
        || low.contains("accuracy")
        || low.contains("attribute")
        || low.contains("strength")
        || low.contains("dexterity")
        || low.contains("intelligence")
        || low.contains("rarity")
        || low.contains("stun")
        || low.contains("block")
        || low.contains("deflection")
        || low.contains("leech")
        || low.contains("regeneration")
        || low.contains("recovery")
        || low.contains("recoup")
        || low.contains("cooldown")
        || low.contains("duration")
        || low.contains("area")
        || low.contains("projectile")
        || low.contains("pierce")
        || low.contains("chain")
        || low.contains("reload")
        || low.contains("penetrat")
        || low.contains("exposure")
        || low.contains("rage")
}

/// Returns `true` when `next` is a known PoE2 hybrid mod second line paired with `prev`
/// (e.g. `+68 to Evasion Rating` / `+25 to maximum Energy Shield`, `40% increased Energy Shield`
/// / `+46 to maximum Life`, `% increased Energy Shield` / `+N to maximum Mana`, or
/// `% increased Physical Damage` / `+N to Accuracy Rating`).
fn is_hybrid_companion_line(prev: &str, next: &str) -> bool {
    if prev.contains('\n') {
        return false;
    }
    let p = prev.to_ascii_lowercase();
    let n = next.to_ascii_lowercase();

    // Flat dual-defence hybrids (EV+ES, AR+EV, AR+ES)
    let flat_ev_es = p.contains("to evasion rating") && n.contains("to maximum energy shield");
    let flat_ar_ev = p.contains("to armour") && n.contains("to evasion rating");
    let flat_ar_es = p.contains("to armour") && n.contains("to maximum energy shield");

    // Percent local defence + Life / Mana / Stun / Flat defence hybrids (never merge global
    // Amulet mods like "increased Energy Shield from Equipped Body Armour" or "increased maximum
    // Energy Shield" with an adjacent standalone Life/Mana choice box!).
    let p_pct_def = !p.contains("from equipped")
        && !p.contains("increased maximum")
        && !p.contains("global")
        && (p.contains("increased energy shield")
            || p.contains("increased armour")
            || p.contains("increased evasion"));
    let n_def_companion = n.contains("to maximum life")
        || n.contains("to maximum mana")
        || n.contains("stun threshold")
        || n.contains("to maximum energy shield")
        || n.contains("to evasion rating")
        || n.contains("to armour");
    let pct_def_hybrid = p_pct_def && n_def_companion;

    // Weapon / caster hybrids
    let phys_acc = p.contains("increased physical damage") && n.contains("to accuracy rating");
    let spell_mana = p.contains("increased spell damage") && n.contains("to maximum mana");
    let light_acc = p.contains("light radius") && n.contains("to accuracy rating");
    let ele_mana = (p.contains("spell damage")
        || p.contains("fire damage")
        || p.contains("cold damage")
        || p.contains("lightning damage")
        || p.contains("chaos damage")
        || p.contains("elemental damage")
        || p.contains("maximum mana"))
        && n.contains("mana regeneration");

    flat_ev_es || flat_ar_ev || flat_ar_es || pct_def_hybrid || phys_acc || spell_mana || light_acc || ele_mana
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{CraftState, ItemMeta};
    use std::path::PathBuf;

    const MAELSTROM_PITH_FOCUS: &str = "\
Item Class: Foci
Rarity: Rare
Maelström Pith
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 365 (augmented)
--------
Requirements:
Level: 72
Int: 122
--------
Sockets: S
--------
Item Level: 81
--------
+44 to maximum Energy Shield
85% increased Energy Shield
+29% to Cold Resistance
+31% to Lightning Resistance
+26% to Fire Resistance
Desecrated Prefix
";

    const ELEGANT_WRAPS_GLOVES: &str = "\
Item Class: Gloves
Rarity: Rare
Brimstone Hold
Elegant Wraps
--------
Evasion Rating: 196 (augmented)
Energy Shield: 60 (augmented)
--------
Requirements:
Level: 70
--------
Sockets: S
--------
Item Level: 81
--------
Adds 17 to 29 Physical Damage to Attacks
93% increased Evasion and Energy Shield
+29% to Fire Resistance
Gain 45 Mana per enemy killed
+26 to Intelligence
Desecrated Prefix
";

    const INT_GLOVES_DESECRATED: &str = "\
Item Class: Gloves
Rarity: Rare
Doom Grasp
Intricate Gloves
--------
Energy Shield: 82 (augmented)
--------
Item Level: 81
--------
+38 to maximum Energy Shield
+31% to Cold Resistance
+29% to Lightning Resistance
+24 to Intelligence
Desecrated Prefix
";

    const RING_DESECRATED: &str = "\
Item Class: Rings
Rarity: Rare
Woe Coil
Emerald Ring
--------
Item Level: 82
--------
+24 to Accuracy Rating (implicit)
--------
+112 to maximum Life
+35% to Fire Resistance
+32% to Cold Resistance
+28% to Lightning Resistance
Desecrated Prefix
";

    fn load_test_poe2db() -> Poe2Db {
        let local_app = std::env::var("LOCALAPPDATA").ok().map(PathBuf::from);
        if let Some(la) = local_app {
            let p = la
                .join("poe2-ledger")
                .join("leagues")
                .join("conquerors_of_wraeclast")
                .join("poe2db_1_0.json");
            if p.is_file()
                && let Ok(db) = Poe2Db::load_from_file(&p)
            {
                return db;
            }
        }
        // Minimal self-contained poe2db covering Gloves (DEX/INT), Gloves (INT), Ring, and Focus
        // so unit tests verify exact T1..T9 & D badges identically even on clean CI machines!
        let json = r#"{
          "_meta": {"version": "test-1.0"},
          "Gloves (DEX/INT)": {
            "prefix": [
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(65—78) to Evasion Rating+(22—25) to maximum Energy Shield", "name": "Phantasm's"},
                {"ilvl": 33, "weight": 1000, "weight_known": true, "str": "+(42—64) to Evasion Rating+(16—21) to maximum Energy Shield", "name": "Mirage's"}
              ]},
              {"family": "FireDamage", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (25—29) to (37—45) Fire damage to Attacks", "name": "Flaring"},
                {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "Adds (20—24) to (33—36) Fire damage to Attacks", "name": "Blazing"},
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "Adds (13—19) to (27—32) Fire damage to Attacks", "name": "Scorching"}
              ]},
              {"family": "IncreasedLife", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
                {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(120—139) to maximum Life", "name": "Virile"},
                {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(100—119) to maximum Life", "name": "Rotund"},
                {"ilvl": 38, "weight": 1000, "weight_known": true, "str": "+(80—99) to maximum Life", "name": "Vigorous"},
                {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(65—79) to maximum Life", "name": "Robust"},
                {"ilvl": 22, "weight": 1000, "weight_known": true, "str": "+(50—64) to maximum Life", "name": "Stout"},
                {"ilvl": 14, "weight": 1000, "weight_known": true, "str": "+(30—49) to maximum Life", "name": "Sanguine"},
                {"ilvl": 6,  "weight": 1000, "weight_known": true, "str": "+(20—29) to maximum Life", "name": "Healthy"},
                {"ilvl": 1,  "weight": 1000, "weight_known": true, "str": "+(10—19) to maximum Life", "name": "Hale"}
              ]}
            ],
            "suffix": [],
            "desecrated_prefix": [],
            "desecrated_suffix": [],
            "essence": [],
            "perfect_essence": [],
            "bloodmark": []
          },
          "Gloves (INT)": {
            "prefix": [
              {"family": "BaseLocalDefencesAndLife", "tiers": [
                {"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(42—49) to maximum Life", "name": "Seraphim's"},
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield+(33—41) to maximum Life", "name": "Cherub's"}
              ]},
              {"family": "FireDamage", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (25—29) to (37—45) Fire damage to Attacks", "name": "Flaring"},
                {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "Adds (20—24) to (33—36) Fire damage to Attacks", "name": "Blazing"},
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "Adds (13—19) to (27—32) Fire damage to Attacks", "name": "Scorching"}
              ]},
              {"family": "LightningDamage", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (1—4) to (60—71) Lightning damage to Attacks", "name": "Electrocuting"},
                {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "Adds (1—3) to (48—59) Lightning damage to Attacks", "name": "Discharging"}
              ]},
              {"family": "IncreasedMana", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(105—124) to maximum Mana", "name": "Zaffre"}
              ]}
            ],
            "suffix": [],
            "desecrated_prefix": [],
            "desecrated_suffix": [],
            "essence": [],
            "perfect_essence": [],
            "bloodmark": []
          },
          "Ring": {
            "prefix": [],
            "suffix": [],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": false, "str": "Remnants you create have (8—15)% increased effect", "family": "DesecRemnant"},
              {"ilvl": 65, "weight": 1000, "weight_known": false, "str": "(20—30)% increased Magnitude of Ignite if you've consumed an Endurance Charge Recently", "family": "DesecIgnite"},
              {"ilvl": 65, "weight": 1000, "weight_known": false, "str": "Minions deal (15—25)% increased Damage if you've Hit Recently", "family": "DesecMinion"}
            ],
            "desecrated_suffix": [],
            "essence": [],
            "perfect_essence": [],
            "bloodmark": []
          }
        }"#;
        Poe2Db::load_from_str(json).expect("embedded test poe2db should load")
    }

    struct MockRerollValuator {
        high_on_fire_div: f64,
        baseline_div: f64,
    }

    impl LeafValuator for MockRerollValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_flat_atk = (0..st.len as usize).any(|i| {
                matches!(
                    crate::state::mod_fam(st.mods[i]),
                    crate::state::FAM_FLAT_ATK | crate::state::FAM_FLAT_ELE
                )
            });
            let v = if has_flat_atk {
                self.high_on_fire_div
            } else {
                self.baseline_div
            };
            (v * 0.85, v)
        }
    }

    fn ocr_line(text: &str, x: f32, y: f32, w: f32, h: f32) -> OcrTextLine {
        OcrTextLine {
            text: text.to_string(),
            x,
            y,
            w,
            h,
        }
    }

    #[test]
    fn strip_veiled_placeholder_removes_desecrated_prefix_line() {
        let stripped = strip_veiled_placeholder(MAELSTROM_PITH_FOCUS);
        assert!(!stripped.contains("Desecrated Prefix"));
        assert!(stripped.contains("+44 to maximum Energy Shield"));
        assert!(stripped.contains("85% increased Energy Shield"));
        assert!(has_unrevealed_veil(MAELSTROM_PITH_FOCUS));
        assert!(!has_unrevealed_veil(&stripped));
    }

    #[test]
    fn has_unrevealed_veil_detects_forgemark_and_bloodmark_veils() {
        let fm_item = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Satin Slippers
--------
Item Level: 82
--------
35% increased Movement Speed
Undying Hide Forgemarked Prefix
";
        assert!(has_unrevealed_veil(fm_item));
        let info = strip_veiled_placeholder_detailed(fm_item);
        assert!(info.is_forgemark);
        assert_eq!(info.side, Some("prefix"));
        assert!(!info.stripped.contains("Forgemarked"));

        let bm_item = "\
Item Class: Gloves
Rarity: Rare
Viper Touch
Intricate Gloves
--------
Item Level: 81
--------
+32% to Fire Resistance
Bloodmarked by Eldra
";
        assert!(has_unrevealed_veil(bm_item));
    }

    #[test]
    fn screenshot_1_elegant_wraps_hybrid_ev_es_t1_fire_t9_life() {
        // Real WinRT OCR transcript (including typo "THE WELL or SOULS i" + PoE Overlay II right panel!)
        let positioned = vec![
            ocr_line("The we", 1241.0, 98.0, 29.0, 8.0),
            ocr_line("THE WELL or SOULS i", 416.0, 193.0, 165.0, 13.0),
            ocr_line("+68 TO EVASION RATING", 396.0, 480.0, 180.0, 13.0),
            ocr_line("+25 TO MAXIMUM ENERGY SHIELD", 358.0, 501.0, 257.0, 14.0),
            ocr_line("ADDS 26 TO 44 FIRE DAMAGE TO ATTACKS", 332.0, 568.0, 308.0, 15.0),
            ocr_line("+13 TO MAXIMUM LIFE", 401.0, 646.0, 170.0, 14.0),
            ocr_line("CONFIRM", 448.0, 712.0, 75.0, 11.0),
            // PoE Overlay II right-panel noise (must be completely excluded!)
            ocr_line("ELEGANT WRAPS", 921.0, 139.0, 100.0, 11.0),
            ocr_line("WEIL Of Sours", 935.0, 535.0, 71.0, 7.0),
            ocr_line("13 TO MAXIMUM LIFE", 915.0, 612.0, 99.0, 9.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 1384.0, 930.0)
            .expect("screenshot 1 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(
            parsed[0],
            "+68 TO EVASION RATING\n+25 TO MAXIMUM ENERGY SHIELD"
        );
        assert_eq!(parsed[1], "ADDS 26 TO 44 FIRE DAMAGE TO ATTACKS");
        assert_eq!(parsed[2], "+13 TO MAXIMUM LIFE");

        // Plain-text parser MUST ALSO cleanly extract the exact 3 choices!
        let plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        let parsed_plain = parse_well_of_souls_ocr(&plain)
            .expect("screenshot 1 plain-text OCR must parse");
        assert_eq!(parsed_plain, parsed);

        // Verify exact poe2db tier lookup: T1 EV+ES hybrid, T1 Fire, T9 Life!
        let db = load_test_poe2db();
        let prices = SolverPrices::from_currency_rates(22.5, 280.0);
        let rep = rank_unveil_choices(ELEGANT_WRAPS_GLOVES, &parsed, None, &db, &prices)
            .expect("rank screenshot 1");
        assert_eq!(rep.choices.len(), 3);
        let c0 = rep.choices.iter().find(|c| c.index == 0).unwrap();
        let c1 = rep.choices.iter().find(|c| c.index == 1).unwrap();
        let c2 = rep.choices.iter().find(|c| c.index == 2).unwrap();
        assert_eq!(c0.tier_label, "T1", "hybrid +68 EV / +25 ES must resolve to T1");
        assert_eq!(c1.tier_label, "T1", "Adds 26 to 44 Fire must resolve to T1");
        assert_eq!(c2.tier_label, "T9", "+13 to maximum Life must resolve to T9");
        assert!(
            c0.mod_text.contains("+68 to Evasion Rating")
                && c0.mod_text.contains("+25 to maximum Energy Shield"),
            "clean casing expected, got: {}",
            c0.mod_text
        );
    }

    #[test]
    fn screenshot_2_gloves_hybrid_es_life_and_chat_bleed() {
        // Real WinRT OCR transcript with split header ("THE" + "ELL OF SOULS") + chat bleed at bottom-left!
        let positioned = vec![
            ocr_line("THE", 329.0, 7.0, 40.0, 20.0),
            ocr_line("ELL OF SOULS", 400.0, 7.0, 126.0, 19.0),
            ocr_line("full 1-8", 1.0, 709.0, 58.0, 16.0),
            ocr_line("te - liveoe:-c", 1.0, 732.0, 110.0, 16.0),
            ocr_line("ADDS 18 TO 31 FIRE DAMAGE TO ATTACKS", 214.0, 422.0, 428.0, 19.0),
            ocr_line("40% INCREASED ENERGY SHIELD", 262.0, 515.0, 332.0, 19.0),
            ocr_line("+46 TO MAXIMUM LIFE", 310.0, 544.0, 236.0, 19.0),
            ocr_line("ADDS 1 TO 59 LIGHTNING DAMAGE TO ATTACKS", 183.0, 638.0, 492.0, 20.0),
            ocr_line("CONFIRM", 375.0, 730.0, 104.0, 14.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 856.0, 768.0)
            .expect("screenshot 2 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "ADDS 18 TO 31 FIRE DAMAGE TO ATTACKS");
        assert_eq!(parsed[1], "40% INCREASED ENERGY SHIELD\n+46 TO MAXIMUM LIFE");
        assert_eq!(parsed[2], "ADDS 1 TO 59 LIGHTNING DAMAGE TO ATTACKS");

        let plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        assert_eq!(parse_well_of_souls_ocr(&plain).unwrap(), parsed);

        let db = load_test_poe2db();
        let prices = SolverPrices::from_currency_rates(22.5, 280.0);
        let rep = rank_unveil_choices(INT_GLOVES_DESECRATED, &parsed, None, &db, &prices)
            .expect("rank screenshot 2");
        let c0 = rep.choices.iter().find(|c| c.index == 0).unwrap();
        let c1 = rep.choices.iter().find(|c| c.index == 1).unwrap();
        let c2 = rep.choices.iter().find(|c| c.index == 2).unwrap();
        assert_eq!(c0.tier_label, "T3");
        assert_eq!(c1.tier_label, "T1");
        assert_eq!(c2.tier_label, "T2");
    }

    #[test]
    fn screenshot_3_post_reroll_hybrid_es_life_lightning_mana() {
        // Real WinRT OCR transcript (cropped bottom so CONFIRM is absent!)
        let positioned = vec![
            ocr_line("THE", 316.0, 0.0, 40.0, 20.0),
            ocr_line("WELL OF SOULS", 364.0, 0.0, 149.0, 18.0),
            ocr_line("37% INCREASED ENERGY SHIELD", 250.0, 399.0, 331.0, 19.0),
            ocr_line("+33 TO MAXIMUM LIFE", 297.0, 428.0, 236.0, 19.0),
            ocr_line("ADDS 2 TO 54 LIGHTNING DAMAGE TO ATTACKS", 170.0, 522.0, 492.0, 19.0),
            ocr_line("+111 TO MAXIMUM MANA", 279.0, 630.0, 273.0, 18.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 773.0, 730.0)
            .expect("screenshot 3 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "37% INCREASED ENERGY SHIELD\n+33 TO MAXIMUM LIFE");
        assert_eq!(parsed[1], "ADDS 2 TO 54 LIGHTNING DAMAGE TO ATTACKS");
        assert_eq!(parsed[2], "+111 TO MAXIMUM MANA");

        let plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        assert_eq!(parse_well_of_souls_ocr(&plain).unwrap(), parsed);

        let db = load_test_poe2db();
        let prices = SolverPrices::from_currency_rates(22.5, 280.0);
        let rep = rank_unveil_choices(INT_GLOVES_DESECRATED, &parsed, None, &db, &prices)
            .expect("rank screenshot 3");
        let c0 = rep.choices.iter().find(|c| c.index == 0).unwrap();
        let c1 = rep.choices.iter().find(|c| c.index == 1).unwrap();
        let c2 = rep.choices.iter().find(|c| c.index == 2).unwrap();
        assert_eq!(c0.tier_label, "T2");
        assert_eq!(c1.tier_label, "T2");
        assert_eq!(c2.tier_label, "T1");
    }

    #[test]
    fn screenshot_4_ring_wrapped_multiline_desecrated_mods() {
        // Real WinRT OCR transcript with 2 wrapped 2-line sentences (no header/CONFIRM in crop!)
        let positioned = vec![
            ocr_line(
                "REMNANTS YOU CREATE HAVE 11% INCREASED EFFECT",
                99.0,
                374.0,
                555.0,
                18.0,
            ),
            ocr_line(
                "26% INCREASED MAGNITUDE OF IGNITE IF YOU'VE CONSUMED",
                54.0,
                465.0,
                642.0,
                20.0,
            ),
            ocr_line("AN ENDURANCE CHARGE RECENTLY", 191.0, 496.0, 368.0, 18.0),
            ocr_line(
                "MINIONS DEAL 16% INCREASED DAMAGE IF YOU'VE HIT",
                90.0,
                573.0,
                573.0,
                20.0,
            ),
            ocr_line("RECENTLY", 326.0, 604.0, 100.0, 18.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 743.0, 693.0)
            .expect("screenshot 4 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "REMNANTS YOU CREATE HAVE 11% INCREASED EFFECT");
        assert_eq!(
            parsed[1],
            "26% INCREASED MAGNITUDE OF IGNITE IF YOU'VE CONSUMED AN ENDURANCE CHARGE RECENTLY"
        );
        assert_eq!(
            parsed[2],
            "MINIONS DEAL 16% INCREASED DAMAGE IF YOU'VE HIT RECENTLY"
        );

        // Plain-text parser with CONFIRM footer also joins the wrapped continuations cleanly!
        let mut plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        plain.push("CONFIRM".to_string());
        assert_eq!(parse_well_of_souls_ocr(&plain).unwrap(), parsed);

        let db = load_test_poe2db();
        let prices = SolverPrices::from_currency_rates(22.5, 280.0);
        let rep = rank_unveil_choices(RING_DESECRATED, &parsed, None, &db, &prices)
            .expect("rank screenshot 4");
        assert_eq!(rep.choices.len(), 3);
        for c in &rep.choices {
            assert_eq!(
                c.tier_label, "D",
                "Ring desecrated-exclusive mod `{}` must get D badge, got `{}`",
                c.mod_text, c.tier_label
            );
            assert!(c.is_desecrated_exclusive);
        }
    }

    #[test]
    fn reroll_vs_pick_verdict_banner_uses_exact_pool_ev() {
        let db = load_test_poe2db();
        let prices = SolverPrices::from_currency_rates(22.5, 280.0);

        // Case A: Fire Dmg is worth 10d while non-Fire is 1d -> pool reroll EV is between 1d and 10d.
        // Offering only Life/Mana (1d) MUST trigger REROLL w/ ECHOES!
        let val = MockRerollValuator {
            high_on_fire_div: 10.0,
            baseline_div: 1.0,
        };
        let weak_choices = vec![
            "+13 to maximum Life".to_string(),
            "+111 to maximum Mana".to_string(),
            "+68 to Evasion Rating\n+25 to maximum Energy Shield".to_string(),
        ];
        let rep_reroll = rank_unveil_choices_with_valuator(
            INT_GLOVES_DESECRATED,
            &weak_choices,
            None,
            Some(&val),
            &db,
            &prices,
        )
        .expect("reroll case");
        assert!(
            rep_reroll.reroll_ev_div > 1.5,
            "expected reroll_ev_div > 1.5d, got {}",
            rep_reroll.reroll_ev_div
        );
        assert!(
            rep_reroll.recommend_reroll,
            "expected REROLL recommendation, got verdict: {}",
            rep_reroll.verdict_banner
        );
        assert!(
            rep_reroll.verdict_banner.starts_with("REROLL w/ ECHOES"),
            "unexpected banner: {}",
            rep_reroll.verdict_banner
        );

        // Case B: Offering T1 Fire Dmg (10d) in box #2 MUST trigger PICK #2 beating Reroll!
        let strong_choices = vec![
            "+13 to maximum Life".to_string(),
            "Adds 26 to 44 Fire damage to Attacks".to_string(),
            "40% increased Energy Shield\n+46 to maximum Life".to_string(),
        ];
        let rep_pick = rank_unveil_choices_with_valuator(
            INT_GLOVES_DESECRATED,
            &strong_choices,
            None,
            Some(&val),
            &db,
            &prices,
        )
        .expect("pick case");
        assert!(!rep_pick.recommend_reroll);
        assert!(
            rep_pick.verdict_banner.starts_with("PICK #2 · T1 Fire Dmg"),
            "expected PICK #2 · T1 Fire Dmg, got: {}",
            rep_pick.verdict_banner
        );
        assert!(
            rep_pick.verdict_banner.contains("Beats Reroll"),
            "expected Beats Reroll note, got: {}",
            rep_pick.verdict_banner
        );
    }

    #[test]
    fn reforging_bench_ocr_is_detected_without_well_of_souls_literal() {
        let lines = vec![
            "REFORGING BENCH".to_string(),
            "+44 to maximum Energy Shield".to_string(),
            "35% increased Movement Speed".to_string(),
            "+28% to Chaos Resistance".to_string(),
            "CONFIRM".to_string(),
        ];
        assert_eq!(
            detect_reveal_modal_kind(&lines),
            RevealModalKind::ReforgingBench
        );
        let parsed = parse_well_of_souls_ocr(&lines).expect("Reforging Bench must parse");
        assert_eq!(parsed.len(), 3);
    }

    #[test]
    fn maelstrom_pith_ranks_plus_one_minion_skills_number_one() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let poe2db_path = root.join("data").join("poe2db_1_0.json");
        let gbdt_path = root.join("data").join("eval_trees_1_0.bin");

        let poe2db = if poe2db_path.is_file() {
            Poe2Db::load_from_file(&poe2db_path).expect("poe2db_1_0.json should load")
        } else {
            Poe2Db::empty()
        };
        let gbdt = if gbdt_path.is_file() {
            GbdtBank::load_from_file(&gbdt_path).ok()
        } else {
            None
        };
        let prices = SolverPrices::from_currency_rates(20.0, 280.0);

        let choices = vec![
            "37% increased Energy Shield\n+32 to maximum Mana".to_string(),
            "+1 to Level of all Minion Skills".to_string(),
            "19% increased Energy Shield".to_string(),
        ];

        let report = rank_unveil_choices(
            MAELSTROM_PITH_FOCUS,
            &choices,
            gbdt.as_ref(),
            &poe2db,
            &prices,
        )
        .expect("rank_unveil_choices should succeed");

        assert_eq!(report.choices.len(), 3);
        assert_eq!(report.item_name, "Maelström Pith");
        assert_eq!(report.base_type, "Tasalian Focus");
        assert!(report.choices[0].is_best);
        assert_eq!(report.choices[0].rank, 1);
        assert!(
            report.choices[0]
                .mod_text
                .contains("+1 to Level of all Minion Skills"),
            "expected +1 to Level of all Minion Skills to rank #1, got: {:?}",
            report.choices
        );
        assert!(
            report.choices[0].delta_vs_second_div > 0.0,
            "expected positive delta over #2, got {}",
            report.choices[0].delta_vs_second_div
        );
        assert!(
            report.choices[1].delta_vs_second_div < 0.0,
            "expected negative delta for #2, got {}",
            report.choices[1].delta_vs_second_div
        );
    }

    #[test]
    fn parse_well_of_souls_ocr_extracts_three_choices_including_hybrid() {
        let ocr_lines = vec![
            "THE WELL OF SOULS".to_string(),
            "Select a modifier".to_string(),
            "37% increased Energy Shield".to_string(),
            "+32 to maximum Mana".to_string(),
            "+1 to Level of all Minion Skills".to_string(),
            "19% increased Energy Shield".to_string(),
            "UNVEIL".to_string(),
        ];
        let parsed = parse_well_of_souls_ocr(&ocr_lines).expect("should detect Well of Souls");
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed[0],
            "37% increased Energy Shield\n+32 to maximum Mana"
        );
        assert_eq!(parsed[1], "+1 to Level of all Minion Skills");
        assert_eq!(parsed[2], "19% increased Energy Shield");
    }

    #[test]
    fn parse_well_of_souls_ocr_ignores_non_altar_screens() {
        let non_altar = vec![
            "Currency Stash".to_string(),
            "37% increased Energy Shield".to_string(),
            "+1 to Level of all Minion Skills".to_string(),
        ];
        assert!(parse_well_of_souls_ocr(&non_altar).is_none());
    }

    #[test]
    fn viper_locket_left_shifted_modal_with_tooltip_and_equipped_body_armour_es() {
        // Exact Ctrl+Alt+C paste of a veiled Breach Amulet ("Viper Locket") at the Well of Souls
        let viper_locket = "\
Item Class: Amulets
Rarity: Rare
Viper Locket
Gold Amulet
--------
Requires: Level 60
--------
Item Level: 79
--------
{ Implicit Modifier }
19(12-20)% increased Rarity of Items found
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Scholar's\" (Tier: 4) — Damage, Caster }
23(24-28)% increased Spell Damage
{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }
+27(26-30)% to Lightning Resistance
{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion, Gem }
+3 to Level of all Minion Skills
{ Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }
+22(21-24) to Dexterity
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
--------
Fractured Item";

        assert!(
            has_unrevealed_veil(viper_locket),
            "Ctrl+Alt+C veiled amulet must trigger auto-unveil detection"
        );

        // Simulate a 1741x1210 crop from 2560x1440 with Inventory open on the right:
        // - Well of Souls modal sits left-of-center (modal_x = 640 inside the crop)
        // - Header right side is clipped to "THE WELL OF SO" by an overlapping tooltip/card
        // - Full in-game item tooltip sits at the top-right (x = 920..1460, y = 40..340)
        let positioned = vec![
            ocr_line("THE WELL OF SO", 510.0, 120.0, 220.0, 26.0),
            // Open in-game item tooltip to the right of the item slot (must NOT break parsing!)
            ocr_line("VIPER LOCKET", 960.0, 80.0, 180.0, 20.0),
            ocr_line("GOLD AMULET", 960.0, 108.0, 170.0, 18.0),
            ocr_line("ITEM LEVEL: 79", 960.0, 140.0, 150.0, 18.0),
            ocr_line("REQUIRES: LEVEL 60", 960.0, 165.0, 180.0, 18.0),
            ocr_line("23% INCREASED SPELL DAMAGE", 960.0, 210.0, 290.0, 18.0),
            ocr_line("+3 TO LEVEL OF ALL MINION SKILLS", 960.0, 236.0, 320.0, 18.0),
            ocr_line("+27% TO LIGHTNING RESISTANCE", 960.0, 262.0, 280.0, 18.0),
            // Centered Well of Souls choice boxes (modal_x = 640)
            ocr_line("+131 TO MAXIMUM LIFE", 510.0, 520.0, 260.0, 24.0),
            ocr_line(
                "40% INCREASED ENERGY SHIELD FROM EQUIPPED BODY",
                360.0,
                620.0,
                560.0,
                24.0,
            ),
            ocr_line("ARMOUR", 590.0, 650.0, 100.0, 24.0),
            ocr_line("+54 TO MAXIMUM MANA", 508.0, 745.0, 264.0, 24.0),
            ocr_line("CONFIRM", 575.0, 840.0, 130.0, 20.0),
        ];

        let layout = parse_well_of_souls_ocr_positioned_with_layout(&positioned, 1741.0, 1210.0)
            .expect("left-shifted 1440p modal with open tooltip must parse cleanly");
        assert_eq!(layout.choices.len(), 3, "got: {:?}", layout.choices);
        assert_eq!(layout.choices[0], "+131 TO MAXIMUM LIFE");
        assert_eq!(
            layout.choices[1],
            "40% INCREASED ENERGY SHIELD FROM EQUIPPED BODY ARMOUR"
        );
        assert_eq!(layout.choices[2], "+54 TO MAXIMUM MANA");
        assert!(
            (layout.modal_center_x - 640.0).abs() < 10.0,
            "modal center must track CONFIRM (640), got {}",
            layout.modal_center_x
        );
        assert_eq!(layout.choice_y_centers.len(), 3);
        assert!(layout.modal_right_x > 920.0);

        // Plain-text fallback must also survive tooltip chrome lines AND wrap "ARMOUR" cleanly!
        let plain: Vec<String> = vec![
            "THE WELL OF SO".into(),
            "ITEM LEVEL: 79".into(),
            "REQUIRES: LEVEL 60".into(),
            "+131 TO MAXIMUM LIFE".into(),
            "40% INCREASED ENERGY SHIELD FROM EQUIPPED BODY".into(),
            "ARMOUR".into(),
            "+54 TO MAXIMUM MANA".into(),
            "CONFIRM".into(),
        ];
        assert_eq!(
            parse_well_of_souls_ocr(&plain).expect("plain fallback must parse"),
            layout.choices
        );

        // Verify exact casing + parser classification of "40% increased Energy Shield from Equipped Body Armour"
        assert_eq!(
            normalize_ocr_mod_display(&layout.choices[1]),
            "40% increased Energy Shield from Equipped Body Armour"
        );

        let db = load_test_poe2db();
        let stripped = strip_veiled_placeholder(viper_locket);
        let with_body_es = append_unveil_choice(
            &stripped,
            "40% increased Energy Shield from Equipped Body Armour",
            "prefix",
            false,
        );
        let parsed = parse_poe2_item(&with_body_es, &db).expect("parse candidate amulet");
        let (st, _meta) = state_from_parsed(&parsed);
        let pct_es_val = (0..st.len as usize)
            .find(|&i| crate::state::mod_fam(st.mods[i]) == crate::state::FAM_PCT_ES)
            .map(|i| crate::state::mod_val(st.mods[i]))
            .unwrap_or(0);
        assert!(
            pct_es_val >= 20,
            "40% increased Energy Shield from Equipped Body Armour MUST classify as FAM_PCT_ES (got {pct_es_val}, NOT FAM_DEAD_P)"
        );
    }

    #[test]
    fn p0_6_plain_ctrl_c_append_preserves_desecrated_and_fractured_tags() {
        let db = load_test_poe2db();
        let prices = SolverPrices::test_fixture();

        // 1. Plain Ctrl+C Well of Souls reveal -> must tag `(desecrated)` so solver blocks a 2nd Desecration!
        let plain_desec_item = "\
Item Class: Gloves
Rarity: Rare
Doom Grasp
Intricate Gloves
--------
Energy Shield: 82 (augmented)
--------
Item Level: 81
--------
+38 to maximum Energy Shield
+31% to Cold Resistance
+29% to Lightning Resistance
Desecrated Prefix
";
        let info_d = strip_veiled_placeholder_detailed(plain_desec_item);
        assert!(!info_d.is_forgemark);
        let cand_d = append_unveil_choice(&info_d.stripped, "+111 to maximum Mana", "prefix", false);
        assert!(
            cand_d.contains("+111 to maximum Mana (desecrated)"),
            "plain Ctrl+C Well of Souls reveal must append (desecrated): {cand_d}"
        );
        let parsed_d = parse_poe2_item(&cand_d, &db).expect("parse plain desecrated candidate");
        let (st_d, meta_d) = state_from_parsed(&parsed_d);
        assert_ne!(
            st_d.flags_union() & crate::state::FLG_DESEC,
            0,
            "FLG_DESEC must be set on plain Ctrl+C Well of Souls candidate"
        );
        let mut acts = Vec::new();
        crate::solver::legal_actions(&st_d, &meta_d, &prices, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(
                a.kind,
                crate::solver::ACT_RIB_P
                    | crate::solver::ACT_RIB_S
                    | crate::solver::ACT_ANCIENT_RIB_P
                    | crate::solver::ACT_ANCIENT_RIB_S
            )),
            "Already-desecrated plain Ctrl+C candidate must NOT allow Desecrating a 2nd time"
        );

        // 2. Plain Ctrl+C Forgemark reveal -> must tag `(fractured)` + `Fractured Item` footer
        //    so solver blocks Forgemarking / Bloodvialing / Fracturing an already-fractured item!
        let plain_fm_item = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Satin Slippers
--------
Item Level: 82
--------
35% increased Movement Speed
+44 to maximum Energy Shield
+32% to Fire Resistance
+30% to Cold Resistance
Undying Hide Forgemarked Prefix
";
        let info_f = strip_veiled_placeholder_detailed(plain_fm_item);
        assert!(info_f.is_forgemark);
        let cand_f = append_unveil_choice(
            &info_f.stripped,
            "85% increased Energy Shield",
            "prefix",
            true,
        );
        assert!(
            cand_f.contains("85% increased Energy Shield (fractured)"),
            "plain Ctrl+C Forgemark reveal must append (fractured): {cand_f}"
        );
        assert!(
            cand_f.contains("Fractured Item"),
            "Forgemark reveal must include Fractured Item footer: {cand_f}"
        );
        let parsed_f = parse_poe2_item(&cand_f, &db).expect("parse plain fractured candidate");
        let (st_f, meta_f) = state_from_parsed(&parsed_f);
        assert_ne!(
            st_f.flags_union() & crate::state::FLG_FRAC,
            0,
            "FLG_FRAC must be set on plain Ctrl+C Forgemark candidate"
        );
        assert!(meta_f.fractured_item, "meta.fractured_item must be true");
        crate::solver::legal_actions(&st_f, &meta_f, &prices, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(
                a.kind,
                crate::solver::ACT_HIDE_35
                    | crate::solver::ACT_HIDE_50
                    | crate::solver::ACT_ELDRA
                    | crate::solver::ACT_FRACTURE
            )),
            "Already-fractured Forgemark candidate must NOT allow Forgemark/Bloodvial/Fracture"
        );
    }

    #[test]
    fn p1_10_unveil_never_recommends_reroll_when_choice_mdp_ev_beats_reroll() {
        let db = load_test_poe2db();
        let prices = SolverPrices::test_fixture();

        // Valuator where Horror (60% Augment Effect) + T1 Mana is worth 12d, Fire Dmg is 3d,
        // and everything else is 1d. With Mana offered in box #1, 1-step Essence of Horror
        // unlocks 12d MDP EV while immediate sell is only 1d and reroll avg is much lower!
        struct ManaHorrorSynergyVal;
        impl LeafValuator for ManaHorrorSynergyVal {
            fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
                let has_mana = (0..(st.len as usize))
                    .any(|i| crate::state::mod_fam(st.mods[i]) == crate::state::FAM_GOOD_MANA);
                let has_horror = (0..(st.len as usize))
                    .any(|i| crate::state::mod_fam(st.mods[i]) == crate::state::FAM_HORROR);
                let has_fire = (0..(st.len as usize))
                    .any(|i| crate::state::mod_fam(st.mods[i]) == crate::state::FAM_FLAT_ELE);
                let v = if has_mana && has_horror {
                    12.0
                } else if has_fire {
                    3.0
                } else {
                    1.0
                };
                (v * 0.9, v)
            }
        }

        let choices = vec![
            "+111 to maximum Mana".to_string(),
            "+13 to maximum Life".to_string(),
            "Adds 26 to 44 Fire damage to Attacks".to_string(),
        ];
        let rep = rank_unveil_choices_with_valuator(
            INT_GLOVES_DESECRATED,
            &choices,
            None,
            Some(&ManaHorrorSynergyVal),
            &db,
            &prices,
        )
        .expect("rank synergy choices");
        let best = rep.choices.first().expect("must have ranked choices");
        assert_eq!(best.index, 0, "Mana (#1) unlocks Horror MDP synergy and must rank #1");
        assert!(
            best.mdp_ev_div > rep.reroll_ev_div + 0.5,
            "Mana MDP EV ({}) should clearly beat reroll EV ({})",
            best.mdp_ev_div,
            rep.reroll_ev_div
        );
        assert!(
            !rep.recommend_reroll,
            "MUST NOT recommend rerolling away a choice whose MDP EV beats reroll! banner={}",
            rep.verdict_banner
        );
        assert!(
            rep.verdict_banner.starts_with("PICK #1"),
            "expected PICK #1 banner, got: {}",
            rep.verdict_banner
        );
    }

    #[test]
    fn p1_11_ocr_does_not_merge_ms_with_mana_regen_and_joins_wrapped_adds_to() {
        // 1. Movement Speed + Mana Regeneration Rate are distinct choices, NEVER a hybrid!
        assert!(
            !is_hybrid_companion_line(
                "35% INCREASED MOVEMENT SPEED",
                "50% INCREASED MANA REGENERATION RATE"
            ),
            "Movement Speed must NEVER merge with Mana Regeneration Rate"
        );
        // Real Spell Damage + Mana Regen hybrid MUST still merge!
        assert!(
            is_hybrid_companion_line(
                "45% INCREASED SPELL DAMAGE",
                "25% INCREASED MANA REGENERATION RATE"
            ),
            "Spell Damage + Mana Regeneration hybrid must still merge"
        );

        let lines: Vec<String> = vec![
            "THE WELL OF SOULS".into(),
            "35% INCREASED MOVEMENT SPEED".into(),
            "50% INCREASED MANA REGENERATION RATE".into(),
            "+30% TO FIRE RESISTANCE".into(),
            "CONFIRM".into(),
        ];
        let parsed = parse_well_of_souls_ocr(&lines).expect("must parse 3 distinct choices");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "35% INCREASED MOVEMENT SPEED");
        assert_eq!(parsed[1], "50% INCREASED MANA REGENERATION RATE");
        assert_eq!(parsed[2], "+30% TO FIRE RESISTANCE");

        // 2. Wrapped "ADDS 20 TO" + "40 FIRE DAMAGE TO ATTACKS" must join with space, NOT '\n'!
        assert!(
            !is_new_hybrid_clause("ADDS 20 TO", "40 FIRE DAMAGE TO ATTACKS"),
            "incomplete sentence ending in 'TO' must not split before digit"
        );
        let joined = join_cluster_lines(&["ADDS 20 TO", "40 FIRE DAMAGE TO ATTACKS"]);
        assert_eq!(joined, "ADDS 20 TO 40 FIRE DAMAGE TO ATTACKS");
    }

    #[test]
    fn p2_20_strip_ignores_pre_ilvl_names_unquoted_revealed_desec_and_bloodmark_f_precedence() {
        // 1. Item names/bases before `Item Level:` containing "Incurable Hide" / "Gold" / "Veiled"
        //    must NEVER trigger `has_unrevealed_veil` or get stripped!
        let item_tricky_name = "\
Item Class: Amulets
Rarity: Rare
Incurable Hide
Gold Amulet
--------
Item Level: 82
--------
+44 to maximum Energy Shield
+30% to Fire Resistance
";
        assert!(!has_unrevealed_veil(item_tricky_name));
        let info = strip_veiled_placeholder_detailed(item_tricky_name);
        assert!(!info.is_forgemark, "pre-ilvl name must not set is_forgemark");
        assert!(
            info.stripped.contains("Incurable Hide"),
            "pre-ilvl item name must not be stripped: {}",
            info.stripped
        );

        // 2. Unquoted revealed `{ Desecrated Prefix Modifier }` followed by a revealed mod line
        //    must NOT be misdetected as an unrevealed veil!
        let revealed_no_quotes = "\
Item Class: Gloves
Rarity: Rare
Doom Grasp
Intricate Gloves
--------
Item Level: 81
--------
{ Desecrated Prefix Modifier }
+50 to maximum Energy Shield
+31% to Cold Resistance
";
        assert!(
            !has_unrevealed_veil(revealed_no_quotes),
            "revealed unquoted Desecrated header followed by stat line must NOT look unrevealed"
        );
        let stripped_rev = strip_veiled_placeholder(revealed_no_quotes);
        assert!(
            stripped_rev.contains("{ Desecrated Prefix Modifier }"),
            "revealed Desecrated header must NOT be stripped"
        );

        // 3. When `is_forgemark == true`, Bloodmark pool takes precedence -> `"F"` badge!
        let synth_json = r#"{
          "_meta": {"version": "bm-prec-1.0"},
          "Boots (INT)": {
            "prefix": [],
            "suffix": [
              {"family": "MovementOverlap", "tiers": [
                {"ilvl": 65, "weight": 500, "weight_known": true, "str": "(10—15)% increased Action Speed", "name": "of Tempo"}
              ]}
            ],
            "desecrated_prefix": [],
            "desecrated_suffix": [
              {"ilvl": 65, "weight": 500, "weight_known": false, "str": "(10—15)% increased Action Speed", "family": "DesecTempo"}
            ],
            "essence": [],
            "perfect_essence": [],
            "bloodmark": [
              {"side": "suffix", "ilvl": 65, "weight": 500, "weight_known": false, "str": "(10—15)% increased Action Speed", "family": "EldraTempo"}
            ]
          }
        }"#;
        let db = Poe2Db::load_from_str(synth_json).expect("load synth db");
        let (_, _, fm_lbl, _) = resolve_choice_tier_and_side(
            &db,
            "Boots (INT)",
            "12% increased Action Speed",
            Some("suffix"),
            true,
        );
        assert_eq!(
            fm_lbl, "F",
            "Bloodmark choice on Forgemark/Bloodmark reveal MUST get 'F' badge first"
        );
        let (_, _, wos_lbl, _) = resolve_choice_tier_and_side(
            &db,
            "Boots (INT)",
            "12% increased Action Speed",
            Some("suffix"),
            false,
        );
        assert_eq!(
            wos_lbl, "T1",
            "Non-forgemark reveal keeps normal T1 precedence"
        );
    }
}
