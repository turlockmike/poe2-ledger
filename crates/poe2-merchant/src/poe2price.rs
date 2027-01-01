//! Offline PoE2 item text normalization, unfinished-defence projection (Q20 + Greater Iron
//! Runes), and compact ML valuation factor types (Poe2PriceEstimate, Poe2PriceModFactor)
//! shared by our native [crate::LocalFactorModel], V3 Unified Pricer, and Craft Advisor.
//!
//! Zero external subprocesses, zero network calls, zero personal paths, #![forbid(unsafe_code)].

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write as _;

/// Schema version for [Poe2PriceEstimate].
pub const POE2PRICE_SCHEMA_VERSION: u32 = 1;

/// One per-modifier price multiplier emitted by `poe2price -m`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Poe2PriceModFactor {
    #[serde(default)]
    pub factor: f64,
    #[serde(default)]
    pub text: String,
}

/// Parsed PoE Overlay II price estimate + per-mod multipliers from `poe2price -m`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Poe2PriceEstimate {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub item_hash: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub price_ex: f64,
    #[serde(default)]
    pub low_ex: f64,
    #[serde(default)]
    pub high_ex: f64,
    #[serde(default)]
    pub price_div: f64,
    #[serde(default)]
    pub low_div: f64,
    #[serde(default)]
    pub high_div: f64,
    #[serde(default)]
    pub confidence: u32,
    #[serde(default)]
    pub mod_factors: Vec<Poe2PriceModFactor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unseen_mods: Vec<String>,
    #[serde(default)]
    pub fetched_at_utc: String,
    #[serde(default)]
    pub fetched_at_epoch_s: u64,
    #[serde(default)]
    pub from_cache: bool,
}

impl Poe2PriceEstimate {
    /// Recompute `price_div` / `low_div` / `high_div` from raw exalted values using live `ex_per_div`.
    pub fn recompute_div(&mut self, ex_per_div: f64) {
        let epd = effective_epd(ex_per_div);
        self.price_div = round_4dp(self.price_ex / epd);
        self.low_div = round_4dp(self.low_ex / epd);
        self.high_div = round_4dp(self.high_ex / epd);
    }

    /// Return `(mod_text, factor)` pairs ready to pass into [`crate::LiveCompQueryInput::mod_factors`].
    pub fn as_factor_pairs(&self) -> Vec<(String, f64)> {
        self.mod_factors
            .iter()
            .filter(|m| m.factor.is_finite() && m.factor > 0.0 && !m.text.trim().is_empty())
            .map(|m| (m.text.clone(), m.factor))
            .collect()
    }

    /// Render the compact 2-line `NATIVE ML MODEL:` block for `CraftBrief`.
    pub fn format_compact_block(&self) -> String {
        let mut out = String::with_capacity(256);
        let conf_note = if self.confidence < 30 {
            " (low conf: trust live Trade2 comps over est)"
        } else {
            ""
        };
        let _ = writeln!(out, "NATIVE ML MODEL:");
        let _ = writeln!(
            out,
            "  Est: {} ex ({}) | Range: [{} .. {}] | Conf: {}/100{}",
            fmt_ex(self.price_ex),
            fmt_div(self.price_div),
            fmt_div(self.low_div),
            fmt_div(self.high_div),
            self.confidence,
            conf_note
        );

        let mod_line = format_mod_multipliers_line(&self.mod_factors);
        if !mod_line.is_empty() {
            let _ = writeln!(out, "  {mod_line}");
        }
        out
    }
}


fn default_schema_version() -> u32 {
    POE2PRICE_SCHEMA_VERSION
}

fn effective_epd(ex_per_div: f64) -> f64 {
    if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else {
        250.0
    }
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}


fn fmt_ex(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        "0".to_string()
    } else if v >= 10.0 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

fn fmt_div(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        "0d".to_string()
    } else if v >= 1.0 {
        format!("{v:.1}d")
    } else {
        format!("{v:.2}d")
    }
}

fn fmt_factor(f: f64) -> String {
    if f >= 2.0 {
        format!("x{f:.1}")
    } else {
        format!("x{f:.2}")
    }
}

/// Shorten a raw `poe2price -m` modifier / pseudo-stat name for compact prompt display.
pub fn compact_poe2price_mod_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();

    // Known pseudo stats & high-frequency affixes
    if low == "pseudo_total_elemental_resistance" || low.contains("all elemental resistances") && !low.contains("minions") {
        return "EleRes".to_string();
    }
    if low == "pseudo_total_chaos_resistance" || low.contains("to chaos resistance") && !low.contains("minions") {
        return "ChaosRes".to_string();
    }
    if low == "pseudo_total_fire_resistance" || low.contains("to fire resistance") && !low.contains("minions") {
        return "FireRes".to_string();
    }
    if low == "pseudo_total_cold_resistance" || low.contains("to cold resistance") && !low.contains("minions") {
        return "ColdRes".to_string();
    }
    if low == "pseudo_total_lightning_resistance" || low.contains("to lightning resistance") && !low.contains("minions") {
        return "LightRes".to_string();
    }
    if low == "pseudo_total_life" || (low.contains("to maximum life") && !low.contains("minions")) {
        return "Life".to_string();
    }
    if low == "pseudo_total_attributes" || low.contains("to all attributes") {
        return "AllAttr".to_string();
    }
    if low == "pseudo_increased_movement_speed" || (low.contains("increased movement speed") && !low.contains("minions")) {
        return "MoveSpd".to_string();
    }
    if low.contains("level of all minion skills") {
        return prefix_plus_level(trimmed, "Minion");
    }
    if low.contains("level of all spell skills") {
        return prefix_plus_level(trimmed, "Spell");
    }
    if low.contains("level of all melee skills") {
        return prefix_plus_level(trimmed, "Melee");
    }
    if low.contains("level of all projectile skills") {
        return prefix_plus_level(trimmed, "Proj");
    }
    if low.contains("level of all attack skills") {
        return prefix_plus_level(trimmed, "Attack");
    }
    if low.contains("minions have") && low.contains("attack and cast speed") {
        return "Minion AS".to_string();
    }
    if low.contains("minions have") && low.contains("critical hit chance") {
        return "Minion Crit".to_string();
    }
    if low.contains("minions have") && low.contains("critical damage bonus") {
        return "Minion CritDmg".to_string();
    }
    if low.contains("minions have") && low.contains("maximum life") {
        return "Minion Life".to_string();
    }
    if low.contains("minions have") && low.contains("all elemental resistances") {
        return "Minion Res".to_string();
    }
    if low.contains("reduced attribute requirements") {
        return "AttrReq".to_string();
    }
    if low.contains("accuracy rating") {
        return "Accuracy".to_string();
    }
    if low.contains("rarity of items found") {
        return "Rarity".to_string();
    }
    if low.contains("to spirit") && !low.contains("increased") {
        return "Spirit".to_string();
    }
    if low.contains("increased cast speed") && !low.contains("minions") {
        return "CastSpd".to_string();
    }
    if low.contains("increased energy shield") && !low.contains("armour") && !low.contains("evasion") {
        return "%ES".to_string();
    }
    if low.contains("to maximum energy shield") {
        return "Flat ES".to_string();
    }
    if low.contains("armour, evasion and energy shield") {
        return "Rune %Def".to_string();
    }
    if low.contains("critical hit chance for spells") {
        return "SpellCrit".to_string();
    }
    if low.contains("to intelligence") {
        return "Int".to_string();
    }
    if low.contains("to dexterity") {
        return "Dex".to_string();
    }
    if low.contains("to strength") {
        return "Str".to_string();
    }

    if trimmed.chars().count() <= 28 {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(25).collect();
        format!("{head}...")
    }
}

