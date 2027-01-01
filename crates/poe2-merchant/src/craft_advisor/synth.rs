//! Pure deterministic PoE2 item-text synthesizer (`craft_advisor::synth`).
//!
//! Produces concrete, `poe2price -m`-ready PoE2 clipboard texts for hypothetical crafting
//! outcomes (mod removal/addition, Catalyst quality scaling, `Void Flux` Ele->Chaos Res,
//! and `Essence of Horror` + `Q20` + `2× Greater Iron Rune` defence projection).
//!
//! Zero I/O, zero network, 100% deterministic, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::poe2price::normalize_ctrl_alt_c_for_poe2price;
use poe2_craft_solver::{
    ParsedItem, ParsedMod, Poe2Db, infer_plain_mod_side, parse_poe2_item, projected_defences,
    state_from_parsed,
};

/// Canonical modifier text for `Essence of Horror` on Gloves / Boots / Helmets.
pub const HORROR_MOD_TEXT: &str = "60% increased effect of Socketed Augment Items";

/// Canonical modifier text for `Essence of the Breach` on Amulets & Rings.
pub const BREACH_MAX_QUALITY_MOD_TEXT: &str = "+20% to Maximum Quality";

/// Canonical rune modifier line for `Astrid's Creativity` (consumes 1 rune socket, raises Crafted cap to 2).
pub const ASTRIDS_CREATIVITY_RUNE_LINE: &str = "Can have 1 additional Crafted Modifier (rune)";

/// Rewrite the `Rarity: ...` header line of a synthesized item (e.g. `Normal` -> `Magic` or
/// `Magic` -> `Rare`) so downstream pricing evaluates the upgraded rarity accurately.
pub fn set_item_rarity(text: &str, new_rarity: &str) -> String {
    set_item_rarity_and_base(text, new_rarity, "")
}

/// Rewrite `Rarity: ...` AND, when upgrading a Normal/Magic item whose header carries an affixed
/// Magic title (e.g. `Vaal Gloves of Conquest` or `Unassailable Vaal Gloves`) to `Rare`/`Magic`,
/// normalize that single title line to the canonical `base_type` (`Vaal Gloves`) so downstream
/// `parse_poe2_item`, `LocalFactorModel`, and `canonical_state_hash` never mistake a Magic title
/// for an unknown base type.
pub fn set_item_rarity_and_base(text: &str, new_rarity: &str, base_type: &str) -> String {
    let clean_base = base_type.trim();
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let first_sep = lines
        .iter()
        .position(|l| l.trim().starts_with("--------"))
        .unwrap_or(lines.len());
    let rarity_idx = lines[..first_sep]
        .iter()
        .position(|l| l.trim_start().starts_with("Rarity:"));

    // Count non-empty lines after `Rarity:` inside the header section (1 line = Normal/Magic base
    // or Magic affixed title; 2 lines = Rare name + base type).
    let name_line_indices: Vec<usize> = match rarity_idx {
        Some(ri) => ((ri + 1)..first_sep)
            .filter(|&i| !lines[i].trim().is_empty())
            .collect(),
        None => Vec::new(),
    };
    let rewrite_single_title = !clean_base.is_empty() && name_line_indices.len() == 1;

    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for (idx, &l) in lines.iter().enumerate() {
        if Some(idx) == rarity_idx {
            out.push(format!("Rarity: {new_rarity}"));
        } else if rewrite_single_title && idx == name_line_indices[0] {
            out.push(clean_base.to_string());
        } else {
            out.push(l.to_string());
        }
    }
    out.join("\n")
}

/// Strip `Ctrl+Alt+C` inline roll ranges like `35(29-36)%` -> `35%` or `+81(70-85)` -> `+81`.
pub fn strip_inline_roll_ranges(line: &str) -> String {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'('
            && i > 0
            && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'%')
            && let Some(rel_end) = line[i + 1..].find(')')
        {
            let inner = &line[i + 1..i + 1 + rel_end];
            let is_range = inner.chars().any(|c| c.is_ascii_digit())
                && inner
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '–' | '—' | '+' | ' '));
            if is_range {
                i += rel_end + 2;
                continue;
            }
        }
        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Scale every numeric value in `line` by `mult` using PoE2's integer floor rule
/// (`floor(v * mult)`), stripping any trailing `(lo-hi)` roll range.
pub fn scale_mod_numbers_floor(line: &str, mult: f64) -> String {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n && (bytes[i].is_ascii_digit() || (!has_dot && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    has_dot = true;
                }
                i += 1;
            }
            let num_str = &line[start..i];
            if let Ok(v) = num_str.parse::<f64>() {
                if has_dot {
                    let sv = ((v * mult) * 10.0 + 1e-9).floor() * 0.1;
                    out.push_str(&format!("{sv:.1}"));
                } else {
                    // Use exact integer arithmetic for integer % quality scaling so IEEE-754
                    // `100.0 * 1.15 = 114.99999999999999` never loses 1 point!
                    let q_pct = ((mult - 1.0) * 100.0).round() as i64;
                    let sv = if let Ok(vi) = num_str.parse::<i64>()
                        && (mult - (1.0 + (q_pct as f64) * 0.01)).abs() < 1e-9
                    {
                        (vi * (100 + q_pct)) / 100
                    } else {
                        (v * mult + 1e-9).floor() as i64
                    };
                    out.push_str(&sv.to_string());
                }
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

struct SynthModEntry {
    side: String,
    lines: Vec<String>,
    clean_low: String,
    fractured: bool,
    desecrated: bool,
    crafted: bool,
}

fn format_mod_header(side: &str, fractured: bool, desecrated: bool, crafted: bool) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if fractured {
        parts.push("Fractured");
    }
    if desecrated {
        parts.push("Desecrated");
    }
    if crafted {
        parts.push("Crafted");
    }
    if side.eq_ignore_ascii_case("suffix") {
        parts.push("Suffix");
    } else {
        parts.push("Prefix");
    }
    parts.push("Modifier");
    format!("{{ {} }}", parts.join(" "))
}

fn build_synth_mod_entry(
    slot_key: &str,
    side_opt: Option<&str>,
    raw_text: &str,
    quality_pct: i32,
    crafted: bool,
    fractured: bool,
    desecrated: bool,
) -> Option<SynthModEntry> {
    let lines = format_mod_lines(raw_text, quality_pct, crafted, fractured, desecrated);
    if lines.is_empty() {
        return None;
    }
    let clean_low = strip_inline_roll_ranges(raw_text).trim().to_ascii_lowercase();
    let side = match side_opt {
        Some(s) if s.eq_ignore_ascii_case("prefix") => "prefix".to_string(),
        Some(s) if s.eq_ignore_ascii_case("suffix") => "suffix".to_string(),
        _ => infer_plain_mod_side(&clean_low, slot_key).to_string(),
    };
    Some(SynthModEntry {
        side,
        lines,
        clean_low,
        fractured,
        desecrated,
        crafted,
    })
}

/// Render synthesized explicit modifiers into either plain `Ctrl+C` lines (when every modifier's
/// side is unambiguously inferred and single-line) OR `{ [Fractured] [Desecrated] [Crafted]
/// Prefix|Suffix Modifier }` blocks whenever any modifier's true side disagrees with plain
/// `Ctrl+C` inference (e.g. Prefix Rarity on Amulets/Rings/Helmets, Bloodmark Suffixes, or
/// multi-line hybrids) so downstream continuation parsing (`parse_poe2_item`) never loses side
/// disambiguation while `normalize_ctrl_alt_c_for_poe2price` still strips headers cleanly.
fn render_explicit_entries(entries: &[SynthModEntry], slot_key: &str) -> Vec<String> {
    let needs_headers = entries.iter().any(|e| {
        e.lines.len() > 1
            || ((e.side == "prefix" || e.side == "suffix")
                && infer_plain_mod_side(&e.clean_low, slot_key) != e.side)
    });
    let mut out: Vec<String> = Vec::with_capacity(entries.len() * if needs_headers { 2 } else { 1 });
    for e in entries {
        if needs_headers {
            out.push(format_mod_header(&e.side, e.fractured, e.desecrated, e.crafted));
        }
        out.extend(e.lines.iter().cloned());
    }
    out
}

fn format_mod_lines(
    raw_text: &str,
    quality_pct: i32,
    crafted: bool,
    fractured: bool,
    desecrated: bool,
) -> Vec<String> {
    let base_clean = if quality_pct != 0 {
        poe2_craft_solver::scale_mod_text_by_quality_pct(raw_text, quality_pct)
    } else {
        strip_inline_roll_ranges(raw_text)
    };

    let mut suffix_tags = String::new();
    let low = base_clean.to_ascii_lowercase();
    let is_unrevealed_placeholder = low.trim().starts_with("desecrated ");
    if fractured && !low.contains("(fractured)") {
        suffix_tags.push_str(" (fractured)");
    }
    if desecrated && !is_unrevealed_placeholder && !low.contains("(desecrated)") {
        suffix_tags.push_str(" (desecrated)");
    }
    if crafted && !low.contains("(crafted)") {
        suffix_tags.push_str(" (crafted)");
    }

    base_clean
        .split(" + ")
        .flat_map(|part| part.lines())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}{suffix_tags}"))
        .collect()
}

fn is_rune_section(lines: &[&str]) -> bool {
    let mut saw_content = false;
    for l in lines {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        saw_content = true;
        let low = t.to_ascii_lowercase();
        if t.starts_with('{') && t.ends_with('}') {
            if !low.contains("rune") && !low.contains("augment") && !low.contains("soul core") {
                return false;
            }
            continue;
        }
        if !low.contains("(rune)") && !low.contains("bonded:") {
            return false;
        }
    }
    saw_content
}

fn is_implicit_or_enchant_section(lines: &[&str]) -> bool {
    let mut saw_content = false;
    for l in lines {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        saw_content = true;
        let low = t.to_ascii_lowercase();
        if t.starts_with('{') && t.ends_with('}') {
            if !low.contains("implicit") && !low.contains("enchant") {
                return false;
            }
            continue;
        }
        if !low.contains("(implicit)")
            && !low.contains("(enchant)")
            && !low.starts_with("grants skill: level ")
            && low != "grants skill: raise shield"
            && low != "grants skill: parry"
        {
            return false;
        }
    }
    saw_content
}

fn is_footer_section(lines: &[&str]) -> bool {
    let mut saw_content = false;
    for l in lines {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        saw_content = true;
        let low = t.to_ascii_lowercase();
        let ok = matches!(
            low.as_str(),
            "fractured item"
                | "corrupted"
                | "mirrored"
                | "sanctified"
                | "unidentified"
                | "desecrated"
        ) || low.starts_with("note:");
        if !ok {
            return false;
        }
    }
    saw_content
}

fn split_sections(text: &str) -> Vec<Vec<&str>> {
    let mut sections: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().starts_with("--------") {
            sections.push(cur);
            cur = Vec::new();
        } else {
            cur.push(trimmed);
        }
    }
    if !cur.is_empty() {
        sections.push(cur);
    }
    sections
}