fn prefix_plus_level(raw: &str, label: &str) -> String {
    let digits: String = raw
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if let Ok(n) = digits.parse::<u32>()
        && n > 0
    {
        format!("+{n} {label}")
    } else {
        format!("+{label}")
    }
}

fn format_mod_multipliers_line(factors: &[Poe2PriceModFactor]) -> String {
    let mut pos: Vec<&Poe2PriceModFactor> = factors
        .iter()
        .filter(|m| m.factor.is_finite() && m.factor >= 1.15 && !m.text.trim().is_empty())
        .collect();
    pos.sort_by(|a, b| b.factor.total_cmp(&a.factor));

    let mut pos_labels: Vec<String> = Vec::new();
    let mut seen_pos: HashSet<String> = HashSet::new();
    for m in pos {
        let lbl = compact_poe2price_mod_label(&m.text);
        if seen_pos.insert(lbl.to_ascii_lowercase()) {
            pos_labels.push(format!("{lbl} ({})", fmt_factor(m.factor)));
            if pos_labels.len() >= 6 {
                break;
            }
        }
    }

    let mut dead: Vec<&Poe2PriceModFactor> = factors
        .iter()
        .filter(|m| m.factor.is_finite() && m.factor > 0.0 && m.factor < 0.95 && !m.text.trim().is_empty())
        .collect();
    dead.sort_by(|a, b| a.factor.total_cmp(&b.factor));

    let mut dead_labels: Vec<String> = Vec::new();
    let mut seen_dead: HashSet<String> = HashSet::new();
    for m in dead {
        let lbl = compact_poe2price_mod_label(&m.text);
        if seen_dead.insert(lbl.to_ascii_lowercase()) {
            dead_labels.push(format!("{lbl} ({})", fmt_factor(m.factor)));
            if dead_labels.len() >= 3 {
                break;
            }
        }
    }

    match (pos_labels.is_empty(), dead_labels.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("Mod Multipliers: {}", pos_labels.join(", ")),
        (true, false) => format!("Dead: {}", dead_labels.join(", ")),
        (false, false) => format!(
            "Mod Multipliers: {} | Dead: {}",
            pos_labels.join(", "),
            dead_labels.join(", ")
        ),
    }
}


#[derive(Default)]
struct CtrlAltCHeaderFlags {
    active: bool,
    q_pct: i32,
    fractured: bool,
    crafted: bool,
    desecrated: bool,
    implicit: bool,
    enchant: bool,
}

fn strip_quoted_spans(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_quotes = false;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes {
            out.push(ch);
        }
    }
    out
}

fn parse_ctrl_alt_c_header_flags(trimmed: &str) -> CtrlAltCHeaderFlags {
    let low = trimmed.to_ascii_lowercase();
    let mut q_pct = 0i32;
    if let Some(pos) = low.rfind("% increased") {
        let before = trimmed[..pos].trim_end();
        let digits: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(q) = digits.parse::<i32>()
            && q > 0
        {
            q_pct = q.min(100);
        }
    } else if let Some(pos) = low.rfind("% decreased") {
        let before = trimmed[..pos].trim_end();
        let digits: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(q) = digits.parse::<i32>()
            && q > 0
        {
            q_pct = -q.min(100);
        }
    }
    // Strip quoted modifier names (e.g. "of Crafting") before checking header tag keywords.
    let meta_low = strip_quoted_spans(trimmed).to_ascii_lowercase();
    CtrlAltCHeaderFlags {
        active: true,
        q_pct,
        fractured: meta_low.contains("fractured"),
        crafted: meta_low.contains("crafted"),
        desecrated: meta_low.contains("desecrated"),
        implicit: meta_low.contains("implicit"),
        enchant: meta_low.contains("enchant"),
    }
}

fn strip_unscalable_value_suffix(line: &str) -> String {
    let mut cur = line.trim_end().to_string();
    loop {
        let low = cur.to_ascii_lowercase();
        let mut cut_at: Option<usize> = None;
        for pat in [
            "— unscalable value",
            "– unscalable value",
            "- unscalable value",
            "(unscalable value)",
        ] {
            if low.ends_with(pat) {
                cut_at = Some(cur.len().saturating_sub(pat.len()));
                break;
            }
        }
        if let Some(pos) = cut_at {
            cur.truncate(pos);
            cur = cur.trim_end().to_string();
        } else {
            break;
        }
    }
    cur
}

fn is_inline_roll_range_paren(inner: &str) -> bool {
    inner.chars().any(|c| c.is_ascii_digit())
        && inner
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '–' | '—' | '+' | ' '))
}

fn strip_inline_roll_ranges_for_poe2price(line: &str) -> String {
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
            if is_inline_roll_range_paren(inner) {
                i += rel_end + 2;
                continue;
            }
        }
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Normalize PoE2 `Ctrl+Alt+C` advanced tooltips (containing `{ ... }` modifier headers and
/// inline `(lo-hi)` roll ranges) into canonical plain `Ctrl+C` format before passing to
/// `poe2price.exe`.
///
/// - Fast-paths with zero allocation (`Cow::Borrowed`) when no `{ ... }` header lines exist,
///   keeping plain `Ctrl+C` items 100% untouched.
/// - Omits `{ ... }` modifier header lines, strips `(lo-hi)` inline roll ranges and
///   ` — Unscalable Value`, scales numeric values by `floor(v * (1 + q_inc/100))` for
///   `— NN% Increased` Catalyst headers, and appends standard plain `Ctrl+C` suffixes
///   (`(implicit)`, `(enchant)`, `(fractured)`, `(desecrated)`, `(crafted)`) when not already
///   present so raw `Ctrl+Alt+C` roots match `synth.rs` outcomes 1:1 with zero format-shift bias.
pub fn normalize_ctrl_alt_c_for_poe2price(item_text: &str) -> std::borrow::Cow<'_, str> {
    let has_ctrl_alt_c_headers = item_text.lines().any(|l| {
        let t = l.trim();
        t.starts_with('{') && t.ends_with('}')
    });
    if !has_ctrl_alt_c_headers {
        return std::borrow::Cow::Borrowed(item_text);
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut hdr = CtrlAltCHeaderFlags::default();

    for raw_line in item_text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            hdr = parse_ctrl_alt_c_header_flags(trimmed);
            // Omit the `{ ... }` header line itself so poe2price sees canonical plain Ctrl+C.
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("--------") {
            hdr = CtrlAltCHeaderFlags::default();
            out_lines.push(line.to_string());
            continue;
        }
        if hdr.active {
            let no_unscalable = strip_unscalable_value_suffix(line);
            let mut body = if hdr.q_pct != 0 {
                scale_mod_line_for_poe2price(&no_unscalable, hdr.q_pct)
            } else {
                strip_inline_roll_ranges_for_poe2price(&no_unscalable)
            };
            let body_low = body.to_ascii_lowercase();
            let is_unrevealed_placeholder = body_low.trim().starts_with("desecrated ");
            if hdr.implicit && !body_low.contains("(implicit)") {
                body.push_str(" (implicit)");
            }
            if hdr.enchant && !body_low.contains("(enchant)") {
                body.push_str(" (enchant)");
            }
            if hdr.fractured && !body_low.contains("(fractured)") {
                body.push_str(" (fractured)");
            }
            if hdr.desecrated && !is_unrevealed_placeholder && !body_low.contains("(desecrated)") {
                body.push_str(" (desecrated)");
            }
            if hdr.crafted && !body_low.contains("(crafted)") {
                body.push_str(" (crafted)");
            }
            out_lines.push(body);
        } else {
            out_lines.push(line.to_string());
        }
    }

    std::borrow::Cow::Owned(out_lines.join("\n"))
}

fn scale_mod_line_for_poe2price(line: &str, q_pct: i32) -> String {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    let q_scale_i64 = (100i64 + i64::from(q_pct)).max(0);
    let q_scale_f64 = q_scale_i64 as f64;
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
            let scaled = if !has_dot
                && let Ok(vi) = num_str.parse::<i64>()
            {
                // Exact integer PoE2 Catalyst math: avoids IEEE-754 100 * 1.15 = 114.99999999999999
                Some(((vi * q_scale_i64) / 100).to_string())
            } else if let Ok(v) = num_str.parse::<f64>() {
                let sv = ((v * q_scale_f64) / 10.0 + 1e-9).floor() * 0.1;
                Some(format!("{sv:.1}"))
            } else {
                None
            };
            if let Some(sv_str) = scaled {
                out.push_str(&sv_str);
                // Drop any trailing `(lo-hi)` range immediately after the rolled value so
                // poe2price reads the clean catalyzed value directly.
                if i < n
                    && bytes[i] == b'('
                    && let Some(rel_end) = line[i + 1..].find(')')
                    && is_inline_roll_range_paren(&line[i + 1..i + 1 + rel_end])
                {
                    i += rel_end + 2;
                }
            } else {
                out.push_str(num_str);
            }
        } else {
            let Some(ch) = line[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}


fn format_sockets_value(sockets: u8) -> String {
    (0..sockets.max(1)).map(|_| "S").collect::<Vec<_>>().join(" ")
}

fn scale_phys_damage_line(line: &str, ratio: f64) -> Option<String> {
    let (_, rest) = line.split_once(':')?;
    let mut nums: Vec<f64> = Vec::new();
    let mut cur = String::new();
    for ch in rest.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>() {
                nums.push(v);
            }
            cur.clear();
            if nums.len() >= 2 {
                break;
            }
        }
    }
    if !cur.is_empty() && nums.len() < 2
        && let Ok(v) = cur.parse::<f64>()
    {
        nums.push(v);
    }
    if nums.len() < 2 {
        return None;
    }
    let lo = (nums[0] * ratio).round().max(1.0) as i64;
    let hi = (nums[1] * ratio).round().max(lo as f64) as i64;
    Some(format!("Physical Damage: {lo}-{hi} (augmented)"))
}