fn rebuild_item_with_explicit_lines(
    base_text: &str,
    explicit_lines: &[String],
    ensure_fractured_footer: bool,
) -> String {
    let norm = normalize_ctrl_alt_c_for_poe2price(base_text);
    let sections = split_sections(&norm);

    let ilvl_sec_idx = sections.iter().position(|sec| {
        sec.iter()
            .any(|l| l.trim().starts_with("Item Level:"))
    });

    let mut out_sections: Vec<Vec<String>> = Vec::new();
    let mut footer_lines: Vec<String> = Vec::new();
    let mut has_fractured_footer = false;

    if let Some(ilvl_idx) = ilvl_sec_idx {
        for sec in &sections[..=ilvl_idx] {
            let kept: Vec<String> = sec
                .iter()
                .map(|l| l.trim_end().to_string())
                .filter(|l| !l.trim().is_empty())
                .collect();
            if !kept.is_empty() {
                out_sections.push(kept);
            }
        }
        for sec in &sections[(ilvl_idx + 1)..] {
            if sec.iter().all(|l| l.trim().is_empty()) {
                continue;
            }
            if is_rune_section(sec) || is_implicit_or_enchant_section(sec) {
                let kept: Vec<String> = sec
                    .iter()
                    .map(|l| l.trim_end().to_string())
                    .filter(|l| {
                        let t = l.trim();
                        !t.is_empty() && !(t.starts_with('{') && t.ends_with('}'))
                    })
                    .collect();
                if !kept.is_empty() {
                    out_sections.push(kept);
                }
            } else if is_footer_section(sec) {
                for l in sec {
                    let t = l.trim();
                    if t.is_empty() || t.to_ascii_lowercase().starts_with("note:") {
                        continue;
                    }
                    if t.eq_ignore_ascii_case("Fractured Item") {
                        has_fractured_footer = true;
                    }
                    footer_lines.push(t.to_string());
                }
            }
            // Any other post-ilvl section is the old explicit mod block -> replaced below.
        }
    } else {
        // Fallback for minimal synthetic text without `Item Level:`
        if let Some(first) = sections.first() {
            let kept: Vec<String> = first
                .iter()
                .map(|l| l.trim_end().to_string())
                .filter(|l| !l.trim().is_empty())
                .collect();
            if !kept.is_empty() {
                out_sections.push(kept);
            }
        }
    }

    if !explicit_lines.is_empty() {
        out_sections.push(explicit_lines.to_vec());
    }

    if ensure_fractured_footer && !has_fractured_footer {
        footer_lines.insert(0, "Fractured Item".to_string());
    }
    if !footer_lines.is_empty() {
        out_sections.push(footer_lines);
    }

    out_sections
        .into_iter()
        .map(|sec| sec.join("\n"))
        .collect::<Vec<_>>()
        .join("\n--------\n")
}

/// Remove any standalone `Desecrated` footer line once the item's last Desecrated modifier has been
/// removed (e.g. via `Omen of Light + Orb of Annulment`).
fn strip_desecrated_footer(text: &str) -> String {
    let sections = split_sections(text);
    let mut out_sections: Vec<Vec<String>> = Vec::with_capacity(sections.len());
    for sec in sections {
        let kept: Vec<String> = if is_footer_section(&sec) {
            sec.into_iter()
                .filter(|l| !l.trim().eq_ignore_ascii_case("desecrated"))
                .map(str::to_string)
                .collect()
        } else {
            sec.into_iter().map(str::to_string).collect()
        };
        if !kept.is_empty() {
            out_sections.push(kept);
        }
    }
    out_sections
        .into_iter()
        .map(|sec| sec.join("\n"))
        .collect::<Vec<_>>()
        .join("\n--------\n")
}

pub(crate) fn mod_touches_local_weapon(text: &str) -> bool {
    for raw_part in text.split(" + ").flat_map(str::lines) {
        let low = strip_inline_roll_ranges(raw_part).trim().to_ascii_lowercase();
        if low.is_empty()
            || low.contains("minion")
            || low.contains("allies")
            || low.contains("spell")
            || low.contains("leeches")
            || low.contains("gain ")
            || low.contains("to attacks")
            || low.contains("to spells")
        {
            continue;
        }
        if (low.contains("% increased physical damage")
            && !low.contains("bleed")
            && !low.contains("poison")
            && !low.contains("taken"))
            || (low.contains("adds ")
                && (low.contains(" physical damage")
                    || low.contains(" fire damage")
                    || low.contains(" cold damage")
                    || low.contains(" lightning damage")
                    || low.contains(" chaos damage")))
            || (low.contains("% increased attack speed")
                && !low.contains("recently")
                && !low.contains("while ")
                && !low.contains("if "))
            || (low.contains("% to critical hit chance") && low.contains('+'))
            || (low.contains("% increased critical hit chance")
                && !low.contains("recently")
                && !low.contains("while ")
                && !low.contains("if "))
        {
            return true;
        }
    }
    false
}

#[derive(Default, Clone, Copy)]
struct LocalWeaponMods {
    phys_pct: f64,
    flat_phys_min: f64,
    flat_phys_max: f64,
    fire_min: f64,
    fire_max: f64,
    cold_min: f64,
    cold_max: f64,
    light_min: f64,
    light_max: f64,
    chaos_min: f64,
    chaos_max: f64,
    as_pct: f64,
    flat_crit: f64,
    inc_crit: f64,
}

fn parse_first_f64_in_str(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !bytes[i].is_ascii_digit() {
        i += 1;
    }
    let start = i;
    let mut has_dot = false;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || (!has_dot && bytes[i] == b'.')) {
        if bytes[i] == b'.' {
            has_dot = true;
        }
        i += 1;
    }
    (i > start).then(|| s[start..i].parse::<f64>().ok()).flatten()
}

fn parse_adds_two_f64(s: &str) -> Option<(f64, f64)> {
    let low = s.to_ascii_lowercase();
    let after_adds = low.split_once("adds ")?.1;
    let (lhs, rhs) = after_adds.split_once(" to ")?;
    let a = parse_first_f64_in_str(lhs)?;
    let b = parse_first_f64_in_str(rhs)?;
    Some((a.min(b), a.max(b)))
}

fn parse_header_dash_pairs(line: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let after_colon = line.split_once(':').map_or(line, |(_, r)| r);
    for tok in after_colon.split(|c: char| c.is_whitespace() || c == ',') {
        let t = tok.trim();
        if let Some((a_s, b_s)) = t.split_once('-')
            && let (Ok(a), Ok(b)) = (a_s.parse::<f64>(), b_s.parse::<f64>())
            && a.is_finite()
            && b.is_finite()
        {
            out.push((a.min(b), a.max(b)));
        }
    }
    out
}

fn sum_local_weapon_mods(mods: &[ParsedMod]) -> LocalWeaponMods {
    let mut acc = LocalWeaponMods::default();
    for m in mods {
        for raw_part in m.text.split(" + ").flat_map(str::lines) {
            let clean = strip_inline_roll_ranges(raw_part);
            let low = clean.trim().to_ascii_lowercase();
            if low.is_empty()
                || low.contains("minion")
                || low.contains("allies")
                || low.contains("spell")
                || low.contains("leeches")
                || low.contains("gain ")
                || low.contains("to attacks")
                || low.contains("to spells")
            {
                continue;
            }
            if low.contains("% increased physical damage")
                && !low.contains("bleed")
                && !low.contains("poison")
                && !low.contains("taken")
            {
                if let Some(v) = parse_first_f64_in_str(&clean) {
                    acc.phys_pct += v;
                }
            } else if low.contains("adds ") {
                if let Some((lo, hi)) = parse_adds_two_f64(&clean) {
                    if low.contains(" physical damage") {
                        acc.flat_phys_min += lo;
                        acc.flat_phys_max += hi;
                    } else if low.contains(" fire damage") {
                        acc.fire_min += lo;
                        acc.fire_max += hi;
                    } else if low.contains(" cold damage") {
                        acc.cold_min += lo;
                        acc.cold_max += hi;
                    } else if low.contains(" lightning damage") {
                        acc.light_min += lo;
                        acc.light_max += hi;
                    } else if low.contains(" chaos damage") {
                        acc.chaos_min += lo;
                        acc.chaos_max += hi;
                    }
                }
            } else if low.contains("% increased attack speed")
                && !low.contains("recently")
                && !low.contains("while ")
                && !low.contains("if ")
            {
                if let Some(v) = parse_first_f64_in_str(&clean) {
                    acc.as_pct += v;
                }
            } else if low.contains("% to critical hit chance") && low.contains('+') {
                if let Some(v) = parse_first_f64_in_str(&clean) {
                    acc.flat_crit += v;
                }
            } else if low.contains("% increased critical hit chance")
                && !low.contains("recently")
                && !low.contains("while ")
                && !low.contains("if ")
                && let Some(v) = parse_first_f64_in_str(&clean)
            {
                acc.inc_crit += v;
            }
        }
    }
    acc
}

/// Update attack-weapon header lines (`Physical Damage:`, `Elemental Damage:`, `Chaos Damage:`,
/// `Critical Hit Chance:`, `Attacks per Second:`) after an explicit local weapon mod change using
/// exact PoE2 combat formulas + `base_items_1_0.json` so `Weapon DPS: #` stays 100% accurate.
fn refresh_weapon_combat_headers(text: &str, orig_parsed: &ParsedItem) -> String {
    let (_, orig_meta) = state_from_parsed(orig_parsed);
    let is_weapon =
        poe2_craft_solver::is_attack_weapon_slot(orig_meta.slot_id) || orig_parsed.total_dps > 0.0;
    if !is_weapon {
        return text.to_string();
    }
    let pdb = Poe2Db::empty();
    let Ok(new_parsed) = parse_poe2_item(text, &pdb) else {
        return text.to_string();
    };
    let (_, new_meta) = state_from_parsed(&new_parsed);

    let orig_m = sum_local_weapon_mods(&orig_parsed.mods);
    let new_m = sum_local_weapon_mods(&new_parsed.mods);

    let mut orig_phys_hdr: Option<(f64, f64)> = None;
    let mut orig_ele_sum: (f64, f64) = (0.0, 0.0);
    let mut orig_chaos_hdr: Option<(f64, f64)> = None;
    let mut orig_aps_hdr: Option<f64> = None;
    let mut orig_crit_hdr: Option<f64> = None;

    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Physical Damage:") {
            orig_phys_hdr = parse_header_dash_pairs(t).into_iter().next();
        } else if t.starts_with("Elemental Damage:")
            || t.starts_with("Fire Damage:")
            || t.starts_with("Cold Damage:")
            || t.starts_with("Lightning Damage:")
        {
            for (a, b) in parse_header_dash_pairs(t) {
                orig_ele_sum.0 += a;
                orig_ele_sum.1 += b;
            }
        } else if t.starts_with("Chaos Damage:") {
            orig_chaos_hdr = parse_header_dash_pairs(t).into_iter().next();
        } else if t.starts_with("Attacks per Second:") {
            orig_aps_hdr = parse_first_f64_in_str(t);
        } else if t.starts_with("Critical Hit Chance:") {
            orig_crit_hdr = parse_first_f64_in_str(t);
        }
    }

    let spec_opt = poe2_craft_solver::base_items_db().lookup(&orig_parsed.base_type);

    let orig_q_mult = 1.0 + f64::from(orig_parsed.quality) * 0.01;
    let orig_phys_mult =
        (1.0 + (orig_m.phys_pct + f64::from(orig_meta.weapon_rune_phys_inc)) * 0.01) * orig_q_mult;
    let (base_pmin, base_pmax) = match spec_opt {
        Some(s) if s.phys_max > 0.0 => (s.phys_min, s.phys_max),
        _ => match orig_phys_hdr {
            Some((lo, hi)) if orig_phys_mult > 1e-6 => {
                let bp_lo = (lo / orig_phys_mult - orig_m.flat_phys_min).max(0.0);
                let bp_hi = (hi / orig_phys_mult - orig_m.flat_phys_max).max(bp_lo);
                (bp_lo, bp_hi)
            }
            _ => (0.0, 0.0),
        },
    };
    let base_aps = match spec_opt {
        Some(s) if s.aps > 0.0 => s.aps,
        _ => orig_aps_hdr
            .map(|a| a / (1.0 + orig_m.as_pct * 0.01).max(1e-6))
            .unwrap_or(0.0),
    };
    let base_crit = match spec_opt {
        Some(s) if s.crit > 0.0 => s.crit,
        _ => orig_crit_hdr
            .map(|c| (c / (1.0 + orig_m.inc_crit * 0.01).max(1e-6) - orig_m.flat_crit).max(0.0))
            .unwrap_or(0.0),
    };

    // Preserve any non-explicit elemental/chaos damage (e.g. socketed elemental runes or innate base ele).
    let orig_exp_ele_min = orig_m.fire_min + orig_m.cold_min + orig_m.light_min;
    let orig_exp_ele_max = orig_m.fire_max + orig_m.cold_max + orig_m.light_max;
    let extra_ele_min = (orig_ele_sum.0 - orig_exp_ele_min).max(0.0);
    let extra_ele_max = (orig_ele_sum.1 - orig_exp_ele_max).max(0.0);
    let (extra_chaos_min, extra_chaos_max) = match orig_chaos_hdr {
        Some((lo, hi)) => (
            (lo - orig_m.chaos_min).max(0.0),
            (hi - orig_m.chaos_max).max(0.0),
        ),
        None => (0.0, 0.0),
    };

    let new_q_mult = 1.0 + f64::from(new_parsed.quality) * 0.01;
    let new_phys_mult =
        (1.0 + (new_m.phys_pct + f64::from(new_meta.weapon_rune_phys_inc)) * 0.01) * new_q_mult;
    let new_phys = (base_pmax + new_m.flat_phys_max > 0.0).then(|| {
        let lo = ((base_pmin + new_m.flat_phys_min) * new_phys_mult)
            .round()
            .max(1.0) as i32;
        let hi = ((base_pmax + new_m.flat_phys_max) * new_phys_mult)
            .round()
            .max(f64::from(lo)) as i32;
        let aug = new_parsed.quality > 0
            || new_m.phys_pct > 0.0
            || new_meta.weapon_rune_phys_inc > 0
            || new_m.flat_phys_max > 0.0;
        if aug {
            format!("Physical Damage: {lo}-{hi} (augmented)")
        } else {
            format!("Physical Damage: {lo}-{hi}")
        }
    });

    let mut ele_pairs: Vec<String> = Vec::new();
    for (lo, hi) in [
        (new_m.fire_min, new_m.fire_max),
        (new_m.cold_min, new_m.cold_max),
        (new_m.light_min, new_m.light_max),
        (extra_ele_min, extra_ele_max),
    ] {
        if hi >= 1.0 {
            let l = lo.round().max(1.0) as i32;
            let h = hi.round().max(f64::from(l)) as i32;
            ele_pairs.push(format!("{l}-{h}"));
        }
    }
    let new_ele = (!ele_pairs.is_empty())
        .then(|| format!("Elemental Damage: {} (augmented)", ele_pairs.join(", ")));

    let c_min = new_m.chaos_min + extra_chaos_min;
    let c_max = new_m.chaos_max + extra_chaos_max;
    let new_chaos = (c_max >= 1.0).then(|| {
        let l = c_min.round().max(1.0) as i32;
        let h = c_max.round().max(f64::from(l)) as i32;
        format!("Chaos Damage: {l}-{h} (augmented)")
    });

    let new_aps = (base_aps > 0.0).then(|| {
        let aps = base_aps * (1.0 + new_m.as_pct * 0.01);
        if new_m.as_pct > 0.0 {
            format!("Attacks per Second: {aps:.2} (augmented)")
        } else {
            format!("Attacks per Second: {aps:.2}")
        }
    });

    let new_crit = (base_crit > 0.0).then(|| {
        let crit = (base_crit + new_m.flat_crit) * (1.0 + new_m.inc_crit * 0.01);
        if new_m.flat_crit > 0.0 || new_m.inc_crit > 0.0 {
            format!("Critical Hit Chance: {crit:.2}% (augmented)")
        } else {
            format!("Critical Hit Chance: {crit:.2}%")
        }
    });

    let mut out_lines: Vec<String> = Vec::new();
    let mut emitted_ele = false;
    let mut emitted_chaos = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Physical Damage:") {
            if let Some(ref p_line) = new_phys {
                out_lines.push(p_line.clone());
            } else {
                out_lines.push(line.to_string());
            }
            if !emitted_ele
                && let Some(ref e_line) = new_ele
            {
                out_lines.push(e_line.clone());
                emitted_ele = true;
            }
            if !emitted_chaos
                && let Some(ref c_line) = new_chaos
            {
                out_lines.push(c_line.clone());
                emitted_chaos = true;
            }
        } else if trimmed.starts_with("Elemental Damage:")
            || trimmed.starts_with("Fire Damage:")
            || trimmed.starts_with("Cold Damage:")
            || trimmed.starts_with("Lightning Damage:")
        {
            if !emitted_ele
                && let Some(ref e_line) = new_ele
            {
                out_lines.push(e_line.clone());
                emitted_ele = true;
            }
        } else if trimmed.starts_with("Chaos Damage:") {
            if !emitted_chaos
                && let Some(ref c_line) = new_chaos
            {
                out_lines.push(c_line.clone());
                emitted_chaos = true;
            }
        } else if trimmed.starts_with("Attacks per Second:") {
            if let Some(ref a_line) = new_aps {
                out_lines.push(a_line.clone());
            } else {
                out_lines.push(line.to_string());
            }
        } else if trimmed.starts_with("Critical Hit Chance:") {
            if let Some(ref cr_line) = new_crit {
                out_lines.push(cr_line.clone());
            } else {
                out_lines.push(line.to_string());
            }
        } else {
            out_lines.push(line.to_string());
        }
    }
    out_lines.join("\n")
}

pub(crate) fn mod_touches_local_defence(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    (low.contains("energy shield")
        || low.contains("evasion rating")
        || low.contains("armour"))
        && (low.contains("to maximum")
            || low.contains("to evasion")
            || low.contains("to armour")
            || low.contains("increased"))
        && !low.contains("minions")
}

/// Update header `Energy Shield:` / `Evasion Rating:` / `Armour:` lines after an explicit local
/// defence mod change so `poe2price -m` sees the exact resulting defence values.
fn refresh_armour_defence_headers(
    text: &str,
    orig_parsed: &ParsedItem,
    force_quality: Option<u8>,
    force_rune_pct: Option<i32>,
) -> String {
    let is_armour = orig_parsed.energy_shield > 0
        || orig_parsed.evasion > 0
        || orig_parsed.armour > 0;
    if !is_armour {
        return text.to_string();
    }

    let pdb = Poe2Db::empty();
    let Ok(new_parsed) = parse_poe2_item(text, &pdb) else {
        return text.to_string();
    };
    let (orig_st, orig_meta) = state_from_parsed(orig_parsed);
    let (new_st, mut new_meta) = state_from_parsed(&new_parsed);

    // Preserve inferred base defences from original item if `base_items` DB wasn't initialized
    if new_meta.base_es == 0 && orig_meta.base_es > 0 {
        new_meta.base_es = orig_meta.base_es;
    }
    if new_meta.base_ev == 0 && orig_meta.base_ev > 0 {
        new_meta.base_ev = orig_meta.base_ev;
    }
    if new_meta.base_ar == 0 && orig_meta.base_ar > 0 {
        new_meta.base_ar = orig_meta.base_ar;
    }

    let tgt_q = force_quality.unwrap_or(new_parsed.quality);
    let tgt_rune = force_rune_pct
        .unwrap_or(new_parsed.rune_es_inc.max(new_parsed.rune_ev_inc).max(new_parsed.rune_ar_inc));
    let (new_es, new_ev, new_ar) = compute_exact_defences(
        &new_st,
        &new_meta,
        &orig_st,
        &orig_meta,
        orig_parsed,
        tgt_q,
        tgt_rune,
    );
    let (n_fes, n_ies, n_fev, n_iev, n_far, n_iar) = sum_local_es_ev_ar(&new_st, &new_meta);
    let es_aug = tgt_q > 0 || tgt_rune > 0 || n_fes > 0 || n_ies > 0;
    let ev_aug = tgt_q > 0 || tgt_rune > 0 || n_fev > 0 || n_iev > 0;
    let ar_aug = tgt_q > 0 || tgt_rune > 0 || n_far > 0 || n_iar > 0;

    let mut out_lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Energy Shield:") && new_es > 0 {
            if es_aug {
                out_lines.push(format!("Energy Shield: {new_es} (augmented)"));
            } else {
                out_lines.push(format!("Energy Shield: {new_es}"));
            }
        } else if trimmed.starts_with("Evasion Rating:") && new_ev > 0 {
            if ev_aug {
                out_lines.push(format!("Evasion Rating: {new_ev} (augmented)"));
            } else {
                out_lines.push(format!("Evasion Rating: {new_ev}"));
            }
        } else if trimmed.starts_with("Armour:") && new_ar > 0 {
            if ar_aug {
                out_lines.push(format!("Armour: {new_ar} (augmented)"));
            } else {
                out_lines.push(format!("Armour: {new_ar}"));
            }
        } else {
            out_lines.push(line.to_string());
        }
    }
    out_lines.join("\n")
}

/// Recompute local armour defence (`Energy Shield:` / `Evasion Rating:` / `Armour:`) and
/// attack-weapon combat (`Physical Damage:` / `Elemental Damage:` / `Chaos Damage:` /
/// `Attacks per Second:` / `Critical Hit Chance:`) header lines after promoting an item's
/// `Rarity:` (e.g. `Normal` -> `Magic` in `transmute_one`, where `add_mods_with_sides` ran while
/// the header still said `Rarity: Normal` and `parse_poe2_item` skipped plain explicit mods).
pub(crate) fn refresh_local_item_headers(text: &str, orig_parsed: &ParsedItem) -> String {
    let pdb = Poe2Db::empty();
    let Ok(new_parsed) = parse_poe2_item(text, &pdb) else {
        return text.to_string();
    };
    let mut out = text.to_string();
    if new_parsed
        .mods
        .iter()
        .any(|m| mod_touches_local_defence(&m.text))
    {
        out = refresh_armour_defence_headers(&out, orig_parsed, None, None);
    }
    if new_parsed
        .mods
        .iter()
        .any(|m| mod_touches_local_weapon(&m.text))
    {
        out = refresh_weapon_combat_headers(&out, orig_parsed);
    }
    out
}