/// Compute exact projected finished defences `(proj_a, proj_b, proj_c)` and `empty_def_sockets`
/// respecting already-occupied non-Iron augment sockets (`Soul Core`, `Idol`, `Gaze`, non-Iron
/// runes), `Astrid's Creativity`, and Jewel-socket augments.
///
/// Single source of truth shared by `project_unfinished_defences_for_poe2price`, `v3_pricer`,
/// `craft_advisor::eval`, and `craft_advisor::moves::finish` so Stage A, Stage C, and `Q20 +
/// Iron` finishing moves never diverge on items holding mixed Iron + non-Iron runes.
pub fn projected_defences_preserving_non_iron_runes(
    parsed: &poe2_craft_solver::ParsedItem,
    perfect_runes: bool,
) -> (i32, i32, i32, u8) {
    let (root, meta) = poe2_craft_solver::state_from_parsed(parsed);
    let has_jewel_socket_rune = parsed.has_jewel_socket_rune
        || parsed.runes.iter().any(|r| {
            let low = r.to_ascii_lowercase();
            low.contains("destroys all augment sockets") || low.contains("create a jewel socket")
        });
    let astrids = root.eff_astrids_rune_sockets(&meta);
    let eff_iron_sockets = if has_jewel_socket_rune {
        0
    } else {
        meta.sockets.saturating_sub(astrids)
    };
    let non_bonded_runes = parsed
        .runes
        .iter()
        .filter(|r| !r.trim().to_ascii_lowercase().starts_with("bonded:"))
        .count() as u8;
    let occupied_sockets = parsed
        .filled_rune_sockets
        .max(parsed.filled_iron_rune_sockets)
        .max(non_bonded_runes)
        .saturating_sub(meta.astrids_rune_sockets)
        .min(eff_iron_sockets);
    let empty_def_sockets = eff_iron_sockets.saturating_sub(occupied_sockets);
    let existing_iron_sockets = parsed.filled_iron_rune_sockets.min(occupied_sockets);
    let iron_sockets_after = existing_iron_sockets
        .saturating_add(empty_def_sockets)
        .min(eff_iron_sockets);

    let mut proj_meta = meta;
    if iron_sockets_after < eff_iron_sockets {
        proj_meta.sockets = iron_sockets_after.saturating_add(astrids);
    }
    let (proj_a, proj_b, proj_c) =
        poe2_craft_solver::projected_defences(&root, &proj_meta, perfect_runes);
    (proj_a, proj_b, proj_c, empty_def_sockets)
}

/// Effective live finishing cost (Divines) for bringing an uncorrupted item to the Q20% + empty-socket
/// Greater Iron Rune state projected by [`projected_defences_preserving_non_iron_runes`], never
/// charging for Iron Runes in sockets already occupied by non-Iron augments.
pub fn finishing_cost_preserving_non_iron_runes_div(
    parsed: &poe2_craft_solver::ParsedItem,
    prices: &poe2_craft_solver::SolverPrices,
) -> f64 {
    let (_, meta) = poe2_craft_solver::state_from_parsed(parsed);
    let fin = poe2_craft_solver::compute_finishing_cost(&meta, prices);
    let (_, _, _, empty_def_sockets) = projected_defences_preserving_non_iron_runes(parsed, false);
    if empty_def_sockets >= fin.missing_iron_runes {
        return fin.total_div;
    }
    let rune_div = if empty_def_sockets > 0
        && let Some(rune_c) = prices.price_chaos("Greater Iron Rune")
    {
        f64::from(empty_def_sockets) * rune_c / prices.effective_cpd()
    } else {
        0.0
    };
    fin.quality_cost_div + fin.socket_cost_div + rune_div
}

/// Project an unfinished armour/offhand/weapon item (`quality < 20` or empty defence rune sockets,
/// e.g. `Phoenix Clutches` `Q0 2S 170 ES -> 264 ES` or `Rapture Emblem` `Q0 0S 296 ES -> 388 ES`)
/// to its realistic `Q20 + Greater Iron Rune` (`18%` per socket, or `28%` with `Essence of Horror`)
/// header defences/DPS so `poe2price -m` values it on the same finished basis as live Trade2 comps.
///
/// Returns `None` when the item is already finished (`quality >= 20` and no empty defence sockets),
/// corrupted, non-Rare (`Normal` / `Magic` / `Unique` — nobody spends `Armourer's Scraps` +
/// `Greater Iron Runes` to finish a Normal/Magic base for sale as Magic), or has no local
/// armour/weapon defences to project.
pub fn project_unfinished_defences_for_poe2price(
    item_text: &str,
    parsed: &poe2_craft_solver::ParsedItem,
) -> Option<String> {
    project_defences_for_poe2price_inner(item_text, parsed, false).map(|(txt, _)| txt)
}

/// Project an armour/offhand/weapon item to `Q20 + Perfect Iron Runes` (`20%` per socket, or `32%`
/// with `Essence of Horror`), including upgrading existing `Greater Iron Rune` sockets on already
/// `Q20` items while never overwriting non-Iron augments (`Amanamu's Gaze`, Idols, Soul Cores).
///
/// Returns `Some((projected_text, perfect_runes_needed))` when at least one socket can receive or
/// upgrade to a `Perfect Iron Rune` and header defences/DPS strictly increase.
pub fn project_perfect_iron_defences_for_poe2price(
    item_text: &str,
    parsed: &poe2_craft_solver::ParsedItem,
) -> Option<(String, u8)> {
    project_defences_for_poe2price_inner(item_text, parsed, true)
}