fn sum_local_es_ev_ar(
    st: &poe2_craft_solver::CraftState,
    meta: &poe2_craft_solver::ItemMeta,
) -> (i32, i32, i32, i32, i32, i32) {
    use poe2_craft_solver::state::*;
    let mut flat_es = meta.extra_flat_es;
    let mut inc_es = meta.extra_inc_es;
    let mut flat_ev = meta.extra_flat_ev;
    let mut inc_ev = meta.extra_inc_ev;
    let mut flat_ar = meta.extra_flat_ar;
    let mut inc_ar = meta.extra_inc_ar;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if mod_side(m) != 0 {
            continue;
        }
        let f = mod_fam(m);
        let v = mod_val(m) as i32;
        match f {
            FAM_FLAT_ES => flat_es += v,
            FAM_PCT_ES => inc_es += v,
            FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA => {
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
            FAM_HYB_ES_FLAT => {
                if meta.base_es > 0 || (meta.base_ev == 0 && meta.base_ar == 0) {
                    inc_es += v;
                    flat_es += hybrid_es_flat_from_pct(v as u16);
                }
                if meta.base_ev > 0 {
                    inc_ev += v;
                }
                if meta.base_ar > 0 {
                    inc_ar += v;
                }
            }
            FAM_FLAT_EV => flat_ev += v,
            FAM_PCT_EV => inc_ev += v,
            FAM_FLAT_AR => flat_ar += v,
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
    (flat_es, inc_es, flat_ev, inc_ev, flat_ar, inc_ar)
}

fn compute_exact_defences(
    new_st: &poe2_craft_solver::CraftState,
    new_meta: &poe2_craft_solver::ItemMeta,
    orig_st: &poe2_craft_solver::CraftState,
    orig_meta: &poe2_craft_solver::ItemMeta,
    orig_parsed: &ParsedItem,
    target_q: u8,
    target_rune_pct: i32,
) -> (i32, i32, i32) {
    let (o_fes, o_ies, o_fev, o_iev, o_far, o_iar) = sum_local_es_ev_ar(orig_st, orig_meta);
    let (n_fes, n_ies, n_fev, n_iev, n_far, n_iar) = sum_local_es_ev_ar(new_st, new_meta);

    let obs_q_mult = 1.0 + (orig_parsed.quality as f64) * 0.01;
    let tgt_q_mult = 1.0 + (target_q as f64) * 0.01;

    let calc_one = |base_known: i32,
                    obs_total: i32,
                    o_flat: i32,
                    o_inc: i32,
                    o_rune: i32,
                    n_flat: i32,
                    n_inc: i32|
     -> i32 {
        if obs_total <= 0 && base_known <= 0 {
            return 0;
        }
        let base_val = if base_known > 0 {
            base_known as f64
        } else {
            let denom = (1.0 + ((o_inc + o_rune) as f64) * 0.01) * obs_q_mult;
            ((obs_total as f64) / denom.max(1e-6) - (o_flat as f64)).max(0.0)
        };
        let total = (base_val + n_flat as f64)
            * (1.0 + ((n_inc + target_rune_pct) as f64) * 0.01)
            * tgt_q_mult;
        total.round().max(0.0) as i32
    };

    let es = calc_one(
        new_meta.base_es,
        orig_parsed.energy_shield,
        o_fes,
        o_ies,
        orig_parsed.rune_es_inc,
        n_fes,
        n_ies,
    );
    let ev = calc_one(
        new_meta.base_ev,
        orig_parsed.evasion,
        o_fev,
        o_iev,
        orig_parsed.rune_ev_inc,
        n_fev,
        n_iev,
    );
    let ar = calc_one(
        new_meta.base_ar,
        orig_parsed.armour,
        o_far,
        o_iar,
        orig_parsed.rune_ar_inc,
        n_far,
        n_iar,
    );
    (es, ev, ar)
}

fn is_horror_augment_mod(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    low.contains("effect of socketed augment") || low.contains("effect of socketed items")
}

fn is_defence_rune_line(line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    low.contains("(rune)")
        && low.contains("increased")
        && (low.contains("energy shield") || low.contains("evasion") || low.contains("armour"))
        && !low.contains("recharge")
        && !low.contains("armour break")
        && !low.contains("from equipped")
        && !low.contains("applies to")
}

fn is_weapon_phys_rune_line(line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    low.contains("(rune)")
        && low.contains("% increased physical damage")
        && !low.contains("minions")
        && !low.contains("attacks")
        && !low.contains("spells")
}

fn replace_first_int_in_line(line: &str, new_val: i32) -> String {
    let bytes = line.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() && !bytes[start].is_ascii_digit() {
        start += 1;
    }
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    let mut replaced = String::with_capacity(line.len());
    replaced.push_str(&line[..start]);
    replaced.push_str(&new_val.to_string());
    replaced.push_str(&line[end..]);
    replaced
}

/// Scale down any Horror-boosted armour defence `(rune)` line by `/ 1.60` (`round(pct / 1.60)`)
/// when `Essence of Horror` is removed from an item, returning `(updated_text, Some(total_pct))`.
fn unboost_horror_defence_runes(text: &str) -> (String, Option<i32>) {
    let mut total_unboosted: i32 = 0;
    let mut changed = false;
    let mut out_lines: Vec<String> = Vec::new();
    for line in text.lines() {
        if is_defence_rune_line(line)
            && let Some(pct) = first_int_in_mod(line)
            && pct > 0
        {
            let unboosted = (f64::from(pct) / 1.60).round().max(1.0) as i32;
            total_unboosted += unboosted;
            changed = true;
            out_lines.push(replace_first_int_in_line(line, unboosted));
        } else {
            out_lines.push(line.to_string());
        }
    }
    if changed {
        (out_lines.join("\n"), Some(total_unboosted))
    } else {
        (text.to_string(), None)
    }
}

/// Deterministically remove an explicit modifier (`remove_idx`) and/or append a new modifier
/// (`add_mod_line`) with optional `(crafted)` / `(fractured)` / `(desecrated)` tags.
///
/// Rebuilds the explicit modifier block cleanly from `parsed.mods` (preserving header, sockets,
/// item level, runes, implicits, and footers) and refreshes local armour defence headers whenever
/// a local ES/EV/AR modifier or `Essence of Horror` augment-effect modifier was added or removed.
pub fn remove_mod_and_add(
    base_text: &str,
    parsed: &ParsedItem,
    remove_idx: Option<usize>,
    add_mod_line: Option<&str>,
    mark_crafted: bool,
    mark_fractured: bool,
    mark_desecrated: bool,
) -> String {
    remove_mod_and_add_with_side(
        base_text,
        parsed,
        remove_idx,
        add_mod_line,
        None,
        mark_crafted,
        mark_fractured,
        mark_desecrated,
    )
}

/// Same as [`remove_mod_and_add`], carrying an explicit `add_side` (`Some("prefix")` /
/// `Some("suffix")`) for the added modifier so dual-side modifiers (e.g. Prefix Rarity or
/// Bloodmark Suffixes) never lose side disambiguation on continuation re-parse.
#[allow(clippy::too_many_arguments)]
pub fn remove_mod_and_add_with_side(
    base_text: &str,
    parsed: &ParsedItem,
    remove_idx: Option<usize>,
    add_mod_line: Option<&str>,
    add_side: Option<&str>,
    mark_crafted: bool,
    mark_fractured: bool,
    mark_desecrated: bool,
) -> String {
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len() + 1);
    let mut any_fractured = mark_fractured || parsed.fractured_item;
    let mut any_desecrated = mark_desecrated;
    let mut removed_desecrated = false;
    let mut defence_changed = false;
    let mut weapon_changed = false;
    let mut removed_horror = false;

    for (idx, m) in parsed.mods.iter().enumerate() {
        if remove_idx == Some(idx) {
            if m.desecrated {
                removed_desecrated = true;
            }
            if mod_touches_local_defence(&m.text) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(&m.text) {
                weapon_changed = true;
            }
            if is_horror_augment_mod(&m.text) {
                removed_horror = true;
            }
            continue;
        }
        if m.fractured {
            any_fractured = true;
        }
        if m.desecrated {
            any_desecrated = true;
        }
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &m.text,
            m.effective_quality_pct(),
            m.crafted,
            m.fractured,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }

    let added_horror = add_mod_line.is_some_and(is_horror_augment_mod);
    if let Some(added) = add_mod_line
        && !added.trim().is_empty()
    {
        if mod_touches_local_defence(added) {
            defence_changed = true;
        }
        if mod_touches_local_weapon(added) {
            weapon_changed = true;
        }
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            add_side,
            added,
            0,
            mark_crafted,
            mark_fractured,
            mark_desecrated,
        ) {
            entries.push(entry);
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let mut rebuilt = rebuild_item_with_explicit_lines(base_text, &explicit_lines, any_fractured);
    if removed_desecrated && !any_desecrated {
        rebuilt = strip_desecrated_footer(&rebuilt);
    }
    // When modifying a Magic item (Augment / Annul+Augment), normalize the stale affixed Magic
    // title (e.g. `Unassailable Vaal Gloves`) to canonical `base_type` (`Vaal Gloves`) so
    // `parse_poe2_item::merge_plain_hybrid_mods` never mistakes a 2-mod Magic item for a 1-mod
    // prefix-only item and force-merges its two unrelated mods into a single line!
    if parsed.rarity.eq_ignore_ascii_case("Magic") && !parsed.base_type.trim().is_empty() {
        rebuilt = set_item_rarity_and_base(&rebuilt, "Magic", &parsed.base_type);
    }
    if removed_horror && !added_horror {
        let is_armour = parsed.energy_shield > 0 || parsed.evasion > 0 || parsed.armour > 0;
        if is_armour {
            let (unboosted_text, unboosted_rune_pct) = unboost_horror_defence_runes(&rebuilt);
            if let Some(rune_pct) = unboosted_rune_pct {
                return refresh_armour_defence_headers(
                    &unboosted_text,
                    parsed,
                    None,
                    Some(rune_pct),
                );
            }
        }
    }
    if defence_changed {
        rebuilt = refresh_armour_defence_headers(&rebuilt, parsed, None, None);
    }
    if weapon_changed {
        rebuilt = refresh_weapon_combat_headers(&rebuilt, parsed);
    }
    rebuilt
}

/// Atomically append `1..=4` (or any slice of) new explicit modifiers to an item in ONE pass,
/// preserving all existing modifiers, tags, headers, and footers, and refreshing local armour
/// defences if any added modifier touches ES/EV/AR.
pub fn add_mods(base_text: &str, parsed: &ParsedItem, added: &[&str]) -> String {
    let with_sides: Vec<(&str, Option<&str>)> = added.iter().map(|&line| (line, None)).collect();
    add_mods_with_sides(base_text, parsed, &with_sides)
}

/// Same as [`add_mods`], carrying optional explicit `"prefix"`/`"suffix"` sides for each added mod.
pub fn add_mods_with_sides(
    base_text: &str,
    parsed: &ParsedItem,
    added: &[(&str, Option<&str>)],
) -> String {
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len() + added.len());
    let mut any_fractured = parsed.fractured_item;
    let mut defence_changed = false;
    let mut weapon_changed = false;

    for m in &parsed.mods {
        if m.fractured {
            any_fractured = true;
        }
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &m.text,
            m.effective_quality_pct(),
            m.crafted,
            m.fractured,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }

    for &(line, side_opt) in added {
        if !line.trim().is_empty() {
            if mod_touches_local_defence(line) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(line) {
                weapon_changed = true;
            }
            if let Some(entry) =
                build_synth_mod_entry(&parsed.slot_key, side_opt, line, 0, false, false, false)
            {
                entries.push(entry);
            }
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let mut rebuilt = rebuild_item_with_explicit_lines(base_text, &explicit_lines, any_fractured);
    // When modifying a Magic item (Augment / Annul+Augment), normalize the stale affixed Magic
    // title (e.g. `Unassailable Vaal Gloves`) to canonical `base_type` (`Vaal Gloves`) so
    // `parse_poe2_item::merge_plain_hybrid_mods` never mistakes a 2-mod Magic item for a 1-mod
    // prefix-only item and force-merges its two unrelated mods into a single line!
    if parsed.rarity.eq_ignore_ascii_case("Magic") && !parsed.base_type.trim().is_empty() {
        rebuilt = set_item_rarity_and_base(&rebuilt, "Magic", &parsed.base_type);
    }
    if defence_changed {
        rebuilt = refresh_armour_defence_headers(&rebuilt, parsed, None, None);
    }
    if weapon_changed {
        rebuilt = refresh_weapon_combat_headers(&rebuilt, parsed);
    }
    rebuilt
}

/// Atomically append TWO new explicit modifiers (`add_mod_a`, `add_mod_b`) to an item in ONE pass
/// (e.g. `Omen of Greater Exaltation + Exalted Orb`), preserving all existing modifiers, tags,
/// headers, and footers, and refreshing local armour defences if either mod touches ES/EV/AR.
pub fn add_two_mods(
    base_text: &str,
    parsed: &ParsedItem,
    add_mod_a: &str,
    add_mod_b: &str,
) -> String {
    add_mods(base_text, parsed, &[add_mod_a, add_mod_b])
}

/// Same as [`add_two_mods`], carrying optional explicit sides for each added modifier.
pub fn add_two_mods_with_sides(
    base_text: &str,
    parsed: &ParsedItem,
    add_mod_a: &str,
    side_a: Option<&str>,
    add_mod_b: &str,
    side_b: Option<&str>,
) -> String {
    add_mods_with_sides(base_text, parsed, &[(add_mod_a, side_a), (add_mod_b, side_b)])
}

/// Strip all unfractured explicit modifiers from `parsed` (preserving any Fractured modifiers),
/// append `added`, set rarity to `new_rarity` (e.g. Patch 0.5/1.0 `Orb of Alchemy` on Normal or
/// Magic items), and refresh local armour defence headers when local defences changed.
pub fn strip_unfractured_mods_and_add(
    base_text: &str,
    parsed: &ParsedItem,
    added: &[&str],
    new_rarity: &str,
) -> String {
    let with_sides: Vec<(&str, Option<&str>)> = added.iter().map(|&line| (line, None)).collect();
    strip_unfractured_mods_and_add_with_sides(base_text, parsed, &with_sides, new_rarity)
}

/// Same as [`strip_unfractured_mods_and_add`], carrying explicit sides for added modifiers.
pub fn strip_unfractured_mods_and_add_with_sides(
    base_text: &str,
    parsed: &ParsedItem,
    added: &[(&str, Option<&str>)],
    new_rarity: &str,
) -> String {
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len() + added.len());
    let mut any_fractured = parsed.fractured_item;
    let mut defence_changed = false;
    let mut weapon_changed = false;
    let mut removed_horror = false;

    for m in &parsed.mods {
        if m.fractured {
            any_fractured = true;
            if let Some(entry) = build_synth_mod_entry(
                &parsed.slot_key,
                Some(&m.side),
                &m.text,
                m.effective_quality_pct(),
                m.crafted,
                m.fractured,
                m.desecrated,
            ) {
                entries.push(entry);
            }
        } else {
            if mod_touches_local_defence(&m.text) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(&m.text) {
                weapon_changed = true;
            }
            if is_horror_augment_mod(&m.text) {
                removed_horror = true;
            }
        }
    }

    let added_horror = added.iter().any(|&(l, _)| is_horror_augment_mod(l));
    for &(line, side_opt) in added {
        if !line.trim().is_empty() {
            if mod_touches_local_defence(line) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(line) {
                weapon_changed = true;
            }
            if let Some(entry) =
                build_synth_mod_entry(&parsed.slot_key, side_opt, line, 0, false, false, false)
            {
                entries.push(entry);
            }
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let mut rebuilt = set_item_rarity_and_base(
        &rebuild_item_with_explicit_lines(base_text, &explicit_lines, any_fractured),
        new_rarity,
        &parsed.base_type,
    );
    if removed_horror && !added_horror {
        let is_armour = parsed.energy_shield > 0 || parsed.evasion > 0 || parsed.armour > 0;
        if is_armour {
            let (unboosted_text, unboosted_rune_pct) = unboost_horror_defence_runes(&rebuilt);
            if let Some(rune_pct) = unboosted_rune_pct {
                return refresh_armour_defence_headers(
                    &unboosted_text,
                    parsed,
                    None,
                    Some(rune_pct),
                );
            }
        }
    }
    if defence_changed {
        rebuilt = refresh_armour_defence_headers(&rebuilt, parsed, None, None);
    }
    if weapon_changed {
        rebuilt = refresh_weapon_combat_headers(&rebuilt, parsed);
    }
    rebuilt
}

/// Apply `Fracturing Orb` to existing explicit modifier `mod_idx`: preserves exact modifier order,
/// `quality_inc_pct`, `crafted`, and `desecrated` flags, flips `fractured = true` ONLY on
/// `idx == mod_idx`, and ensures the `Fractured Item` footer is present.
pub fn fracture_existing_mod(base_text: &str, parsed: &ParsedItem, mod_idx: usize) -> String {
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len());
    for (idx, m) in parsed.mods.iter().enumerate() {
        let is_frac = m.fractured || idx == mod_idx;
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &m.text,
            m.effective_quality_pct(),
            m.crafted,
            is_frac,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }
    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    rebuild_item_with_explicit_lines(base_text, &explicit_lines, true)
}

/// Apply "Hide Fracture Tech" (2x unrevealed Forgemarks on `remove_idx_a` + `remove_idx_b`,
/// followed by `Fracturing Orb` hitting non-veiled `frac_idx`, followed by clicking Reveal):
/// atomically fractures `frac_idx` in place AND replaces `remove_idx_a` / `remove_idx_b` with
/// fractured revealed modifiers `add_mod_a` / `add_mod_b` (yielding a 3-Fractured item with
/// `Fractured Item` footer and refreshed local armour defence headers when needed).
#[allow(clippy::too_many_arguments)]
pub fn fracture_mod_and_reveal_two_forgemarks(
    base_text: &str,
    parsed: &ParsedItem,
    frac_idx: usize,
    remove_idx_a: usize,
    add_mod_a: Option<&str>,
    remove_idx_b: usize,
    add_mod_b: Option<&str>,
) -> String {
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len());
    let mut defence_changed = false;
    let mut weapon_changed = false;

    for (idx, m) in parsed.mods.iter().enumerate() {
        if idx == remove_idx_a || idx == remove_idx_b {
            if mod_touches_local_defence(&m.text) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(&m.text) {
                weapon_changed = true;
            }
            continue;
        }
        let is_frac = m.fractured || idx == frac_idx;
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &m.text,
            m.effective_quality_pct(),
            m.crafted,
            is_frac,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }

    for (removed_idx, added_opt) in [(remove_idx_a, add_mod_a), (remove_idx_b, add_mod_b)] {
        if let Some(added) = added_opt
            && !added.trim().is_empty()
        {
            if mod_touches_local_defence(added) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(added) {
                weapon_changed = true;
            }
            let side_opt = parsed.mods.get(removed_idx).map(|m| m.side.as_str());
            if let Some(entry) = build_synth_mod_entry(
                &parsed.slot_key,
                side_opt,
                added,
                0,
                false,
                true,
                false,
            ) {
                entries.push(entry);
            }
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let mut rebuilt = rebuild_item_with_explicit_lines(base_text, &explicit_lines, true);
    if defence_changed {
        rebuilt = refresh_armour_defence_headers(&rebuilt, parsed, None, None);
    }
    if weapon_changed {
        rebuilt = refresh_weapon_combat_headers(&rebuilt, parsed);
    }
    rebuilt
}

/// Socket `Astrid's Creativity` permanently into 1 rune socket: inserts
/// `"Can have 1 additional Crafted Modifier (rune)"` into the rune section, deducts 1 Iron Rune
/// (`18%` Greater / `20%` Perfect, scaled `x1.60` when `Essence of Horror` is present) from any
/// existing armour defence or weapon physical `(rune)` line, and refreshes local headers so Stage C
/// prices the `(sockets - 1)` Iron Rune ceiling accurately.
pub fn socket_astrids_creativity(base_text: &str, parsed: &ParsedItem) -> String {
    let norm = normalize_ctrl_alt_c_for_poe2price(base_text);
    let sections = split_sections(&norm);
    let ilvl_sec_idx = sections
        .iter()
        .position(|sec| sec.iter().any(|l| l.trim().starts_with("Item Level:")));

    let has_horror = parsed.mods.iter().any(|m| is_horror_augment_mod(&m.text));
    let iron_step = |pct: i32, apply_horror: bool| -> i32 {
        let s = i32::from(parsed.sockets.max(1));
        if apply_horror {
            if pct >= s * 31 {
                32
            } else {
                (18.0_f64 * 1.60).round() as i32
            }
        } else if pct >= s * 20 {
            20
        } else {
            18
        }
    };

    let mut out_sections: Vec<Vec<String>> = Vec::with_capacity(sections.len() + 1);
    let mut inserted_astrid = false;
    let mut reduced_def_rune_pct: Option<i32> = None;
    let mut reduced_phys_rune: Option<(i32, i32)> = None;

    for (sec_idx, sec) in sections.iter().enumerate() {
        let is_post_ilvl = ilvl_sec_idx.is_some_and(|i| sec_idx > i);
        if is_post_ilvl && is_rune_section(sec) {
            let mut kept: Vec<String> = Vec::with_capacity(sec.len() + 1);
            let mut has_astrid = false;
            for l in sec {
                let t = l.trim();
                if t.is_empty() || (t.starts_with('{') && t.ends_with('}')) {
                    continue;
                }
                if t.to_ascii_lowercase().contains("additional crafted modifier") {
                    has_astrid = true;
                    kept.push(l.trim_end().to_string());
                    continue;
                }
                if is_defence_rune_line(t)
                    && let Some(pct_u16) = first_int_in_mod(t)
                    && pct_u16 > 0
                {
                    let pct = i32::from(pct_u16);
                    let new_pct = (pct - iron_step(pct, has_horror)).max(0);
                    reduced_def_rune_pct = Some(new_pct);
                    if new_pct > 0 {
                        kept.push(replace_first_int_in_line(t, new_pct));
                    }
                    continue;
                }
                if is_weapon_phys_rune_line(t)
                    && let Some(pct_u16) = first_int_in_mod(t)
                    && pct_u16 > 0
                {
                    let pct = i32::from(pct_u16);
                    let new_pct = (pct - iron_step(pct, false)).max(0);
                    reduced_phys_rune = Some((pct, new_pct));
                    if new_pct > 0 {
                        kept.push(replace_first_int_in_line(t, new_pct));
                    }
                    continue;
                }
                kept.push(l.trim_end().to_string());
            }
            if !has_astrid {
                kept.push(ASTRIDS_CREATIVITY_RUNE_LINE.to_string());
            }
            inserted_astrid = true;
            if !kept.is_empty() {
                out_sections.push(kept);
            }
        } else {
            let kept: Vec<String> = sec
                .iter()
                .map(|l| l.trim_end().to_string())
                .filter(|l| !l.trim().is_empty())
                .collect();
            if !kept.is_empty() {
                out_sections.push(kept);
            }
            if Some(sec_idx) == ilvl_sec_idx
                && !sections[(sec_idx + 1)..].iter().any(|s| is_rune_section(s))
            {
                out_sections.push(vec![ASTRIDS_CREATIVITY_RUNE_LINE.to_string()]);
                inserted_astrid = true;
            }
        }
    }

    if !inserted_astrid {
        out_sections.push(vec![ASTRIDS_CREATIVITY_RUNE_LINE.to_string()]);
    }

    let rebuilt = out_sections
        .into_iter()
        .map(|sec| sec.join("\n"))
        .collect::<Vec<_>>()
        .join("\n--------\n");

    // Preserve explicit Prefix/Suffix headers if any held modifier would be side-ambiguous
    // when re-parsed as plain Ctrl+C (e.g. Prefix Rarity on Amulets/Rings/Helmets).
    let preserved = {
        let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len());
        let mut any_fractured = parsed.fractured_item;
        for m in &parsed.mods {
            if m.fractured {
                any_fractured = true;
            }
            if let Some(entry) = build_synth_mod_entry(
                &parsed.slot_key,
                Some(&m.side),
                &m.text,
                m.effective_quality_pct(),
                m.crafted,
                m.fractured,
                m.desecrated,
            ) {
                entries.push(entry);
            }
        }
        let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
        if explicit_lines.iter().any(|l| l.starts_with('{')) {
            rebuild_item_with_explicit_lines(&rebuilt, &explicit_lines, any_fractured)
        } else {
            rebuilt
        }
    };

    if let Some(new_def_pct) = reduced_def_rune_pct {
        return refresh_armour_defence_headers(&preserved, parsed, None, Some(new_def_pct));
    }
    if let Some((old_phys_pct, new_phys_pct)) = reduced_phys_rune
        && old_phys_pct != new_phys_pct
    {
        return scale_weapon_phys_header(&preserved, parsed, old_phys_pct, new_phys_pct);
    }
    preserved
}

fn scale_weapon_phys_header(
    text: &str,
    orig_parsed: &ParsedItem,
    old_rune_pct: i32,
    new_rune_pct: i32,
) -> String {
    let (st, _) = state_from_parsed(orig_parsed);
    let mut explicit_phys_pct = 0i32;
    for i in 0..usize::from(st.len) {
        let m = st.mods[i];
        if poe2_craft_solver::state::mod_fam(m) == poe2_craft_solver::state::FAM_PHYS_PCT {
            explicit_phys_pct += i32::from(poe2_craft_solver::state::mod_val(m));
        }
    }
    let old_mult = 1.0 + f64::from(explicit_phys_pct + old_rune_pct) * 0.01;
    let new_mult = 1.0 + f64::from(explicit_phys_pct + new_rune_pct) * 0.01;
    if old_mult <= 1e-6 || new_mult <= 0.0 {
        return text.to_string();
    }
    let ratio = (new_mult / old_mult).clamp(0.2, 1.0);
    let mut out_lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Physical Damage:") {
            let range_tok = rest.split_whitespace().next().unwrap_or("");
            if let Some((lo_s, hi_s)) = range_tok.split_once('-')
                && let (Ok(lo), Ok(hi)) = (lo_s.parse::<f64>(), hi_s.parse::<f64>())
            {
                let nlo = (lo * ratio).round().max(1.0) as i32;
                let nhi = (hi * ratio).round().max(f64::from(nlo)) as i32;
                out_lines.push(format!("Physical Damage: {nlo}-{nhi} (augmented)"));
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    out_lines.join("\n")
}

/// Atomically remove TWO distinct explicit modifiers (`remove_idx_a`, `remove_idx_b`) from
/// `parsed.mods` and append up to two replacement modifiers in ONE pass, specifying exact
/// `(crafted, fractured)` flags per replacement (e.g. `Bloodvial (unrevealed Suffix) -> Essence of
/// the Breach (Fractured Crafted Prefix) -> Reveal Bloodmark (Fractured Suffix)`).
#[allow(clippy::too_many_arguments)]
pub fn remove_two_mods_and_add_with_flags(
    base_text: &str,
    parsed: &ParsedItem,
    remove_idx_a: usize,
    add_mod_a: Option<&str>,
    crafted_a: bool,
    fractured_a: bool,
    remove_idx_b: usize,
    add_mod_b: Option<&str>,
    crafted_b: bool,
    fractured_b: bool,
) -> String {
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len() + 2);
    let mut any_fractured = fractured_a || fractured_b || parsed.fractured_item;
    let mut defence_changed = false;
    let mut weapon_changed = false;

    for (idx, m) in parsed.mods.iter().enumerate() {
        if idx == remove_idx_a || idx == remove_idx_b {
            if mod_touches_local_defence(&m.text) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(&m.text) {
                weapon_changed = true;
            }
            continue;
        }
        if m.fractured {
            any_fractured = true;
        }
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &m.text,
            m.effective_quality_pct(),
            m.crafted,
            m.fractured,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }

    for (removed_idx, added_opt, is_crafted, is_fractured) in [
        (remove_idx_a, add_mod_a, crafted_a, fractured_a),
        (remove_idx_b, add_mod_b, crafted_b, fractured_b),
    ] {
        if let Some(added) = added_opt
            && !added.trim().is_empty()
        {
            if mod_touches_local_defence(added) {
                defence_changed = true;
            }
            if mod_touches_local_weapon(added) {
                weapon_changed = true;
            }
            let side_opt = parsed.mods.get(removed_idx).map(|m| m.side.as_str());
            if let Some(entry) = build_synth_mod_entry(
                &parsed.slot_key,
                side_opt,
                added,
                0,
                is_crafted,
                is_fractured,
                false,
            ) {
                entries.push(entry);
            }
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let mut rebuilt = rebuild_item_with_explicit_lines(base_text, &explicit_lines, any_fractured);
    if parsed.rarity.eq_ignore_ascii_case("Magic") && !parsed.base_type.trim().is_empty() {
        rebuilt = set_item_rarity_and_base(&rebuilt, "Magic", &parsed.base_type);
    }
    if defence_changed {
        rebuilt = refresh_armour_defence_headers(&rebuilt, parsed, None, None);
    }
    if weapon_changed {
        rebuilt = refresh_weapon_combat_headers(&rebuilt, parsed);
    }
    rebuilt
}

/// Atomically remove TWO distinct explicit modifiers (`remove_idx_a`, `remove_idx_b`) from
/// `parsed.mods` and append up to two replacement modifiers in ONE pass.
///
/// Avoids re-parsing and text-matching between steps, which previously failed on 2-line hybrid
/// `Ctrl+Alt+C` modifiers whose inline `(lo-hi)` roll ranges were stripped in pass 1 (synthesizing
/// illegal 7-mod / 4-prefix items).
#[allow(clippy::too_many_arguments)]
pub fn remove_two_mods_and_add(
    base_text: &str,
    parsed: &ParsedItem,
    remove_idx_a: usize,
    add_mod_a: Option<&str>,
    remove_idx_b: usize,
    add_mod_b: Option<&str>,
    mark_fractured: bool,
) -> String {
    remove_two_mods_and_add_with_flags(
        base_text,
        parsed,
        remove_idx_a,
        add_mod_a,
        false,
        mark_fractured,
        remove_idx_b,
        add_mod_b,
        false,
        mark_fractured,
    )
}

/// Divide every numeric value in `line` by `1 + quality_pct / 100` to recover the unscaled
/// base roll value from plain `Ctrl+C` catalyst-scaled text, stripping any trailing `(lo-hi)`
/// roll range. Exact inverse of `floor(base * (100 + q) / 100)` whenever an exact integer exists.
pub(crate) fn unscale_mod_numbers(line: &str, quality_pct: u8) -> String {
    if quality_pct == 0 {
        return strip_inline_roll_ranges(line);
    }
    let div = 1.0 + f64::from(quality_pct) * 0.01;
    let q = i64::from(quality_pct);
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n && (bytes[i].is_ascii_digit() || (!has_dot && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    has_dot = true;
                }
                i += 1;
            }
            let num_str = &line[start..i];
            if let Ok(v) = num_str.parse::<f64>() {
                if has_dot {
                    let uv = ((v / div) * 10.0).round() * 0.1;
                    out.push_str(&format!("{uv:.1}"));
                } else if let Ok(vi) = num_str.parse::<i64>() {
                    let uv = if vi == 0 {
                        0
                    } else {
                        let cand = (v / div).ceil() as i64;
                        if cand > 0 && (cand * (100 + q)) / 100 == vi {
                            cand
                        } else {
                            (v / div).round().max(1.0) as i64
                        }
                    };
                    out.push_str(&uv.to_string());
                } else {
                    out.push_str(&format!("{}", (v / div).round() as i64));
                }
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

/// Extract the `<Kind>` label from a jewellery catalyst header line `Quality (<Kind>): +<N>%`.
pub fn detect_existing_catalyst_kind(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.len() >= 9
            && trimmed[..9].eq_ignore_ascii_case("quality (")
            && let Some(close) = trimmed[9..].find("):")
        {
            let kind = trimmed[9..9 + close].trim();
            if !kind.is_empty() {
                return Some(kind.to_string());
            }
        }
    }
    None
}

/// Map a canonical PoE2 1.0 jewellery `Quality (<Kind>)` label to its exact `CATALYST_SPECS` name.
pub fn catalyst_name_for_quality_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "life modifiers" => Some("Flesh Catalyst"),
        "mana modifiers" => Some("Neural Catalyst"),
        "defense modifiers" | "defence modifiers" => Some("Carapace Catalyst"),
        "attack modifiers" => Some("Reaver Catalyst"),
        "caster modifiers" => Some("Sibilant Catalyst"),
        "speed modifiers" => Some("Skittering Catalyst"),
        "attribute modifiers" => Some("Adaptive Catalyst"),
        "chaos modifiers" => Some("Chayula's Catalyst"),
        "physical modifiers" => Some("Uul-Netol's Catalyst"),
        "fire modifiers" => Some("Xoph's Catalyst"),
        "cold modifiers" => Some("Tul's Catalyst"),
        "lightning modifiers" => Some("Esh's Catalyst"),
        "minion modifiers" => Some("Necrotic Catalyst"),
        _ => None,
    }
}

/// Map a canonical PoE2 1.0 `CATALYST_SPECS` catalyst name to its in-game `Quality (<Kind>)` label.
pub fn quality_kind_for_catalyst_name(catalyst: &str) -> Option<&'static str> {
    match catalyst.trim() {
        "Flesh Catalyst" => Some("Life Modifiers"),
        "Neural Catalyst" => Some("Mana Modifiers"),
        "Carapace Catalyst" => Some("Defence Modifiers"),
        "Reaver Catalyst" => Some("Attack Modifiers"),
        "Sibilant Catalyst" => Some("Caster Modifiers"),
        "Skittering Catalyst" => Some("Speed Modifiers"),
        "Adaptive Catalyst" => Some("Attribute Modifiers"),
        "Chayula's Catalyst" => Some("Chaos Modifiers"),
        "Uul-Netol's Catalyst" => Some("Physical Modifiers"),
        "Xoph's Catalyst" => Some("Fire Modifiers"),
        "Tul's Catalyst" => Some("Cold Modifiers"),
        "Esh's Catalyst" => Some("Lightning Modifiers"),
        "Necrotic Catalyst" => Some("Minion Modifiers"),
        _ => None,
    }
}

/// Map a PoE2 1.0 `Quality (<Kind>)` label to its exact `CATALYST_SPECS` bit (`CAT_TAG_*`).
pub fn catalyst_tag_for_quality_kind(kind: &str) -> u16 {
    let Some(cat_name) = catalyst_name_for_quality_kind(kind) else {
        return 0;
    };
    poe2_craft_solver::solver::CATALYST_SPECS
        .iter()
        .find(|&&(_, name)| name == cat_name)
        .map_or(0, |&(bit, _)| bit)
}

/// True when `mod_text` is scaled by PoE2 Catalyst quality of `catalyst_kind`
/// (e.g. `"Minion Modifiers"`, `"Caster Modifiers"`, `"Attack Modifiers"`, `"Life Modifiers"`,
/// `"Defence Modifiers"`, `"Fire Modifiers"`, `"Cold Modifiers"`, `"Lightning Modifiers"`,
/// `"Chaos Modifiers"`, `"Physical Modifiers"`, `"Attribute Modifiers"`, `"Speed Modifiers"`,
/// `"Mana Modifiers"`).
pub fn mod_matches_catalyst_kind(mod_text: &str, catalyst_kind: &str) -> bool {
    let low = mod_text.to_ascii_lowercase();
    let kind = catalyst_kind.trim().to_ascii_lowercase();
    if low.contains("to maximum quality") || low.contains("effect of socketed") {
        return false;
    }
    if kind.contains("minion") || kind.contains("necrotic") {
        return low.contains("minion") && !low.contains("melee splash");
    }
    if kind.contains("caster") || kind.contains("sibilant") {
        return low.contains("spell") || low.contains("cast speed");
    }
    if kind.contains("attack") || kind.contains("reaver") {
        return low.contains("attack")
            || low.contains("melee")
            || low.contains("accuracy")
            || (low.contains("adds ") && low.contains(" to attacks"));
    }
    if kind.contains("life") || kind.contains("flesh") {
        return low.contains("maximum life") || low.contains("life regeneration");
    }
    if kind.contains("mana") || kind.contains("neural") {
        return low.contains("maximum mana") || low.contains("mana regeneration");
    }
    if kind.contains("defence") || kind.contains("defense") || kind.contains("carapace") {
        return (low.contains("energy shield") || low.contains("evasion") || low.contains("armour"))
            && !low.contains("minion");
    }
    if kind.contains("attribute") || kind.contains("adaptive") {
        return low.contains("to strength")
            || low.contains("to dexterity")
            || low.contains("to intelligence")
            || low.contains("to all attributes");
    }
    if kind.contains("chaos") || kind.contains("chayula") {
        return low.contains("chaos");
    }
    if kind.contains("physical") || kind.contains("uul-netol") {
        return low.contains("physical");
    }
    if kind.contains("fire") || kind.contains("xoph") {
        return low.contains("fire");
    }
    if kind.contains("cold") || kind.contains("tul") {
        return low.contains("cold");
    }
    if kind.contains("lightning") || kind.contains("esh") {
        return low.contains("lightning");
    }
    if kind.contains("speed") || kind.contains("skittering") {
        return low.contains("speed");
    }
    false
}

fn remove_catalyst_quality_line(text: &str) -> String {
    let sections = split_sections(text);
    let mut out_sections: Vec<Vec<String>> = Vec::with_capacity(sections.len());
    for sec in sections {
        let kept: Vec<String> = sec
            .into_iter()
            .filter(|l| {
                let t = l.trim();
                !(t.len() >= 9 && t[..9].eq_ignore_ascii_case("quality ("))
            })
            .map(ToString::to_string)
            .collect();
        if kept.iter().any(|l| !l.trim().is_empty()) {
            out_sections.push(kept);
        }
    }
    out_sections
        .into_iter()
        .map(|sec| sec.join("\n"))
        .collect::<Vec<_>>()
        .join("\n--------\n")
}

/// True when a newly added modifier line (`mod_text`) is scaled by `catalyst_kind` on `slot_key`,
/// consulting `poe2db_1_0.json` `catalyst_mask` tags first and falling back to
/// [`mod_matches_catalyst_kind`] when `poe2db` has no match.
pub(crate) fn mod_text_matches_catalyst_with_db(
    slot_key: &str,
    side: &str,
    mod_text: &str,
    desecrated: bool,
    catalyst_kind: &str,
    pdb: &Poe2Db,
) -> bool {
    let low = mod_text.to_ascii_lowercase();
    if low.contains("to maximum quality") || low.contains("effect of socketed") {
        return false;
    }
    let tag_bit = catalyst_tag_for_quality_kind(catalyst_kind);
    if !pdb.is_empty() && tag_bit != 0 {
        let single_side = [side];
        let sides: &[&str] = if side.is_empty() {
            &["prefix", "suffix"]
        } else {
            &single_side
        };
        for &candidate_side in sides {
            if let Some(mask) =
                pdb.lookup_mod_catalyst_mask_opt(slot_key, candidate_side, "", mod_text, desecrated)
            {
                return (mask & tag_bit) != 0;
            }
        }
    }
    mod_matches_catalyst_kind(mod_text, catalyst_kind)
}

/// Remove the jewellery `Quality (<Kind>): +<N>%` header line and restore any catalyst-scaled
/// explicit modifiers back to their unscaled `Q0%` base roll values (e.g. after
/// `Omen of Catalysing Exaltation` consumes all jewellery quality on slam).
pub fn clear_catalyst_quality(text: &str, parsed: &ParsedItem) -> String {
    let existing_kind = detect_existing_catalyst_kind(text);
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len());
    let mut any_fractured = parsed.fractured_item;

    for m in &parsed.mods {
        if m.fractured {
            any_fractured = true;
        }
        let raw = if m.quality_inc_pct > 0 {
            // `Ctrl+Alt+C`: `m.text` already holds the unscaled base roll values.
            m.text.clone()
        } else if parsed.quality > 0
            && let Some(ref kind) = existing_kind
            && mod_matches_catalyst_kind(&m.text, kind)
        {
            // Plain `Ctrl+C`: unscale numbers back to Q0% base roll values.
            unscale_mod_numbers(&m.text, parsed.quality)
        } else {
            m.text.clone()
        };
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &raw,
            0,
            m.crafted,
            m.fractured,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let rebuilt = rebuild_item_with_explicit_lines(text, &explicit_lines, any_fractured);
    remove_catalyst_quality_line(&rebuilt)
}

/// Set jewellery Catalyst quality (`Quality ({catalyst_kind}): +{target_q}% (augmented)`) AND
/// scale every modifier matching `catalyst_kind` using PoE2's exact `floor(v * (1 + q/100))`
/// formula (e.g. `+3 -> +4` Minion Skills at `Q34`, `35% / 20% -> 56% / 32%` at `Q60`).
pub fn set_catalyst_quality(
    text: &str,
    parsed: &ParsedItem,
    target_q: u8,
    catalyst_kind: &str,
) -> String {
    set_catalyst_quality_with_db(text, parsed, target_q, catalyst_kind, None)
}

/// Same as [`set_catalyst_quality`], consulting `poe2db_1_0.json` `catalyst_mask` tags first when
/// `pdb` is supplied so multi-tag and non-substring modifiers (e.g. `AllResistances`, `ManaLeech`,
/// `+3 Spell/Minion/Melee` vs unscalable `+3 Projectile/Trap`) scale with 100% PoE2 1.0.1 fidelity.
pub fn set_catalyst_quality_with_db(
    text: &str,
    parsed: &ParsedItem,
    target_q: u8,
    catalyst_kind: &str,
    pdb: Option<&Poe2Db>,
) -> String {
    let kind_label = if catalyst_kind.trim().is_empty() {
        "Minion Modifiers"
    } else {
        catalyst_kind.trim()
    };
    let target_tag = catalyst_tag_for_quality_kind(kind_label);

    // Detect if existing item text already had this same (or a different) catalyst quality applied.
    let existing_kind = detect_existing_catalyst_kind(text);
    let existing_tag = existing_kind
        .as_deref()
        .map_or(0, catalyst_tag_for_quality_kind);
    let existing_same_cat = existing_kind
        .as_deref()
        .is_some_and(|k| k.eq_ignore_ascii_case(kind_label));
    let switching_cat = existing_kind.is_some() && !existing_same_cat;

    let mod_matches = |m: &ParsedMod, kind: &str, tag_bit: u16| -> bool {
        let low = m.text.to_ascii_lowercase();
        if low.contains("to maximum quality") || low.contains("effect of socketed") {
            return false;
        }
        if let Some(db) = pdb
            && tag_bit != 0
            && let Some(mask) = db.lookup_mod_catalyst_mask_opt(
                &parsed.slot_key,
                &m.side,
                &m.name,
                &m.text,
                m.desecrated,
            )
        {
            return (mask & tag_bit) != 0;
        }
        mod_matches_catalyst_kind(&m.text, kind)
    };

    let mult_target = 1.0 + (target_q as f64) * 0.01;
    let mut entries: Vec<SynthModEntry> = Vec::with_capacity(parsed.mods.len());
    let mut any_fractured = parsed.fractured_item;

    for m in &parsed.mods {
        if m.fractured {
            any_fractured = true;
        }
        let already_scaled_in_text = m.quality_inc_pct == 0
            && m.quality_dec_pct == 0
            && parsed.quality > 0
            && existing_kind
                .as_deref()
                .is_some_and(|old_kind| mod_matches(m, old_kind, existing_tag));
        let (raw, q_inc) = if mod_matches(m, kind_label, target_tag) && target_q > 0 {
            let scaled_text = if already_scaled_in_text {
                // Plain Ctrl+C already scaled by `parsed.quality` (same or overlapping catalyst)
                // -> recover exact base roll before applying `target_q` so double-scaling or
                // double-flooring never occurs.
                let unscaled = unscale_mod_numbers(&m.text, parsed.quality);
                scale_mod_numbers_floor(&unscaled, mult_target)
            } else {
                // `m.text` holds unscaled base roll values -> apply target_q directly
                scale_mod_numbers_floor(&m.text, mult_target)
            };
            (scaled_text, 0)
        } else if switching_cat {
            // Switching catalyst kind wipes previous quality scaling back to Q0% first.
            let base_text = if already_scaled_in_text {
                unscale_mod_numbers(&m.text, parsed.quality)
            } else {
                m.text.clone()
            };
            (base_text, 0)
        } else {
            (m.text.clone(), m.effective_quality_pct())
        };
        if let Some(entry) = build_synth_mod_entry(
            &parsed.slot_key,
            Some(&m.side),
            &raw,
            q_inc,
            m.crafted,
            m.fractured,
            m.desecrated,
        ) {
            entries.push(entry);
        }
    }

    let explicit_lines = render_explicit_entries(&entries, &parsed.slot_key);
    let rebuilt = rebuild_item_with_explicit_lines(text, &explicit_lines, any_fractured);
    let q_line = format!("Quality ({kind_label}): +{target_q}% (augmented)");
    upsert_quality_line(&rebuilt, &q_line)
}

/// Build a lightweight cloned [`ParsedItem`] with catalyst quality `target_q` applied to all
/// matching explicit/implicit modifiers, mirroring [`set_catalyst_quality_with_db`] without
/// re-parsing clipboard text (used for `<0.02ms` GBDT catalyst scoring).
pub fn build_catalyzed_parsed_item(
    text: &str,
    parsed: &ParsedItem,
    target_q: u8,
    catalyst_kind: &str,
    tag_bit: u16,
    pdb: &Poe2Db,
) -> ParsedItem {
    let existing_kind = detect_existing_catalyst_kind(text);
    let existing_tag = existing_kind
        .as_deref()
        .map_or(0, catalyst_tag_for_quality_kind);
    let existing_same_cat = existing_kind
        .as_deref()
        .is_some_and(|k| k.eq_ignore_ascii_case(catalyst_kind));
    let switching_cat = existing_kind.is_some() && !existing_same_cat;
    let mult_target = 1.0 + f64::from(target_q) * 0.01;

    let mod_matches = |m: &ParsedMod, kind: &str, bit: u16| -> bool {
        let low = m.text.to_ascii_lowercase();
        if low.contains("to maximum quality") || low.contains("effect of socketed") {
            return false;
        }
        if bit != 0
            && let Some(mask) = pdb.lookup_mod_catalyst_mask_opt(
                &parsed.slot_key,
                &m.side,
                &m.name,
                &m.text,
                m.desecrated,
            )
        {
            return (mask & bit) != 0;
        }
        mod_matches_catalyst_kind(&m.text, kind)
    };
    let imp_matches = |imp_text: &str, kind: &str, bit: u16| -> bool {
        let low = imp_text.to_ascii_lowercase();
        if low.contains("to maximum quality")
            || low.contains("maximum quality is")
            || low.contains("effect of socketed")
            || low.starts_with("allocates ")
            || low.starts_with("grants skill:")
        {
            return false;
        }
        if bit != 0
            && let Some(mask) =
                pdb.lookup_mod_catalyst_mask_opt(&parsed.slot_key, "", "", imp_text, false)
        {
            return (mask & bit) != 0;
        }
        mod_matches_catalyst_kind(imp_text, kind)
    };

    let mut out = parsed.clone();
    out.quality = target_q;
    for m in &mut out.mods {
        let already_scaled_in_text = m.quality_inc_pct == 0
            && m.quality_dec_pct == 0
            && parsed.quality > 0
            && existing_kind
                .as_deref()
                .is_some_and(|old_kind| mod_matches(m, old_kind, existing_tag));
        if mod_matches(m, catalyst_kind, tag_bit) && target_q > 0 {
            m.text = if already_scaled_in_text {
                let unscaled = unscale_mod_numbers(&m.text, parsed.quality);
                scale_mod_numbers_floor(&unscaled, mult_target)
            } else {
                scale_mod_numbers_floor(&m.text, mult_target)
            };
            m.quality_inc_pct = 0;
            m.quality_dec_pct = 0;
        } else if switching_cat {
            if already_scaled_in_text {
                m.text = unscale_mod_numbers(&m.text, parsed.quality);
            }
            m.quality_inc_pct = 0;
            m.quality_dec_pct = 0;
        }
    }
    for imp in &mut out.implicits {
        let imp_already_scaled = parsed.quality > 0
            && existing_kind
                .as_deref()
                .is_some_and(|old_kind| imp_matches(imp, old_kind, existing_tag));
        if imp_matches(imp, catalyst_kind, tag_bit) && target_q > 0 {
            *imp = if imp_already_scaled {
                let unscaled = unscale_mod_numbers(imp, parsed.quality);
                scale_mod_numbers_floor(&unscaled, mult_target)
            } else {
                scale_mod_numbers_floor(imp, mult_target)
            };
        } else if switching_cat && imp_already_scaled {
            *imp = unscale_mod_numbers(imp, parsed.quality);
        }
    }
    out
}

fn upsert_quality_line(text: &str, quality_line: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.iter().any(|l| l.trim().starts_with("Quality")) {
        return lines
            .into_iter()
            .map(|l| {
                if l.trim().starts_with("Quality") {
                    quality_line.to_string()
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }

    // Insert right after the first `--------` separator (standard PoE2 header placement)
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
    let mut inserted = false;
    for l in lines {
        out.push(l.to_string());
        if !inserted && l.trim().starts_with("--------") {
            out.push(quality_line.to_string());
            inserted = true;
        }
    }
    if !inserted {
        out.push("--------".to_string());
        out.push(quality_line.to_string());
    }
    out.join("\n")
}

/// Map a PoE2 1.0 Elemental Resistance tier (`1..=5`) or rolled percentage to the exact
/// same-tier Chaos Resistance percentage produced by `Void Flux`:
/// T1 `25%`, T2 `21%`, T3 `17%`, T4 `13%`, T5+ `9%`.
pub fn void_flux_chaos_res_pct(m: &ParsedMod) -> u16 {
    let low = m.text.to_ascii_lowercase();
    let is_hybrid_ele_chaos = low.contains("and chaos resistances");
    let tier = if m.tier > 0 {
        m.tier
    } else if is_hybrid_ele_chaos {
        // Desecrated hybrid `<Ele> and Chaos Resistances`: T1 is 17-20%, T2 is 13-16%, T3 is 9-12%.
        let roll = first_int_in_mod(&m.text).unwrap_or(0);
        if roll >= 17 {
            1
        } else if roll >= 13 {
            2
        } else if roll >= 9 {
            3
        } else {
            4
        }
    } else {
        let roll = first_int_in_mod(&m.text).unwrap_or(0);
        if roll >= 41 {
            1
        } else if roll >= 36 {
            2
        } else if roll >= 30 {
            3
        } else if roll >= 24 {
            4
        } else {
            5
        }
    };
    match tier {
        1 => 25,
        2 => 21,
        3 => 17,
        4 => 13,
        _ => 9,
    }
}

/// Convert a Desecrated hybrid `<OldEle> and Chaos Resistances` suffix into
/// `+<roll>% to <target_ele> and Chaos Resistances` (e.g. `Blazing Flux` on `Lightning and Chaos`
/// -> `Fire and Chaos`, enabling `Xoph's Catalyst` scaling on both resistances).
pub fn replace_hybrid_ele_chaos_with_ele(
    text: &str,
    parsed: &ParsedItem,
    res_idx: usize,
    target_ele: &str,
) -> String {
    let Some(target_mod) = parsed.mods.get(res_idx) else {
        return text.to_string();
    };
    let roll = first_int_in_mod(&target_mod.text).unwrap_or(18);
    let new_line = format!("+{roll}% to {target_ele} and Chaos Resistances");
    remove_mod_and_add_with_side(
        text,
        parsed,
        Some(res_idx),
        Some(&new_line),
        Some("suffix"),
        false,
        false,
        target_mod.desecrated,
    )
}

fn first_int_in_mod(text: &str) -> Option<u16> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(v) = text[start..i].parse::<u16>() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

/// Apply `Void Flux` to explicit Elemental Resistance modifier `res_idx`, replacing it with
/// same-tier Chaos Resistance (T1 `25%`, T2 `21%`, T3 `17%`, T4 `13%`).
pub fn replace_ele_res_with_chaos_res(text: &str, parsed: &ParsedItem, res_idx: usize) -> String {
    let Some(target_mod) = parsed.mods.get(res_idx) else {
        return text.to_string();
    };
    let chaos_pct = void_flux_chaos_res_pct(target_mod);
    let chaos_line = format!("+{chaos_pct}% to Chaos Resistance");
    remove_mod_and_add_with_side(
        text,
        parsed,
        Some(res_idx),
        Some(&chaos_line),
        Some("suffix"),
        false,
        false,
        false,
    )
}

/// Apply `Essence of Horror` (removing `remove_suffix_idx` if present), add
/// `60% increased effect of Socketed Augment Items (crafted)`, set `Quality: +20% (augmented)`,
/// socket `2× Greater Iron Rune` (or `sockets×`, scaled by `+60%` -> `58%` ES/AR/EV for `2S`),
/// and recompute exact projected header Energy Shield / Armour / Evasion!
pub fn add_horror_and_project_runes(
    text: &str,
    parsed: &ParsedItem,
    remove_suffix_idx: Option<usize>,
) -> String {
    let with_horror = remove_mod_and_add_with_side(
        text,
        parsed,
        remove_suffix_idx,
        Some(HORROR_MOD_TEXT),
        Some("suffix"),
        true,
        false,
        false,
    );

    let target_q = parsed.quality.max(20);
    let with_q = upsert_quality_line(&with_horror, &format!("Quality: +{target_q}% (augmented)"));
    let sockets = parsed.sockets.max(2);
    // Preserve already-socketed higher-tier defence runes (e.g. 2x Perfect Iron Rune = 40% -> 64%
    // with Horror), defaulting to 2x Greater Iron Rune (36% -> 58%) when un-runed.
    let existing_base_rune = parsed
        .rune_es_inc
        .max(parsed.rune_ev_inc)
        .max(parsed.rune_ar_inc);
    let base_rune_pct = existing_base_rune.max(i32::from(sockets) * 18);
    let horror_rune_pct = (f64::from(base_rune_pct) * 1.60).round() as i32;
    let rune_line = format!(
        "{horror_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
    );

    let with_rune = upsert_defence_rune_line(&with_q, &rune_line);
    refresh_armour_defence_headers(&with_rune, parsed, Some(target_q), Some(horror_rune_pct))
}

fn upsert_defence_rune_line(text: &str, rune_line: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let has_def_rune = lines.iter().any(|l| {
        let low = l.trim().to_ascii_lowercase();
        low.contains("(rune)") && low.contains("armour, evasion and energy shield")
    });
    if has_def_rune {
        return lines
            .into_iter()
            .map(|l| {
                let low = l.trim().to_ascii_lowercase();
                if low.contains("(rune)") && low.contains("armour, evasion and energy shield") {
                    rune_line.to_string()
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }

    // Insert right after the `Item Level:` section's trailing `--------`
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 3);
    let mut after_ilvl = false;
    let mut inserted = false;
    for l in lines {
        let trimmed = l.trim();
        out.push(l.to_string());
        if trimmed.starts_with("Item Level:") {
            after_ilvl = true;
            continue;
        }
        if after_ilvl && !inserted && trimmed.starts_with("--------") {
            out.push(rune_line.to_string());
            out.push("--------".to_string());
            inserted = true;
            after_ilvl = false;
        }
    }
    if !inserted {
        out.push("--------".to_string());
        out.push(rune_line.to_string());
    }
    out.join("\n")
}

/// Extract observed and projected Q20+Iron Energy Shield for reporting.
pub fn observe_and_project_es(parsed: &ParsedItem) -> (i32, i32) {
    let (st, meta) = state_from_parsed(parsed);
    if poe2_craft_solver::is_attack_weapon_slot(meta.slot_id) {
        return (0, 0);
    }
    let (proj_es, _, _) = projected_defences(&st, &meta, false);
    let obs = parsed.energy_shield.max(0);
    let proj = if obs > 0 || meta.base_es > 0 {
        proj_es.max(obs)
    } else {
        0
    };
    (obs, proj)
}