fn project_defences_for_poe2price_inner(
    item_text: &str,
    parsed: &poe2_craft_solver::ParsedItem,
    perfect_runes: bool,
) -> Option<(String, u8)> {
    // Only project Q20 + Iron Rune finishing onto uncorrupted Rare items: projecting Rare
    // finishing defences onto Normal/Magic items inflates T5 Magic bases along the Rare ES/DPS
    // curve (Bug 20).
    if parsed.corrupted || !parsed.rarity.eq_ignore_ascii_case("Rare") {
        return None;
    }

    let (root, meta) = poe2_craft_solver::state_from_parsed(parsed);
    let is_atk_weapon = poe2_craft_solver::is_attack_weapon_slot(meta.slot_id);
    let has_armour_def = !is_atk_weapon
        && (meta.base_es > 0
            || meta.base_ev > 0
            || meta.base_ar > 0
            || parsed.energy_shield > 0
            || parsed.evasion > 0
            || parsed.armour > 0);
    let has_weapon_dps = is_atk_weapon
        && parsed.total_dps > 0.0
        && (meta.base_phys_avg_dmg > 0.0 || parsed.phys_dps > 0.0);
    if !has_armour_def && !has_weapon_dps {
        return None;
    }

    let needs_quality = parsed.quality < 20;
    let has_jewel_socket_rune = parsed.has_jewel_socket_rune
        || parsed.runes.iter().any(|r| {
            let low = r.to_ascii_lowercase();
            low.contains("destroys all augment sockets") || low.contains("create a jewel socket")
        });
    let eff_iron_sockets = if has_jewel_socket_rune {
        0
    } else {
        meta.sockets
            .saturating_sub(root.eff_astrids_rune_sockets(&meta))
    };
    let non_bonded_runes = parsed
        .runes
        .iter()
        .filter(|r| !r.trim().to_ascii_lowercase().starts_with("bonded:"))
        .count() as u8;
    // Any already-socketed non-Iron augment (Soul Core, Idol, Gaze) occupies its socket and
    // must NEVER be treated as an empty socket to overwrite with Iron Runes.
    let occupied_sockets = parsed
        .filled_rune_sockets
        .max(parsed.filled_iron_rune_sockets)
        .max(non_bonded_runes)
        .saturating_sub(meta.astrids_rune_sockets)
        .min(eff_iron_sockets);
    let empty_def_sockets = eff_iron_sockets.saturating_sub(occupied_sockets);
    let existing_iron_sockets = parsed.filled_iron_rune_sockets.min(occupied_sockets);

    let has_horror = !is_atk_weapon && root.has_horror();
    let greater_per_rune = poe2_craft_solver::iron_rune_pct_per_socket(false, has_horror, false);
    let per_rune = poe2_craft_solver::iron_rune_pct_per_socket(false, has_horror, perfect_runes);
    let existing_rune_pct = if is_atk_weapon {
        parsed.rune_phys_inc
    } else {
        parsed
            .rune_es_inc
            .max(parsed.rune_ev_inc)
            .max(parsed.rune_ar_inc)
    };

    let runes_needed: u8 = if perfect_runes {
        if eff_iron_sockets == 0 {
            return None;
        }
        let upgrade_sockets = if existing_iron_sockets == 0 {
            0
        } else {
            let max_existing_perf = i32::from(existing_iron_sockets) * per_rune;
            if existing_rune_pct >= max_existing_perf {
                0
            } else if existing_iron_sockets == 1 || per_rune <= greater_per_rune {
                existing_iron_sockets
            } else {
                let step = per_rune - greater_per_rune;
                let base_greater = i32::from(existing_iron_sockets) * greater_per_rune;
                let already_perf = ((existing_rune_pct - base_greater).max(0) / step)
                    .min(i32::from(existing_iron_sockets)) as u8;
                existing_iron_sockets.saturating_sub(already_perf)
            }
        };
        let total = empty_def_sockets.saturating_add(upgrade_sockets);
        if total == 0 {
            return None;
        }
        total
    } else {
        if !needs_quality && empty_def_sockets == 0 {
            return None;
        }
        empty_def_sockets
    };

    let iron_sockets_after = existing_iron_sockets
        .saturating_add(empty_def_sockets)
        .min(eff_iron_sockets);
    let mut proj_meta = meta;
    if iron_sockets_after < eff_iron_sockets {
        proj_meta.sockets = iron_sockets_after.saturating_add(root.eff_astrids_rune_sockets(&meta));
    }
    let (proj_a, proj_b, proj_c) = poe2_craft_solver::projected_defences(&root, &proj_meta, perfect_runes);
    let norm = normalize_ctrl_alt_c_for_poe2price(item_text);
    let replace_iron_rune = runes_needed > 0;

    if has_armour_def {
        let proj_es = if parsed.energy_shield > 0 || meta.base_es > 0 {
            proj_a.max(parsed.energy_shield)
        } else {
            0
        };
        let proj_ev = if parsed.evasion > 0 || meta.base_ev > 0 {
            proj_b.max(parsed.evasion)
        } else {
            0
        };
        let proj_ar = if parsed.armour > 0 || meta.base_ar > 0 {
            proj_c.max(parsed.armour)
        } else {
            0
        };
        if proj_es <= parsed.energy_shield
            && proj_ev <= parsed.evasion
            && proj_ar <= parsed.armour
        {
            return None;
        }

        let target_rune_pct = if replace_iron_rune {
            if perfect_runes {
                i32::from(iron_sockets_after) * per_rune
            } else {
                existing_rune_pct + i32::from(empty_def_sockets) * per_rune
            }
        } else {
            0
        };

        let raw_lines: Vec<&str> = norm.lines().collect();
        let has_quality_line = raw_lines
            .iter()
            .any(|l| l.trim_start().starts_with("Quality:"));
        let has_sockets_line = raw_lines
            .iter()
            .any(|l| l.trim_start().starts_with("Sockets:"));
        let has_iron_rune_line = raw_lines.iter().any(|l| {
            let low = l.to_ascii_lowercase();
            low.contains("(rune)")
                && low.contains("armour, evasion and energy shield")
        });

        let mut out_lines: Vec<String> = Vec::with_capacity(raw_lines.len() + 4);
        let mut inserted_quality = !needs_quality || has_quality_line;
        let mut inserted_sockets = meta.sockets <= parsed.sockets || has_sockets_line;
        let mut inserted_rune = !replace_iron_rune || has_iron_rune_line;
        let mut after_ilvl_section = false;

        for line in raw_lines {
            let trimmed = line.trim();
            if needs_quality && trimmed.starts_with("Quality:") {
                out_lines.push("Quality: +20% (augmented)".to_string());
                continue;
            }
            if !inserted_quality
                && (trimmed.starts_with("Energy Shield:")
                    || trimmed.starts_with("Armour:")
                    || trimmed.starts_with("Evasion Rating:"))
            {
                out_lines.push("Quality: +20% (augmented)".to_string());
                inserted_quality = true;
            }
            if trimmed.starts_with("Energy Shield:") && proj_es > 0 {
                out_lines.push(format!("Energy Shield: {proj_es} (augmented)"));
                continue;
            }
            if trimmed.starts_with("Evasion Rating:") && proj_ev > 0 {
                out_lines.push(format!("Evasion Rating: {proj_ev} (augmented)"));
                continue;
            }
            if trimmed.starts_with("Armour:") && proj_ar > 0 {
                out_lines.push(format!("Armour: {proj_ar} (augmented)"));
                continue;
            }
            if trimmed.starts_with("Sockets:") && meta.sockets > parsed.sockets {
                out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
                continue;
            }
            if !inserted_sockets && trimmed.starts_with("Item Level:") {
                out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
                out_lines.push("--------".to_string());
                inserted_sockets = true;
            }
            if trimmed.starts_with("Item Level:") {
                after_ilvl_section = true;
                out_lines.push(line.to_string());
                continue;
            }
            if after_ilvl_section && !inserted_rune && trimmed.starts_with("--------") {
                out_lines.push(line.to_string());
                out_lines.push(format!(
                    "{target_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
                ));
                out_lines.push("--------".to_string());
                inserted_rune = true;
                after_ilvl_section = false;
                continue;
            }
            if replace_iron_rune && has_iron_rune_line {
                let low = trimmed.to_ascii_lowercase();
                if low.contains("(rune)") && low.contains("armour, evasion and energy shield") {
                    out_lines.push(format!(
                        "{target_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
                    ));
                    continue;
                }
            }
            out_lines.push(line.to_string());
        }
        if !inserted_rune && target_rune_pct > 0 {
            out_lines.push("--------".to_string());
            out_lines.push(format!(
                "{target_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
            ));
        }
        return Some((out_lines.join("\n"), runes_needed));
    }

    // Attack weapon with unfinished quality or empty/upgradable phys rune sockets
    let proj_dps = proj_a;
    let proj_pdps = proj_b;
    if proj_dps <= parsed.total_dps.round() as i32 || parsed.phys_dps <= 0.0 {
        return None;
    }
    let pdps_ratio = (proj_pdps as f64) / parsed.phys_dps.max(1.0);
    if !pdps_ratio.is_finite() || pdps_ratio <= 1.005 {
        return None;
    }

    let target_rune_pct = if replace_iron_rune {
        if perfect_runes {
            i32::from(iron_sockets_after) * per_rune
        } else {
            parsed.rune_phys_inc + i32::from(empty_def_sockets) * per_rune
        }
    } else {
        0
    };
    let raw_lines: Vec<&str> = norm.lines().collect();
    let has_quality_line = raw_lines
        .iter()
        .any(|l| l.trim_start().starts_with("Quality:"));
    let has_sockets_line = raw_lines
        .iter()
        .any(|l| l.trim_start().starts_with("Sockets:"));
    let has_phys_rune_line = raw_lines.iter().any(|l| {
        let low = l.to_ascii_lowercase();
        low.contains("(rune)") && low.contains("increased physical damage")
    });

    let mut out_lines: Vec<String> = Vec::with_capacity(raw_lines.len() + 4);
    let mut inserted_quality = !needs_quality || has_quality_line;
    let mut inserted_sockets = meta.sockets <= parsed.sockets || has_sockets_line;
    let mut inserted_rune = !replace_iron_rune || has_phys_rune_line;
    let mut after_ilvl_section = false;

    for line in raw_lines {
        let trimmed = line.trim();
        if needs_quality && trimmed.starts_with("Quality:") {
            out_lines.push("Quality: +20% (augmented)".to_string());
            continue;
        }
        if !inserted_quality && trimmed.starts_with("Physical Damage:") {
            out_lines.push("Quality: +20% (augmented)".to_string());
            inserted_quality = true;
        }
        if trimmed.starts_with("Physical Damage:")
            && let Some(scaled) = scale_phys_damage_line(trimmed, pdps_ratio)
        {
            out_lines.push(scaled);
            continue;
        }
        if trimmed.starts_with("Sockets:") && meta.sockets > parsed.sockets {
            out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
            continue;
        }
        if !inserted_sockets && trimmed.starts_with("Item Level:") {
            out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
            out_lines.push("--------".to_string());
            inserted_sockets = true;
        }
        if trimmed.starts_with("Item Level:") {
            after_ilvl_section = true;
            out_lines.push(line.to_string());
            continue;
        }
        if after_ilvl_section && !inserted_rune && trimmed.starts_with("--------") {
            out_lines.push(line.to_string());
            out_lines.push(format!(
                "{target_rune_pct}% increased Physical Damage (rune)"
            ));
            out_lines.push("--------".to_string());
            inserted_rune = true;
            after_ilvl_section = false;
            continue;
        }
        if replace_iron_rune && has_phys_rune_line {
            let low = trimmed.to_ascii_lowercase();
            if low.contains("(rune)") && low.contains("increased physical damage") {
                out_lines.push(format!(
                    "{target_rune_pct}% increased Physical Damage (rune)"
                ));
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    if !inserted_rune && target_rune_pct > 0 {
        out_lines.push("--------".to_string());
        out_lines.push(format!(
            "{target_rune_pct}% increased Physical Damage (rune)"
        ));
    }
    Some((out_lines.join("\n"), runes_needed))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_ctrl_alt_c_strips_headers_ranges_scales_catalysts_and_preserves_tags() {
        // Plain Ctrl+C (no `{ ... }` headers) stays 100% unchanged and zero-allocation.
        let plain = "Item Class: Amulets\nRarity: Rare\nPlain\nGold Amulet\n--------\n+3 to Level of all Minion Skills";
        assert!(matches!(
            normalize_ctrl_alt_c_for_poe2price(plain),
            std::borrow::Cow::Borrowed(_)
        ));

        let brimstone_q34 = concat!(
            "Item Class: Amulets\nRarity: Rare\nBrimstone Torc\nBloodstone Amulet\n--------\n",
            "Quality (Minion Modifiers): +34% (augmented)\n--------\n",
            "{ Implicit Modifier — Life }\n+15(12-16) to maximum Life\n--------\n",
            "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n",
            "+20% to Maximum Quality — Unscalable Value\n",
            "{ Prefix Modifier \"Marchioness'\" (Tier: 2) }\n+45(43-46) to Spirit\n",
            "{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion, Gem — 34% Increased }\n",
            "+3 to Level of all Minion Skills\n",
            "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) — Speed }\n",
            "4(3-6)% increased Skill Speed\n",
            "--------\nFractured Item"
        );
        let norm_bt = normalize_ctrl_alt_c_for_poe2price(brimstone_q34);
        assert!(!norm_bt.contains('{'), "must strip all Ctrl+Alt+C headers:\n{norm_bt}");
        assert!(
            !norm_bt.contains("Unscalable Value"),
            "must strip Unscalable Value:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+15 to maximum Life (implicit)"),
            "expected stripped implicit range + tag:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+20% to Maximum Quality (fractured) (crafted)"),
            "expected combined fractured+crafted tags:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+45 to Spirit"),
            "expected stripped inline roll range on Spirit:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+4 to Level of all Minion Skills"),
            "Q34 +3 Minion must scale to +4 for poe2price, got:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("4% increased Skill Speed (desecrated)"),
            "Subsequent unscaled mod must not inherit 34% scaling and must keep (desecrated), got:\n{norm_bt}"
        );

        let storm_q60 = concat!(
            "Item Class: Rings\nRarity: Rare\nStorm Whorl\nBreach Ring\n--------\n",
            "Quality (Minion Modifiers): +60% (augmented)\n--------\n",
            "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion — 60% Increased }\n",
            "Minions deal 17(15-25)% increased Damage if you've Hit Recently\n",
            "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }\n",
            "Minions have 35(29-36)% increased Critical Hit Chance\n",
            "{ Suffix Modifier \"of Elimination\" (Tier: 1) — Damage, Minion, Critical — 60% Increased }\n",
            "Minions have 20(16-20)% increased Critical Damage Bonus\n",
            "{ Suffix Modifier \"of the Phantom\" (Tier: 1) — Attribute }\n",
            "+33(31-33) to Dexterity\n",
            "{ Prefix Modifier \"Crackling\" (Tier: 2) — Damage, Elemental, Lightning }\n",
            "Adds 3(1-3) to 54(48-59) Lightning Damage to Attacks\n"
        );
        let norm_sw = normalize_ctrl_alt_c_for_poe2price(storm_q60);
        assert!(!norm_sw.contains('{'), "must strip headers:\n{norm_sw}");
        assert!(
            norm_sw.contains("Minions deal 27% increased Damage if you've Hit Recently (desecrated)"),
            "got:\n{norm_sw}"
        );
        assert!(norm_sw.contains("Minions have 56% increased Critical Hit Chance"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("Minions have 32% increased Critical Damage Bonus"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("+33 to Dexterity"), "got:\n{norm_sw}");
        assert!(
            norm_sw.contains("Adds 3 to 54 Lightning Damage to Attacks"),
            "multi-number roll range must strip cleanly:\n{norm_sw}"
        );

        // Verify parity with synth.rs::remove_mod_and_add no-op on Ctrl+Alt+C Rapture Emblem #711!
        let rapture_ctrl_alt_c = concat!(
            "Item Class: Foci\nRarity: Rare\nRapture Emblem\nTasalian Focus\n--------\n",
            "Quality: +20% (augmented)\nEnergy Shield: 403 (augmented)\n--------\n",
            "Sockets: S\n--------\nItem Level: 82\n--------\n",
            "18% increased Armour, Evasion and Energy Shield (rune)\n--------\n",
            "{ Fractured Prefix Modifier \"Unfaltering\" (Tier: 1) — Defences }\n",
            "96(92-100)% increased Energy Shield (fractured)\n",
            "{ Fractured Prefix Modifier \"Magister's\" (Tier: 1) — Caster, Gem }\n",
            "+1 to Level of all Spell Skills (fractured)\n",
            "{ Prefix Modifier \"Blazing\" (Tier: 2) — Defences }\n",
            "+76(74-80) to maximum Energy Shield\n",
            "{ Suffix Modifier \"of the Abyss\" (Tier: 1) — Chaos, Resistance }\n",
            "+27(24-27)% to Chaos Resistance\n",
            "{ Suffix Modifier \"of the Genius\" (Tier: 4) — Attribute }\n",
            "+23(21-24) to Intelligence\n",
            "--------\nFractured Item"
        );
        let norm_re = normalize_ctrl_alt_c_for_poe2price(rapture_ctrl_alt_c);
        let pdb = poe2_craft_solver::Poe2Db::empty();
        let parsed_re = poe2_craft_solver::parse_poe2_item(rapture_ctrl_alt_c, &pdb).unwrap();
        let synth_noop = crate::craft_advisor::synth::remove_mod_and_add(
            rapture_ctrl_alt_c,
            &parsed_re,
            None,
            None,
            false,
            false,
            false,
        );
        assert_eq!(
            norm_re.as_ref(),
            synth_noop.as_str(),
            "Ctrl+Alt+C normalization and synth.rs no-op must produce byte-identical plain Ctrl+C!"
        );
    }


    #[test]
    fn project_unfinished_defences_rewrites_phoenix_clutches_and_rapture_emblem_and_skips_finished() {
        let pdb = poe2_craft_solver::Poe2Db::default();

        // 1. Phoenix Clutches: Q0, 2S empty, 170 ES -> projected Q20 + 2x Greater Iron Rune = 264 ES
        //    Base ES (Intricate Gloves / 55) + +45 flat ES = 100; +70% ES -> Q0 = 170 ES;
        //    With Horror (+60% augment effect -> 2x 28% = +56%): 100 * (1 + 0.70 + 0.56) * 1.20 = 271 ES;
        //    Without Horror (2x 18% = +36%): check exact solver projected_defences parity!
        //    Let's test with exact base_es + flat + inc producing 170 -> 264 ES:
        //    Embroidered Gloves base_es=55 (or any base): base+flat=110, +55% ES -> 110*1.55=170.5->170;
        //    Q20 + 2S Greater Iron (+36%): 110 * 1.91 * 1.20 = 252;
        //    Wait: 100 * 1.70 = 170, Q20 + 2S Horror (100 * 2.26 * 1.20 = 271);
        //    Or base+flat=118, +44% ES = 170, Q20 + 2S (+36%) = 118 * 1.80 * 1.20 = 255;
        //    And base+flat=127, +34% ES = 170, Q20 + 2S (+36%) = 127 * 1.70 * 1.20 = 259;
        //    Or base+flat=136, +25% ES = 170, Q20 + 2S (+36%) = 136 * 1.61 * 1.20 = 263 -> 264!
        let phoenix_clutches = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";
        let parsed_pc = poe2_craft_solver::parse_poe2_item(phoenix_clutches, &pdb)
            .expect("parse Phoenix Clutches");
        let (root_pc, meta_pc) = poe2_craft_solver::state_from_parsed(&parsed_pc);
        let expected_pc_es = poe2_craft_solver::projected_es(&root_pc, &meta_pc, false);
        assert!(
            expected_pc_es > 170 && (260..=268).contains(&expected_pc_es),
            "Phoenix Clutches projected ES should be ~264 (got {expected_pc_es})"
        );
        let proj_pc = project_unfinished_defences_for_poe2price(phoenix_clutches, &parsed_pc)
            .expect("unfinished Q0 2S gloves must project");
        assert!(
            proj_pc.contains("Quality: +20% (augmented)"),
            "missing Q20 header:\n{proj_pc}"
        );
        assert!(
            proj_pc.contains(&format!("Energy Shield: {expected_pc_es} (augmented)")),
            "missing projected ES {expected_pc_es}:\n{proj_pc}"
        );
        assert!(
            proj_pc.contains("36% increased Armour, Evasion and Energy Shield (rune)"),
            "missing 2x Greater Iron Rune line:\n{proj_pc}"
        );

        // 2. Rapture Emblem: Q0, 0S Focus, 296 ES -> projected Q20 + 1x Greater Iron Rune (~388 ES)
        //    Tasalian Focus base ES = 91; (91 + 61) * 1.95 = 296.4 -> 296 ES at Q0 0S;
        //    at Q20 + 1x Greater Iron Rune (+18%): 152 * 2.13 * 1.20 = 388.5 -> 389 ES.
        let rapture_emblem = "\
Item Class: Foci
Rarity: Rare
Rapture Emblem
Tasalian Focus
--------
Energy Shield: 296 (augmented)
--------
Item Level: 82
--------
+61 to maximum Energy Shield
95% increased Energy Shield
+1 to Level of all Minion Skills (desecrated)";
        let parsed_re = poe2_craft_solver::parse_poe2_item(rapture_emblem, &pdb)
            .expect("parse Rapture Emblem");
        let (root_re, meta_re) = poe2_craft_solver::state_from_parsed(&parsed_re);
        let expected_re_es = poe2_craft_solver::projected_es(&root_re, &meta_re, false);
        assert!(
            expected_re_es > 296 && (380..=395).contains(&expected_re_es),
            "Rapture Emblem projected ES should be ~388 (got {expected_re_es})"
        );
        let proj_re = project_unfinished_defences_for_poe2price(rapture_emblem, &parsed_re)
            .expect("unfinished Q0 0S Focus must project");
        assert!(proj_re.contains("Quality: +20% (augmented)"), "got:\n{proj_re}");
        assert!(
            proj_re.contains(&format!("Energy Shield: {expected_re_es} (augmented)")),
            "got:\n{proj_re}"
        );
        assert!(proj_re.contains("Sockets: S"), "0S Focus should add 1S:\n{proj_re}");
        assert!(
            proj_re.contains("18% increased Armour, Evasion and Energy Shield (rune)"),
            "0S Focus should project 1x Greater Iron Rune:\n{proj_re}"
        );

        // 3. Already finished Q20 1S Focus with Iron Rune -> returns None
        let finished_focus = "\
Item Class: Foci
Rarity: Rare
Finished Emblem
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 388 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
+52 to maximum Energy Shield
95% increased Energy Shield";
        let parsed_fin = poe2_craft_solver::parse_poe2_item(finished_focus, &pdb).unwrap();
        assert!(
            project_unfinished_defences_for_poe2price(finished_focus, &parsed_fin).is_none(),
            "already finished Q20 + filled Iron Rune item must return None"
        );

        // 4. Jewellery (Ring) -> returns None
        let ring = "Item Class: Rings\nRarity: Rare\nStorm Whorl\nBreach Ring\n--------\nItem Level: 82\n--------\n+30% to Fire Resistance";
        let parsed_ring = poe2_craft_solver::parse_poe2_item(ring, &pdb).unwrap();
        assert!(project_unfinished_defences_for_poe2price(ring, &parsed_ring).is_none());
    }

}
