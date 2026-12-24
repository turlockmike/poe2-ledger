//! Rare gear clipboard/tooltip parser, Trade2 `status: securable` comparable query builder,
//! `pob2-core` `whatif` upgrade evaluator, `craft_prices.json` rule matcher, and native
//! `<1ms` PoE2 1.0 local market-comp kNN rare price & Void Flux arbitrage estimator.

use crate::market::lower_with_tolerance;
use crate::pob2_bridge::{candidate_slots_for_item_class, discover_pob2_pack_1_0};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub item_class: String,
    pub rarity: String,
    pub name: String,
    pub base_type: String,
    pub item_level: Option<i32>,
    pub corrupted: bool,
    #[serde(default)]
    pub quality: i32,
    #[serde(default)]
    pub es_raw: i32,
    #[serde(default)]
    pub es_q20: i32,
    pub implicits: Vec<String>,
    pub explicits: Vec<String>,
    pub raw_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpgradeDelta {
    pub dps_pct: f64,
    pub ehp_pct: f64,
    pub summary: String,
}

fn strip_base_quality_prefix(s: &str) -> &str {
    let mut t = s.trim();
    for pref in ["Exceptional ", "Superior "] {
        if let Some(rest) = t.strip_prefix(pref) {
            t = rest.trim();
        }
    }
    t
}

/// Strip Alt+Ctrl+C roll brackets like `+132(120-139) to maximum Life` or `12(10–14)` -> `+132`,
/// preserving all non-ASCII UTF-8 characters (`—`, `–`, German umlauts, etc.) and single negative
/// parenthetical values like `10(-5)`.
fn clean_alt_roll_ranges(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut prev_was_digit = false;
    while let Some(ch) = rest.chars().next() {
        if ch == '('
            && prev_was_digit
            && let Some(close_idx) = rest.find(')')
        {
            let inner = &rest[1..close_idx];
            // Valid roll range inside `(...)`: `<num><dash><num>` where `<dash>` is `-` or `\u{2013}`/`\u{2014}`
            // and `<num>` is an optional leading `-` followed by ASCII digits (and optional decimal).
            let is_range = {
                let mut chars = inner.char_indices().peekable();
                // First number: optional '-', then >=1 digit (and optional '.')
                if chars.peek().is_some_and(|&(_, c)| c == '-') {
                    chars.next();
                }
                let mut d1 = 0usize;
                while let Some(&(_, c)) = chars.peek() {
                    if !(c.is_ascii_digit() || c == '.') {
                        break;
                    }
                    chars.next();
                    if c.is_ascii_digit() {
                        d1 += 1;
                    }
                }
                let sep_ok = chars
                    .next()
                    .is_some_and(|(_, c)| matches!(c, '-' | '\u{2013}' | '\u{2014}'));
                if chars.peek().is_some_and(|&(_, c)| c == '-') {
                    chars.next();
                }
                let mut d2 = 0usize;
                while let Some(&(_, c)) = chars.peek() {
                    if !(c.is_ascii_digit() || c == '.') {
                        break;
                    }
                    chars.next();
                    if c.is_ascii_digit() {
                        d2 += 1;
                    }
                }
                d1 > 0 && sep_ok && d2 > 0 && chars.peek().is_none()
            };
            if is_range {
                rest = &rest[close_idx + 1..];
                prev_was_digit = false;
                continue;
            }
        }
        out.push(ch);
        prev_was_digit = ch.is_ascii_digit();
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// Parse standard PoE2 `Ctrl+C` or `Alt+Ctrl+C` clipboard item text separated by `--------`.
pub fn parse_clipboard_item(raw: &str) -> Option<ClipboardItem> {
    let normalized = raw.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let sections: Vec<Vec<&str>> = normalized
        .split("--------")
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .filter(|v: &Vec<&str>| !v.is_empty())
        .collect();
    if sections.is_empty() {
        return None;
    }

    let mut item = ClipboardItem {
        raw_text: normalized.clone(),
        ..Default::default()
    };

    // Header section
    let mut name_lines = Vec::new();
    for &line in &sections[0] {
        if let Some(v) = line.strip_prefix("Item Class:") {
            item.item_class = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Rarity:") {
            item.rarity = v.trim().to_string();
        } else {
            name_lines.push(line);
        }
    }
    if name_lines.len() >= 2 {
        item.name = name_lines[0].to_string();
        item.base_type = strip_base_quality_prefix(name_lines[1]).to_string();
    } else if name_lines.len() == 1 {
        item.base_type = strip_base_quality_prefix(name_lines[0]).to_string();
    }
    if item.rarity.is_empty() {
        return None;
    }

    for sec in sections.iter().skip(1) {
        if sec.len() == 1
            && matches!(sec[0], "Corrupted" | "Sanctified" | "Mirrored" | "Unidentified")
        {
            item.corrupted = true;
            continue;
        }
        if sec.len() == 1 && matches!(sec[0], "Fractured Item" | "Split") {
            continue;
        }
        if let Some(ilvl_line) = sec.iter().find(|l| l.starts_with("Item Level:")) {
            item.item_level = ilvl_line
                .trim_start_matches("Item Level:")
                .trim()
                .parse()
                .ok();
            continue;
        }
        // Extract Quality & Energy Shield from the properties section before skipping metadata
        let is_meta = sec.iter().any(|l| {
            l.starts_with("Requirements:")
                || l.starts_with("Requires:")
                || l.starts_with("Sockets:")
                || l.starts_with("Quality:")
                || l.starts_with("Quality (")
                || l.starts_with("Physical Damage:")
                || l.starts_with("Armour:")
                || l.starts_with("Evasion Rating:")
                || l.starts_with("Energy Shield:")
                || l.starts_with("Spirit:")
                || l.starts_with("Block chance:")
                || l.starts_with("Chance to Block:")
                || l.starts_with("Critical Hit Chance:")
                || l.starts_with("Attacks per Second:")
                || l.starts_with("Grants Skill: Level ")
                || *l == "Grants Skill: Raise Shield"
                || *l == "Grants Skill: Parry"
                || l.starts_with("Radius:")
                || l.starts_with("Limited to:")
                || l.starts_with("Note:")
        });
        if is_meta {
            for &l in sec {
                if let Some(rest) = l.strip_prefix("Quality:")
                    && let Some(v) = first_int(rest)
                {
                    item.quality = v;
                } else if l.starts_with("Quality (")
                    && let Some((_, rest)) = l.split_once(':')
                    && let Some(v) = first_int(rest)
                {
                    item.quality = v;
                } else if let Some(rest) = l.strip_prefix("Energy Shield:")
                    && let Some(v) = first_int(rest)
                {
                    item.es_raw = v;
                }
            }
            continue;
        }

        let sec_has_implicit = sec.iter().any(|l| {
            l.ends_with("(implicit)")
                || (l.starts_with('{') && l.to_ascii_lowercase().contains("implicit"))
        });

        let mut pending_tag: Option<&'static str> = None;
        for &l in sec {
            if l.starts_with('{') {
                let low = l.to_ascii_lowercase();
                pending_tag = if low.contains("implicit") {
                    Some("(implicit)")
                } else if low.contains("fractured") {
                    Some("(fractured)")
                } else if low.contains("crafted") {
                    Some("(crafted)")
                } else if low.contains("desecrated") {
                    Some("(desecrated)")
                } else if low.contains("rune") {
                    Some("(rune)")
                } else if low.contains("enchant") {
                    Some("(enchant)")
                } else {
                    None
                };
                continue;
            }
            if matches!(l, "Corrupted" | "Sanctified" | "Mirrored" | "Unidentified") {
                item.corrupted = true;
                continue;
            }
            let low_l = l.to_ascii_lowercase();
            if l.starts_with("Place into ")
                || l.starts_with("Right click ")
                || l.starts_with("Radius:")
                || l.starts_with("Limited to:")
                || l == "Fractured Item"
                || low_l == "unscalable value"
                || low_l == "— unscalable value"
                || low_l == "– unscalable value"
                || low_l == "- unscalable value"
                || low_l == "(unscalable value)"
            {
                continue;
            }
            let cleaned = clean_alt_roll_ranges(l);
            let is_imp = sec_has_implicit
                || cleaned.ends_with("(implicit)")
                || pending_tag == Some("(implicit)");
            if is_imp {
                item.implicits
                    .push(cleaned.trim_end_matches("(implicit)").trim().to_string());
            } else {
                let mut line_out = cleaned;
                if let Some(tag) = pending_tag
                    && !line_out.to_ascii_lowercase().contains(tag)
                {
                    line_out.push(' ');
                    line_out.push_str(tag);
                }
                item.explicits.push(line_out);
            }
        }
    }
    if item.es_raw > 0 {
        item.es_q20 = if item.quality >= 20 {
            item.es_raw
        } else {
            ((item.es_raw as f64) * 1.20 / (1.0 + (item.quality as f64) / 100.0)).round() as i32
        };
    }
    Some(item)
}

/// Build a Trade2 `status: securable` comparable search for a rare or unique item.
pub fn build_rare_trade_query(item: &ClipboardItem, tolerance_pct: i32, in_person: bool) -> serde_json::Value {
    let status = if in_person { "available" } else { "securable" };
    let is_unique = item.rarity.eq_ignore_ascii_case("Unique");
    let mut query = json!({
        "status": { "option": status },
    });
    if is_unique && !item.name.is_empty() {
        query["name"] = json!(item.name);
        query["type"] = json!(item.base_type);
    } else if !item.base_type.is_empty() {
        query["type"] = json!(item.base_type);
    }
    let mut misc_filters = serde_json::Map::new();
    misc_filters.insert(
        "corrupted".into(),
        json!({ "option": if item.corrupted { "true" } else { "false" } }),
    );
    if let Some(ilvl) = item.item_level {
        let min_ilvl = lower_with_tolerance(ilvl, tolerance_pct.min(5));
        misc_filters.insert("ilvl".into(), json!({ "min": min_ilvl }));
    }
    let mut filters = serde_json::Map::new();
    if !is_unique {
        filters.insert(
            "type_filters".into(),
            json!({
                "filters": {
                    "rarity": { "option": "nonunique" }
                }
            }),
        );
    }
    filters.insert("misc_filters".into(), json!({ "filters": misc_filters }));
    query["filters"] = serde_json::Value::Object(filters);
    json!({ "query": query, "sort": { "price": "asc" } })
}

/// Evaluate an item's DPS & EHP delta against a PoB2 build via the local `pob2 whatif` CLI (`pob2-core`).
pub fn evaluate_pob2_upgrade(
    pob2_exe: &Path,
    build_xml: &Path,
    item_text: &str,
) -> anyhow::Result<UpgradeDelta> {
    let parsed = parse_clipboard_item(item_text)
        .ok_or_else(|| anyhow::anyhow!("unrecognized PoE2 item text"))?;
    let slot = candidate_slots_for_item_class(&parsed.item_class)
        .first()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("unsupported item class: {}", parsed.item_class))?;

    let tmp_item = std::env::temp_dir().join(format!(
        "poe2-ledger-whatif-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp_item, item_text)?;

    let mut cmd = Command::new(pob2_exe);
    cmd.arg("whatif");
    if let Some(pack) = discover_pob2_pack_1_0(pob2_exe) {
        cmd.arg("--pack").arg(pack);
    }
    cmd.arg(build_xml)
        .args(["--slot", slot, "--item"])
        .arg(&tmp_item)
        .arg("--json");
    let output = cmd.output();
    let _ = std::fs::remove_file(&tmp_item);
    let output = output?;

    if !output.status.success() {
        anyhow::bail!(
            "pob2 whatif exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let pct = v.get("pct").unwrap_or(&serde_json::Value::Null);
    let dps_pct = crate::pob2_bridge::extract_dps_pct(pct, "FullDPS");
    let ehp_pct = pct
        .get("TotalEHP")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.0);
    Ok(UpgradeDelta {
        dps_pct,
        ehp_pct,
        summary: format!("{dps_pct:+.1}% DPS | {ehp_pct:+.1}% EHP"),
    })
}

/// Parsed numeric features of a PoE2 clipboard item for instant local price/flip matching.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemFeatures {
    pub slot: String,
    pub es_raw: i32,
    pub quality: i32,
    pub es_q20: i32,
    pub life: i32,
    pub mana: i32,
    pub ele_res: i32,
    pub chaos_res: i32,
    pub tot_res: i32,
    /// Minimum explicit single-element resistance roll (0 if none exist).
    pub min_single_ele_res: i32,
    pub move_speed: i32,
    pub spirit: i32,
    pub spell_lvl: i32,
    pub minion_lvl: i32,
    pub global_def: i32,
    pub cast_speed: i32,
    pub more_spell: i32,
    pub rarity_find: i32,
    #[serde(default)]
    pub minion_ring_score: i32,
    #[serde(default)]
    pub charm_slots: i32,
    #[serde(default)]
    pub flat_atk_dmg: i32,
    #[serde(default)]
    pub bow_dmg: i32,
    #[serde(default)]
    pub proj_speed: i32,
    #[serde(default)]
    pub atk_speed: i32,
    #[serde(default)]
    pub crit_score: i32,
    #[serde(default)]
    pub proj_lvl: i32,
    pub mod_count: i32,
    pub has_crafted: bool,
    /// Explicit (non-implicit) Chaos Resistance; Void Flux requires 0 explicit Chaos Res
    /// (Amethyst Rings with implicit Chaos Res remain eligible).
    #[serde(default)]
    pub explicit_chaos_res: i32,
    /// True if the item carries a PoE2 1.0 Forgemarked / Forgemark modifier.
    #[serde(default)]
    pub is_forgemarked: bool,
    /// Explicit single-element resistance rolls `(element, pct, is_fractured)` eligible for Void Flux (excludes implicits/runes/enchants/desecrated/crafted).
    #[serde(default)]
    pub single_ele_rolls: Vec<(String, i32, bool)>,
}

impl ItemFeatures {
    /// Short one-line stat summary displayed on the HUD price card.
    pub fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if self.es_q20 > 0 {
            parts.push(format!("ES20 {}", self.es_q20));
        }
        if self.life > 0 {
            parts.push(format!("Life {}", self.life));
        }
        if self.spirit > 0 {
            parts.push(format!("Sp {}", self.spirit));
        }
        if self.minion_lvl > 0 {
            parts.push(format!("+{} Minion", self.minion_lvl));
        }
        if self.spell_lvl > 0 {
            parts.push(format!("+{} Spell", self.spell_lvl));
        }
        if self.global_def > 0 {
            parts.push(format!("{}% GDef", self.global_def));
        }
        if self.move_speed > 0 {
            parts.push(format!("{}% MS", self.move_speed));
        }
        if self.tot_res > 0 {
            if self.chaos_res > 0 {
                parts.push(format!("Res {} (Ch {})", self.tot_res, self.chaos_res));
            } else {
                parts.push(format!("Ele {} (Ch 0)", self.ele_res));
            }
        }
        if self.mod_count > 0 {
            parts.push(format!("{} mods", self.mod_count));
        }
        if self.has_crafted {
            parts.push("Crafted".into());
        }
        if self.is_forgemarked {
            parts.push("Forgemarked".into());
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CraftPriceRule {
    pub id: String,
    pub slot: String,
    #[serde(default)]
    pub rarity: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub base_contains: Option<String>,
    #[serde(default)]
    pub ilvl_min: Option<i32>,
    #[serde(default)]
    pub mod_count_min: Option<i32>,
    #[serde(default)]
    pub mod_count_max: Option<i32>,
    #[serde(default)]
    pub es_q20_min: Option<i32>,
    #[serde(default)]
    pub life_min: Option<i32>,
    #[serde(default)]
    pub ele_res_min: Option<i32>,
    #[serde(default)]
    pub chaos_res_min: Option<i32>,
    #[serde(default)]
    pub chaos_res_max: Option<i32>,
    #[serde(default)]
    pub tot_res_min: Option<i32>,
    #[serde(default)]
    pub min_single_ele_res: Option<i32>,
    #[serde(default)]
    pub ms_min: Option<i32>,
    #[serde(default)]
    pub ms_max: Option<i32>,
    #[serde(default)]
    pub spirit_min: Option<i32>,
    #[serde(default)]
    pub spell_lvl_min: Option<i32>,
    #[serde(default)]
    pub minion_lvl_min: Option<i32>,
    #[serde(default)]
    pub global_def_min: Option<i32>,
    #[serde(default)]
    pub global_def_max: Option<i32>,
    #[serde(default)]
    pub cast_speed_min: Option<i32>,
    #[serde(default)]
    pub more_spell_min: Option<i32>,
    #[serde(default)]
    pub allow_crafted: Option<bool>,
    pub headline: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CraftPriceBook {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub ex_per_div: f64,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub rules: Vec<CraftPriceRule>,
}

impl CraftPriceBook {
    pub fn load_from_path(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftPriceMatch {
    pub rule_id: String,
    pub kind: String,
    pub headline: String,
    pub detail: String,
    pub features: ItemFeatures,
}

/// Compact exported live Trade2 comp listing loaded from a local `market_comps.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketCompListing {
    pub slot: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub ilvl: i32,
    pub price_ex: f64,
    #[serde(default)]
    pub es_q20: i32,
    #[serde(default)]
    pub life: i32,
    #[serde(default)]
    pub mana: i32,
    #[serde(default)]
    pub ele_res: i32,
    #[serde(default)]
    pub chaos_res: i32,
    #[serde(default)]
    pub spirit: i32,
    #[serde(default)]
    pub move_speed: i32,
    #[serde(default)]
    pub minion_lvl: i32,
    #[serde(default)]
    pub spell_lvl: i32,
    #[serde(default)]
    pub global_def: i32,
    #[serde(default)]
    pub cast_speed: i32,
    #[serde(default)]
    pub more_spell: i32,
    #[serde(default)]
    pub rarity_find: i32,
    #[serde(default)]
    pub minion_ring_score: i32,
    #[serde(default)]
    pub charm_slots: i32,
    #[serde(default)]
    pub flat_atk_dmg: i32,
    #[serde(default)]
    pub bow_dmg: i32,
    #[serde(default)]
    pub proj_speed: i32,
    #[serde(default)]
    pub atk_speed: i32,
    #[serde(default)]
    pub crit_score: i32,
    #[serde(default)]
    pub proj_lvl: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketCompBook {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub ex_per_div: f64,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub flux_prices_ex: std::collections::HashMap<String, f64>,
    #[serde(default)]
    pub listings: Vec<MarketCompListing>,
}

impl MarketCompBook {
    pub fn load_from_path(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        let book: Self = serde_json::from_str(&raw).ok()?;
        if book.listings.is_empty() {
            return None;
        }
        Some(book)
    }

    pub fn ex_per_chaos(&self) -> f64 {
        if self.ex_per_div > 0.0 && self.chaos_per_div > 0.0 {
            self.ex_per_div / self.chaos_per_div
        } else {
            5.75
        }
    }

    pub fn ex_per_div(&self) -> f64 {
        if self.ex_per_div > 0.0 {
            self.ex_per_div
        } else {
            124.0
        }
    }
}

fn first_signed_int(s: &str) -> Option<i32> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let neg = i > 0 && bytes[i - 1] == b'-';
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let v: i32 = s[start..i].parse().ok()?;
    Some(if neg { -v } else { v })
}

fn first_int(s: &str) -> Option<i32> {
    first_signed_int(s).map(|v| v.abs())
}

fn range_midpoint_int(s: &str) -> Option<i32> {
    let mut nums: Vec<i32> = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && nums.len() < 2 {
        while i < bytes.len() && !bytes[i].is_ascii_digit() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > start
            && let Ok(v) = s[start..i].parse::<i32>()
        {
            nums.push(v);
        }
    }
    match nums.as_slice() {
        [a, b, ..] => Some((a + b) / 2),
        [a] => Some(*a),
        _ => None,
    }
}

fn strip_mod_tags(line: &str) -> &str {
    let mut s = line.trim();
    loop {
        let before = s;
        for tag in [
            "(desecrated)",
            "(crafted)",
            "(fractured)",
            "(implicit)",
            "(enchant)",
            "(rune)",
        ] {
            if let Some(trimmed) = s.strip_suffix(tag) {
                s = trimmed.trim();
            }
        }
        if s == before {
            break;
        }
    }
    s
}

fn has_word(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || nb.len() > hb.len() {
        return false;
    }
    let mut idx = 0;
    while let Some(pos) = haystack[idx..].find(needle) {
        let start = idx + pos;
        let end = start + nb.len();
        let left_ok = start == 0 || !hb[start - 1].is_ascii_alphanumeric();
        let right_ok = end == hb.len() || !hb[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        idx = start + 1;
    }
    false
}

pub fn normalize_slot(item_class: &str, base_type: &str) -> String {
    let ic = item_class.to_ascii_lowercase();
    let bt = base_type.to_ascii_lowercase();
    // Explicit item_class first
    if !ic.is_empty() {
        if has_word(&ic, "belt") || has_word(&ic, "belts") {
            return "Belt".into();
        }
        if has_word(&ic, "ring") || has_word(&ic, "rings") {
            return "Ring".into();
        }
        if has_word(&ic, "amulet") || has_word(&ic, "amulets") {
            return "Amulet".into();
        }
        if has_word(&ic, "foci") || has_word(&ic, "focus") || has_word(&ic, "focuses") {
            return "Focus".into();
        }
        if has_word(&ic, "sceptre") || has_word(&ic, "sceptres") {
            return "Sceptre".into();
        }
        if has_word(&ic, "quiver") || has_word(&ic, "quivers") {
            return "Quiver".into();
        }
        if has_word(&ic, "helmet") || has_word(&ic, "helmets") {
            return "Helmet".into();
        }
        if has_word(&ic, "boots") || has_word(&ic, "boot") {
            return "Boots".into();
        }
        if has_word(&ic, "gloves") || has_word(&ic, "glove") {
            return "Gloves".into();
        }
        if ic.contains("body armour") {
            return "Body Armour".into();
        }
    }
    // Word-boundary base_type fallback (Belt/Sceptre/Ring/Amulet/Focus BEFORE Body "plate"!)
    if has_word(&bt, "belt") || has_word(&bt, "sash") {
        "Belt".into()
    } else if has_word(&bt, "sceptre") {
        "Sceptre".into()
    } else if has_word(&bt, "quiver") {
        "Quiver".into()
    } else if has_word(&bt, "amulet") {
        "Amulet".into()
    } else if has_word(&bt, "ring") {
        "Ring".into()
    } else if has_word(&bt, "focus") {
        "Focus".into()
    } else if has_word(&bt, "sandals")
        || has_word(&bt, "greaves")
        || has_word(&bt, "boots")
        || has_word(&bt, "slippers")
        || has_word(&bt, "shoes")
    {
        "Boots".into()
    } else if has_word(&bt, "gloves")
        || has_word(&bt, "cuffs")
        || has_word(&bt, "wraps")
        || has_word(&bt, "gauntlets")
        || has_word(&bt, "mitts")
        || has_word(&bt, "bracers")
    {
        "Gloves".into()
    } else if has_word(&bt, "tiara")
        || has_word(&bt, "circlet")
        || has_word(&bt, "crown")
        || has_word(&bt, "hood")
        || has_word(&bt, "helm")
        || has_word(&bt, "mask")
    {
        "Helmet".into()
    } else if has_word(&bt, "robe")
        || has_word(&bt, "raiment")
        || has_word(&bt, "regalia")
        || has_word(&bt, "vestments")
        || has_word(&bt, "coat")
        || has_word(&bt, "plate")
        || has_word(&bt, "garb")
        || has_word(&bt, "mantle")
    {
        "Body Armour".into()
    } else {
        item_class.to_string()
    }
}

fn slot_to_market_key(slot: &str) -> &'static str {
    match slot {
        "Ring" => "ring",
        "Amulet" => "amulet",
        "Belt" => "belt",
        "Boots" => "boots",
        "Focus" => "focus",
        "Body Armour" => "body",
        "Helmet" => "helmet",
        "Gloves" => "gloves",
        "Sceptre" => "sceptre",
        "Quiver" => "quiver",
        _ => "other",
    }
}

/// Parse numeric crafting/pricing features from a copied PoE2 item.
pub fn parse_item_features(item: &ClipboardItem) -> ItemFeatures {
    let explicit_affix_count = item
        .explicits
        .iter()
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            let trimmed = low.trim_start();
            !low.contains("(rune)")
                && !low.contains("(enchant)")
                && !trimmed.starts_with("bonded:")
        })
        .count() as i32;
    let mut f = ItemFeatures {
        slot: normalize_slot(&item.item_class, &item.base_type),
        es_raw: item.es_raw,
        quality: item.quality,
        es_q20: item.es_q20,
        mod_count: explicit_affix_count,
        ..Default::default()
    };

    let mut single_eles: Vec<i32> = Vec::new();
    let mut parse_line = |raw_line: &str, is_explicit: bool| {
        let low_raw = raw_line.to_ascii_lowercase();
        let is_fractured = low_raw.contains("(fractured)");
        let is_rune = low_raw.contains("(rune)") || low_raw.trim_start().starts_with("bonded:");
        let is_enchant = low_raw.contains("(enchant)");
        let is_desecrated = low_raw.contains("(desecrated)");
        let is_crafted = low_raw.contains("(crafted)");
        if low_raw.contains("forgemark") {
            f.is_forgemarked = true;
        }
        // Socketed runes / Bonded rune lines / enchants should not distort rare kNN pricing features.
        if is_rune || is_enchant {
            return;
        }
        let s = strip_mod_tags(raw_line);
        let sl = s.to_ascii_lowercase();
        let signed_prefix = s.starts_with('+') || s.starts_with('-');
        let Some(v) = first_signed_int(s) else {
            return;
        };
        let is_minion_line = sl.contains("minion");
        if sl.contains("charm slot") {
            f.charm_slots = f.charm_slots.max(v);
        } else if is_minion_line {
            if sl.contains("to level of all minion skills") {
                f.minion_lvl += v;
            } else if sl.contains("minions have") && sl.contains("increased attack and cast speed") {
                f.minion_ring_score += v * 3;
            } else if sl.contains("minions have") && sl.contains("increased critical hit chance") {
                f.minion_ring_score += v / 2;
            } else if (sl.contains("minions deal") && sl.contains("increased damage"))
                || (sl.contains("minions have")
                    && (sl.contains("increased maximum life")
                        || sl.contains("increased critical damage bonus")
                        || sl.contains("to all elemental resistances")))
            {
                f.minion_ring_score += v;
            }
        } else if sl.ends_with("to maximum life") && signed_prefix {
            f.life += v;
        } else if sl.ends_with("to maximum mana") && signed_prefix {
            f.mana += v;
        } else if sl.contains("to all elemental resistances") && signed_prefix {
            f.ele_res += 3 * v;
        } else if signed_prefix
            && (sl.contains("to fire and cold resistances")
                || sl.contains("to fire and lightning resistances")
                || sl.contains("to cold and lightning resistances"))
        {
            f.ele_res += 2 * v;
        } else if signed_prefix
            && (sl.contains("to fire and chaos resistances")
                || sl.contains("to cold and chaos resistances")
                || sl.contains("to lightning and chaos resistances"))
        {
            f.ele_res += v;
            f.chaos_res += v;
            if is_explicit {
                f.explicit_chaos_res += v;
            }
        } else if signed_prefix
            && (sl.ends_with("to fire resistance")
                || sl.ends_with("to cold resistance")
                || sl.ends_with("to lightning resistance"))
        {
            f.ele_res += v;
            if is_explicit && v > 0 && !(is_desecrated || is_crafted) {
                let elem = if sl.ends_with("to fire resistance") {
                    "Fire"
                } else if sl.ends_with("to cold resistance") {
                    "Cold"
                } else {
                    "Lightning"
                };
                f.single_ele_rolls.push((elem.to_string(), v, is_fractured));
                if !is_fractured {
                    single_eles.push(v);
                }
            }
        } else if signed_prefix && sl.ends_with("to chaos resistance") {
            f.chaos_res += v;
            if is_explicit {
                f.explicit_chaos_res += v;
            }
        } else if sl.contains("increased movement speed") {
            f.move_speed += v;
        } else if sl.ends_with("to spirit") && signed_prefix {
            f.spirit += v;
        } else if sl.contains("to level of all spell skills") {
            f.spell_lvl += v;
        } else if sl.contains("to level of all projectile skills") {
            f.proj_lvl += v;
        } else if sl.contains("increased damage with bow") {
            f.bow_dmg += v;
        } else if sl.contains("increased projectile speed") || sl.contains("increased arrow speed") {
            f.proj_speed += v;
        } else if sl.contains("increased attack speed") && !sl.contains("companion") {
            f.atk_speed += v;
        } else if sl.contains("adds ")
            && sl.contains("damage to attacks")
            && (sl.contains("physical")
                || sl.contains("fire")
                || sl.contains("cold")
                || sl.contains("lightning")
                || sl.contains("chaos"))
        {
            f.flat_atk_dmg += range_midpoint_int(s).unwrap_or(v);
        } else if !sl.contains("against you")
            && (sl.contains("critical damage bonus")
                || sl.contains("critical strike multiplier")
                || sl.contains("critical hit chance")
                || sl.contains("critical strike chance"))
        {
            f.crit_score += v;
        } else if sl.contains("increased global armour, evasion and energy shield")
            || sl.contains("increased global defences")
        {
            f.global_def += v;
        } else if sl.contains("increased cast speed") {
            f.cast_speed += v;
        } else if sl.contains("more spell damage") {
            f.more_spell += v;
        } else if sl.contains("increased rarity of items found") {
            f.rarity_find += v;
        }
    };

    for l in &item.implicits {
        parse_line(l, false);
    }
    for l in &item.explicits {
        if l.to_ascii_lowercase().contains("(crafted)") {
            f.has_crafted = true;
        }
        parse_line(l, true);
    }

    // Seed Sceptre property header `Spirit: N (augmented)` when present in raw text
    if f.slot == "Sceptre" {
        for raw_line in item.raw_text.lines() {
            if let Some(rest) = raw_line.trim().strip_prefix("Spirit:")
                && let Some(sp) = first_int(rest)
            {
                f.spirit = f.spirit.max(sp);
                break;
            }
        }
    }

    f.tot_res = f.ele_res + f.chaos_res;
    f.min_single_ele_res = single_eles.into_iter().min().unwrap_or(0);
    f
}

/// Evaluate a copied PoE2 item against local `craft_prices.json` rules in <1 ms.
pub fn evaluate_craft_price(
    item: &ClipboardItem,
    book: &CraftPriceBook,
) -> Option<CraftPriceMatch> {
    evaluate_craft_rules(item, &book.rules)
}

fn evaluate_craft_rules(
    item: &ClipboardItem,
    rules: &[CraftPriceRule],
) -> Option<CraftPriceMatch> {
    if item.corrupted {
        return None;
    }
    let f = parse_item_features(item);
    let ilvl = item.item_level.unwrap_or(0);
    let base_lc = item.base_type.to_ascii_lowercase();

    for rule in rules {
        if !rule.slot.eq_ignore_ascii_case(&f.slot) {
            continue;
        }
        if let Some(ref r) = rule.rarity
            && !r.eq_ignore_ascii_case(&item.rarity)
        {
            continue;
        }
        if let Some(ref bc) = rule.base_contains
            && !base_lc.contains(&bc.to_ascii_lowercase())
        {
            continue;
        }
        if rule.ilvl_min.is_some_and(|m| ilvl < m) { continue; }
        if rule.mod_count_min.is_some_and(|m| f.mod_count < m) { continue; }
        if rule.mod_count_max.is_some_and(|m| f.mod_count > m) { continue; }
        if rule.es_q20_min.is_some_and(|m| f.es_q20 < m) { continue; }
        if rule.life_min.is_some_and(|m| f.life < m) { continue; }
        if rule.ele_res_min.is_some_and(|m| f.ele_res < m) { continue; }
        if rule.chaos_res_min.is_some_and(|m| f.chaos_res < m) { continue; }
        if rule.chaos_res_max.is_some_and(|m| f.chaos_res > m) { continue; }
        if rule.tot_res_min.is_some_and(|m| f.tot_res < m) { continue; }
        if rule.min_single_ele_res.is_some_and(|m| f.min_single_ele_res < m) { continue; }
        if rule.ms_min.is_some_and(|m| f.move_speed < m) { continue; }
        if rule.ms_max.is_some_and(|m| f.move_speed > m) { continue; }
        if rule.spirit_min.is_some_and(|m| f.spirit < m) { continue; }
        if rule.spell_lvl_min.is_some_and(|m| f.spell_lvl < m) { continue; }
        if rule.minion_lvl_min.is_some_and(|m| f.minion_lvl < m) { continue; }
        if rule.global_def_min.is_some_and(|m| f.global_def < m) { continue; }
        if rule.global_def_max.is_some_and(|m| f.global_def > m) { continue; }
        if rule.cast_speed_min.is_some_and(|m| f.cast_speed < m) { continue; }
        if rule.more_spell_min.is_some_and(|m| f.more_spell < m) { continue; }
        if rule.allow_crafted == Some(false) && f.has_crafted { continue; }

        let stat_sum = f.summary_line();
        let detail = if rule.detail.is_empty() {
            stat_sum
        } else if stat_sum.is_empty() {
            rule.detail.clone()
        } else {
            format!("{}  |  {}", stat_sum, rule.detail)
        };
        return Some(CraftPriceMatch {
            rule_id: rule.id.clone(),
            kind: rule.kind.clone(),
            headline: rule.headline.clone(),
            detail,
            features: f,
        });
    }
    None
}

fn comp_distance(slot: &str, base_lc: &str, ilvl: i32, f: &ItemFeatures, c: &MarketCompListing) -> f64 {
    let mut sq = 0.0;
    let mut wsum = 0.0;
    let mut add = |a: i32, b: i32, scale: f64, wt: f64| {
        let d = (a as f64 - b as f64) / scale;
        sq += wt * d * d;
        wsum += wt;
    };
    match slot {
        "helmet" => {
            add(f.minion_lvl, c.minion_lvl, 1.0, 5.0);
            // Scraped helmet comps in market_comps.json may have es_q20 == 0; skip ES distance when missing
            if !(f.es_q20 > 0 && c.es_q20 == 0) {
                add(f.es_q20, c.es_q20, 80.0, 2.5);
            }
            add(f.ele_res, c.ele_res, 35.0, 1.4);
            add(f.chaos_res, c.chaos_res, 18.0, 2.0);
            add(f.life, c.life, 70.0, 1.0);
            add(ilvl, c.ilvl, 5.0, 0.4);
        }
        "boots" => {
            add(f.move_speed, c.move_speed, 5.0, 3.8);
            add(f.es_q20, c.es_q20, 60.0, 2.6);
            add(f.ele_res, c.ele_res, 35.0, 1.5);
            add(f.chaos_res, c.chaos_res, 18.0, 2.1);
            add(f.life, c.life, 60.0, 1.0);
            add(ilvl, c.ilvl, 5.0, 0.4);
        }
        "gloves" => {
            add(f.es_q20, c.es_q20, 55.0, 2.8);
            add(f.ele_res, c.ele_res, 35.0, 1.8);
            add(f.chaos_res, c.chaos_res, 18.0, 2.2);
            add(f.life, c.life, 60.0, 1.5);
            add(f.mana, c.mana, 60.0, 0.5);
        }
        "body" => {
            add(f.es_q20, c.es_q20, 85.0, 4.5);
            add(f.spirit, c.spirit, 20.0, 3.2);
            add(f.ele_res, c.ele_res, 40.0, 1.5);
            add(f.chaos_res, c.chaos_res, 20.0, 2.0);
            add(f.life, c.life, 80.0, 1.0);
        }
        "focus" => {
            add(f.es_q20, c.es_q20, 70.0, 3.0);
            add(f.spell_lvl, c.spell_lvl, 1.0, 4.5);
            add(f.cast_speed, c.cast_speed, 12.0, 2.0);
            add(f.more_spell, c.more_spell, 15.0, 2.2);
            add(f.ele_res, c.ele_res, 35.0, 1.4);
            add(f.chaos_res, c.chaos_res, 18.0, 1.8);
            add(f.mana, c.mana, 60.0, 0.5);
        }
        "belt" => {
            add(f.charm_slots, c.charm_slots, 1.0, 4.2);
            add(f.life, c.life, 60.0, 2.2);
            add(f.ele_res, c.ele_res, 35.0, 2.2);
            add(f.chaos_res, c.chaos_res, 18.0, 2.8);
            add(f.mana, c.mana, 60.0, 0.6);
        }
        "amulet" => {
            add(f.minion_lvl, c.minion_lvl, 1.0, 5.5);
            add(f.spell_lvl, c.spell_lvl, 1.0, 5.5);
            add(f.spirit, c.spirit, 20.0, 3.8);
            add(f.global_def, c.global_def, 15.0, 2.8);
            add(f.ele_res, c.ele_res, 35.0, 1.4);
            add(f.chaos_res, c.chaos_res, 18.0, 2.0);
            add(f.life, c.life, 60.0, 1.4);
            add(f.mana, c.mana, 60.0, 0.6);
        }
        "sceptre" => {
            add(f.minion_lvl, c.minion_lvl, 1.0, 5.5);
            add(f.spirit, c.spirit, 25.0, 4.2);
            add(f.minion_ring_score, c.minion_ring_score, 30.0, 2.2);
            add(f.ele_res, c.ele_res, 35.0, 0.8);
            add(ilvl, c.ilvl, 5.0, 0.5);
        }
        "quiver" => {
            add(f.proj_lvl, c.proj_lvl, 1.0, 4.5);
            add(f.flat_atk_dmg, c.flat_atk_dmg, 25.0, 3.2);
            add(f.bow_dmg, c.bow_dmg, 20.0, 3.0);
            add(f.proj_speed, c.proj_speed, 18.0, 2.5);
            add(f.atk_speed, c.atk_speed, 6.0, 2.8);
            add(f.crit_score, c.crit_score, 20.0, 2.6);
            add(f.life, c.life, 60.0, 1.2);
            add(ilvl, c.ilvl, 5.0, 0.5);
        }
        _ => {
            add(f.ele_res, c.ele_res, 35.0, 2.2);
            add(f.chaos_res, c.chaos_res, 18.0, 2.8);
            add(f.life, c.life, 65.0, 2.0);
            add(f.cast_speed, c.cast_speed, 10.0, 1.8);
            add(f.mana, c.mana, 60.0, 0.8);
            add(f.rarity_find, c.rarity_find, 20.0, 1.2);
            add(f.minion_ring_score, c.minion_ring_score, 25.0, 2.8);
        }
    }
    let cb = c.base_type.to_ascii_lowercase();
    if !base_lc.is_empty() && !cb.is_empty() && !base_lc.contains(&cb) && !cb.contains(base_lc) {
        let special_ring = slot == "ring"
            && ((base_lc.contains("unset ring") != cb.contains("unset ring"))
                || (base_lc.contains("breach ring") != cb.contains("breach ring")));
        sq += if special_ring { 0.85 } else { 0.35 };
    }
    (sq / wsum.max(1.0)).sqrt()
}

fn passes_void_flux_quality_gate(slot: &str, f: &ItemFeatures) -> bool {
    match slot {
        "body" => f.es_q20 >= 420 || f.life >= 130 || f.spirit >= 40,
        "helmet" => f.es_q20 >= 280 || f.minion_lvl >= 2 || f.life >= 120,
        "boots" => f.move_speed >= 30,
        "belt" => f.charm_slots >= 2 || f.life >= 110,
        "focus" => f.es_q20 >= 300 || f.spell_lvl >= 1 || f.minion_lvl >= 1,
        "gloves" => f.es_q20 >= 180 || f.life >= 90,
        "amulet" => {
            f.minion_lvl >= 2
                || f.spell_lvl >= 2
                || f.spirit >= 35
                || f.life >= 100
                || f.global_def >= 15
        }
        "ring" => {
            f.life >= 80
                || f.mana >= 100
                || f.minion_ring_score >= 30
                || f.rarity_find >= 20
                || f.cast_speed >= 12
                || f.ele_res >= 70
        }
        _ => f.life >= 90 || f.es_q20 >= 250,
    }
}

fn predict_ex_from_pool(
    slot: &str,
    base_lc: &str,
    ilvl: i32,
    f: &ItemFeatures,
    corrupted: bool,
    pool: &[&MarketCompListing],
) -> Option<(f64, f64, f64, f64)> {
    if pool.len() < 3 {
        return None;
    }
    let mut scored: Vec<(f64, &MarketCompListing)> = pool
        .iter()
        .map(|c| (comp_distance(slot, base_lc, ilvl, f, c), *c))
        .collect();
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    let k = scored.len().min(9);
    let top = &scored[..k];
    let top_n = top.len().min(5);
    let mean_dist = top[..top_n].iter().map(|(d, _)| *d).sum::<f64>() / (top_n as f64);
    let sigma = (top[0].0 * 1.4 + 0.25).max(0.35);
    let weights: Vec<f64> = top
        .iter()
        .map(|(d, _)| (-0.5 * (d / sigma).powi(2)).exp() + 1e-4)
        .collect();
    let w_tot: f64 = weights.iter().sum();
    let log_mean: f64 = top
        .iter()
        .zip(&weights)
        .map(|((_, c), &w)| w * c.price_ex.max(1.0).ln())
        .sum::<f64>()
        / w_tot;

    let mut pairs: Vec<(f64, f64)> = top
        .iter()
        .zip(&weights)
        .map(|((_, c), &w)| (c.price_ex, w))
        .collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let wquant = |q: f64| -> f64 {
        let mut acc = 0.0;
        for &(px, wt) in &pairs {
            acc += wt;
            if acc >= q * w_tot {
                return px;
            }
        }
        pairs.last().map(|p| p.0).unwrap_or(0.0)
    };
    let mult = if corrupted { 0.85 } else { 1.0 };
    let p25 = wquant(0.25) * mult;
    let p50 = wquant(0.50) * mult;
    let p75 = wquant(0.75) * mult;
    let pred = (0.60 * p50 + 0.40 * log_mean.exp()) * mult;
    Some((pred, p25, p75, mean_dist))
}

fn fmt_price_short(ex: f64, ex_per_div: f64, ex_per_chaos: f64) -> String {
    let div = ex / ex_per_div;
    if div >= 0.50 {
        format!("{div:.2}d")
    } else {
        let c = ex / ex_per_chaos;
        if c >= 1.0 {
            format!("{c:.0}c")
        } else {
            format!("{ex:.0}ex")
        }
    }
}

/// Instant `<1ms` local kNN rare price & Void Flux arbitrage estimator backed by `market_comps.json`.
pub fn evaluate_market_comp_price(
    item: &ClipboardItem,
    book: &MarketCompBook,
) -> Option<CraftPriceMatch> {
    if !item.rarity.eq_ignore_ascii_case("Rare") && !item.rarity.eq_ignore_ascii_case("Magic") {
        return None;
    }
    let f = parse_item_features(item);
    let slot_key = slot_to_market_key(&f.slot);
    if slot_key == "other" {
        return None;
    }
    let full_pool: Vec<&MarketCompListing> = book
        .listings
        .iter()
        .filter(|c| c.slot == slot_key && c.price_ex > 0.0)
        .collect();
    if full_pool.len() < 4 {
        return None;
    }
    let rarity_pool: Vec<&MarketCompListing> = full_pool
        .iter()
        .copied()
        .filter(|c| c.rarity.eq_ignore_ascii_case(&item.rarity))
        .collect();
    let is_magic = item.rarity.eq_ignore_ascii_case("Magic");
    let pool: &[&MarketCompListing] = if is_magic {
        // Strict Magic vs Rare separation: never fall back to Rare comps for Magic bases.
        if rarity_pool.len() >= 3 {
            &rarity_pool[..]
        } else {
            return None;
        }
    } else if rarity_pool.len() >= 3 {
        &rarity_pool[..]
    } else {
        &full_pool[..]
    };

    let ilvl = item.item_level.unwrap_or(80);
    let base_lc = item.base_type.to_ascii_lowercase();
    let (pred_ex, p25_ex, p75_ex, mean_dist) =
        predict_ex_from_pool(slot_key, &base_lc, ilvl, &f, item.corrupted, pool)?;
    let epd = book.ex_per_div();
    let epc = book.ex_per_chaos();

    // Check Void Flux arbitrage (uncorrupted, Rare, 0 explicit Chaos Res — Amethyst Rings remain
    // eligible — minimum slot base quality, in-distribution comps, and >=1 unfractured explicit
    // Ele Res >=31% [T3+]). Uses exact PoE2 1.0 same-tier Ele->Chaos midpoints.
    let mut flux_note: Option<String> = None;
    if !item.corrupted
        && !is_magic
        && f.explicit_chaos_res == 0
        && mean_dist < 1.15
        && passes_void_flux_quality_gate(slot_key, &f)
    {
        let unfrac: Vec<&(String, i32, bool)> =
            f.single_ele_rolls.iter().filter(|r| !r.2).collect();
        if unfrac.iter().any(|r| r.1 >= 31) {
            let mut sum_after = 0.0;
            let mut cnt = 0usize;
            for &(_, pct, _) in &unfrac {
                let est_chaos = match *pct {
                    p if p >= 41 => 25,
                    p if p >= 36 => 21,
                    p if p >= 31 => 17,
                    p if p >= 26 => 13,
                    p if p >= 21 => 9,
                    _ => 6,
                };
                let mut flipped = f.clone();
                flipped.ele_res = (flipped.ele_res - *pct).max(0);
                flipped.chaos_res += est_chaos;
                flipped.explicit_chaos_res = est_chaos;
                flipped.tot_res = flipped.ele_res + flipped.chaos_res;
                if let Some((after_ex, _, _, _)) =
                    predict_ex_from_pool(slot_key, &base_lc, ilvl, &flipped, false, pool)
                {
                    sum_after += after_ex;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                let avg_after = sum_after / (cnt as f64);
                let void_ex = book.flux_prices_ex.get("Void Flux").copied().unwrap_or(17.3);
                let net_ex = avg_after - pred_ex - void_ex;
                if avg_after >= void_ex * 2.5 && net_ex >= (void_ex * 1.5).max(20.0) {
                    flux_note = Some(format!(
                        "Void Flux +{:.1}c (+{:.2}d)",
                        net_ex / epc,
                        net_ex / epd
                    ));
                }
            }
        }
    }

    let med_str = fmt_price_short(pred_ex, epd, epc);
    let lo_str = fmt_price_short(p25_ex, epd, epc);
    let hi_str = fmt_price_short(p75_ex, epd, epc);
    let headline = match flux_note {
        Some(ref fl) => format!("FLIP: {med_str} -> {fl}"),
        None => format!("EST: ~{med_str} ({lo_str}–{hi_str}) · n={}", pool.len()),
    };
    let stat_sum = f.summary_line();
    let detail = if stat_sum.is_empty() {
        format!("Local 1.0 comps ({})", book.league)
    } else {
        format!("{stat_sum}  |  Local 1.0 comps")
    };

    Some(CraftPriceMatch {
        rule_id: format!("market_knn_{slot_key}"),
        kind: if flux_note.is_some() { "flip" } else { "est" }.to_string(),
        headline,
        detail,
        features: f,
    })
}

fn fmt_div_or_chaos(div: f64, chaos_per_div: f64) -> String {
    if div >= 0.50 {
        format!("{div:.2}d")
    } else {
        let c = div * chaos_per_div;
        if c >= 1.0 {
            format!("{c:.0}c")
        } else {
            format!("{c:.1}c")
        }
    }
}

/// Evaluate a Rare or Magic PoE2 item using the 20-slot Monotonic Quantile GBDT bank
/// (`eval_trees_1_0.bin`, `POE2TR02`).
///
/// Returns `None` when the item is not Rare/Magic, cannot be parsed, or the item's slot
/// is not loaded in `bank`, allowing callers to seamlessly fall back to kNN market comps.
pub fn evaluate_gbdt_rare_price(
    raw_text: &str,
    item: &ClipboardItem,
    bank: &poe2_craft_solver::GbdtBank,
    poe2db: Option<&poe2_craft_solver::Poe2Db>,
    chaos_per_div: f64,
) -> Option<CraftPriceMatch> {
    if !item.rarity.eq_ignore_ascii_case("Rare") && !item.rarity.eq_ignore_ascii_case("Magic") {
        return None;
    }
    let empty_db;
    let db_ref = match poe2db {
        Some(db) => db,
        None => {
            empty_db = poe2_craft_solver::Poe2Db::empty();
            &empty_db
        }
    };
    let parsed = poe2_craft_solver::parse_poe2_item(raw_text, db_ref).ok()?;
    let (state, meta) = poe2_craft_solver::state_from_parsed(&parsed);
    let x = poe2_craft_solver::build_feature_vec(&state, &meta);
    let (raw_p30, raw_p50) = bank.predict(meta.slot_id as usize, &x)?;

    let corrupted = item.corrupted || meta.corrupted;
    let mult = if corrupted { 0.85 } else { 1.0 };
    let p30_d = raw_p30 * mult;
    let p50_d = raw_p50 * mult;

    let cpd = if chaos_per_div > 0.0 && chaos_per_div.is_finite() {
        chaos_per_div
    } else {
        20.0
    };
    let p50_c = p50_d * cpd;
    let is_vendor = p50_c < poe2_craft_solver::DEFAULT_VENDOR_MIN_CHAOS;

    let slot_short = poe2_craft_solver::slot_key_to_short(&parsed.slot_key);
    let (kind, headline) = if is_vendor {
        ("vendor".to_string(), "Vendor for Gold (< 2c)".to_string())
    } else {
        let p50_str = fmt_div_or_chaos(p50_d, cpd);
        let p30_str = fmt_div_or_chaos(p30_d, cpd);
        let corr_tag = if corrupted { " · Corrupted" } else { "" };
        (
            "est".to_string(),
            format!("EST: ~{p50_str} (floor {p30_str}) · GBDT{corr_tag}"),
        )
    };

    let drivers = bank.explain_one(meta.slot_id as usize, &x, 3);
    let driver_summary = if drivers.is_empty() {
        format!("GBDT 1.0 ({})", parsed.slot_key)
    } else {
        let formatted: Vec<String> = drivers
            .iter()
            .map(|attr| {
                let d = attr.delta_d * mult;
                let sign = if d >= 0.0 { "+" } else { "-" };
                let mag = d.abs();
                let delta_str = if mag >= 0.50 {
                    format!("{sign}{mag:.2}d")
                } else {
                    format!("{sign}{:.0}c", (mag * cpd).max(1.0))
                };
                format!("{} ({delta_str})", attr.label)
            })
            .collect();
        format!("Drivers: {}", formatted.join(", "))
    };

    let f = parse_item_features(item);
    let stat_sum = f.summary_line();
    let detail = if stat_sum.is_empty() {
        driver_summary
    } else {
        format!("{stat_sum}  |  {driver_summary}")
    };

    Some(CraftPriceMatch {
        rule_id: format!("gbdt_{slot_short}"),
        kind,
        headline,
        detail,
        features: f,
    })
}

/// Unified Rare/Magic item price evaluator:
/// 1. Explicit `craft_prices.json` rules (`evaluate_craft_price`)
/// 2. 20-slot Monotonic Quantile GBDT (`evaluate_gbdt_rare_price`, when `bank` is provided and slot loaded)
/// 3. Local `market_comps.json` kNN fallback (`evaluate_market_comp_price`)
pub fn evaluate_rare_price_unified(
    raw_text: &str,
    item: &ClipboardItem,
    rules: &[CraftPriceRule],
    comps: Option<&MarketCompBook>,
    bank: Option<&poe2_craft_solver::GbdtBank>,
    poe2db: Option<&poe2_craft_solver::Poe2Db>,
    chaos_per_div: f64,
) -> Option<CraftPriceMatch> {
    if let Some(m) = evaluate_craft_rules(item, rules) {
        return Some(m);
    }
    if let Some(b) = bank
        && let Some(m) = evaluate_gbdt_rare_price(raw_text, item, b, poe2db, chaos_per_div)
    {
        return Some(m);
    }
    comps.and_then(|c| evaluate_market_comp_price(item, c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_book() -> CraftPriceBook {
        serde_json::from_value(json!({
            "schema_version": 1,
            "league": "Conquerors of Wraeclast",
            "ex_per_div": 115.7,
            "chaos_per_div": 20.9,
            "rules": [
                {
                    "id": "ring_sell_105", "slot": "Ring", "rarity": "Rare", "kind": "sell",
                    "life_min": 100, "tot_res_min": 105, "chaos_res_min": 16,
                    "headline": "LIST: 3.8-4.5d", "detail": "Comp 4.0d"
                },
                {
                    "id": "ring_voidflux", "slot": "Ring", "rarity": "Rare", "kind": "flip",
                    "life_min": 100, "ele_res_min": 100, "chaos_res_max": 0, "min_single_ele_res": 31,
                    "headline": "FLIP: Void Flux -> 2.0-3.0d", "detail": "0 RNG"
                },
                {
                    "id": "foc_400es", "slot": "Focus", "rarity": "Rare", "kind": "sell",
                    "es_q20_min": 400, "tot_res_min": 30,
                    "headline": "LIST: 13-15c @ 0%Q!", "detail": "No Scraps"
                },
                {
                    "id": "boots_hyst_6m", "slot": "Boots", "rarity": "Rare", "kind": "flip",
                    "ms_max": 0, "life_min": 125, "es_q20_min": 200, "tot_res_min": 70, "mod_count_min": 6, "allow_crafted": false,
                    "headline": "FLIP: Hysteria -> 2.6-4.0d!", "detail": "6-mod safe"
                },
                {
                    "id": "amu_p3_flip", "slot": "Amulet", "rarity": "Rare", "kind": "flip",
                    "spell_lvl_min": 3, "spirit_min": 35, "global_def_max": 0, "mod_count_min": 6,
                    "headline": "FLIP: Perf Enh -> 30-55d!", "detail": "67% safe"
                }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn focus_0q_projects_to_20q_and_matches() {
        let raw = "Item Class: Foci\nRarity: Rare\nVortex Spire\nTasalian Focus\n--------\nEnergy Shield: 337 (augmented)\n--------\nItem Level: 80\n--------\n+74 to maximum Energy Shield\n70% increased Energy Shield (crafted)\n32% increased Energy Shield (desecrated)\n+37% to Lightning Resistance\n";
        let item = parse_clipboard_item(raw).expect("parse focus");
        assert_eq!(item.es_raw, 337);
        assert_eq!(item.quality, 0);
        assert_eq!(item.es_q20, 404);
        let m = evaluate_craft_price(&item, &sample_book()).expect("match focus");
        assert_eq!(m.rule_id, "foc_400es");
    }

    #[test]
    fn ring_voidflux_rejects_low_single_ele_res_and_accepts_clean_t2() {
        let bad = "Item Class: Rings\nRarity: Rare\nBad Band\nPrismatic Ring\n--------\nItem Level: 82\n--------\n+9% to all Elemental Resistances (implicit)\n--------\n+111 to maximum Life\n+45% to Fire Resistance\n+6% to Lightning Resistance\n+33% to Cold Resistance\n";
        let item_bad = parse_clipboard_item(bad).unwrap();
        assert!(evaluate_craft_price(&item_bad, &sample_book()).is_none());

        let good = "Item Class: Rings\nRarity: Rare\nClean Band\nSapphire Ring\n--------\nItem Level: 80\n--------\n+27% to Cold Resistance (implicit)\n--------\n+136 to maximum Life\n+40% to Cold Resistance\n+37% to Lightning Resistance\n44% increased Mana Regeneration Rate\n";
        let item_good = parse_clipboard_item(good).unwrap();
        let m = evaluate_craft_price(&item_good, &sample_book()).expect("match void flux");
        assert_eq!(m.rule_id, "ring_voidflux");
        assert_eq!(m.features.min_single_ele_res, 37);
    }

    #[test]
    fn boots_6mod_hysteria_and_amulet_p3_match() {
        let boot = "Item Class: Boots\nRarity: Rare\nSoul Tread\nSekhema Sandals\n--------\nEnergy Shield: 202 (augmented)\n--------\nItem Level: 81\n--------\n96% increased Energy Shield\n+143 to maximum Life\n+20 to maximum Energy Shield\n+40% to Cold Resistance\n+33% to Fire Resistance\n+208 to Stun Threshold\n";
        let b_item = parse_clipboard_item(boot).unwrap();
        let bm = evaluate_craft_price(&b_item, &sample_book()).expect("match hysteria boot");
        assert_eq!(bm.rule_id, "boots_hyst_6m");
        assert_eq!(bm.features.es_q20, 242);

        let crafted_boot = boot.replace("96% increased Energy Shield", "96% increased Energy Shield (crafted)");
        let cb_item = parse_clipboard_item(&crafted_boot).unwrap();
        assert!(parse_item_features(&cb_item).has_crafted);
        assert!(evaluate_craft_price(&cb_item, &sample_book()).is_none());

        let amu = "Item Class: Amulets\nRarity: Rare\nFate Collar\nSolar Amulet\n--------\nItem Level: 80\n--------\n+14 to Spirit (implicit)\n--------\n+40 to Spirit\n+20 to Accuracy Rating\n+80 to maximum Mana\n+3 to Level of all Spell Skills\n+17% to Fire Resistance\n22% of Damage taken Recouped as Life\n";
        let a_item = parse_clipboard_item(amu).unwrap();
        let am = evaluate_craft_price(&a_item, &sample_book()).expect("match p3 amulet");
        assert_eq!(am.rule_id, "amu_p3_flip");
        assert_eq!(am.features.spirit, 54);
    }

    #[test]
    fn ring_dual_chaos_desecrated_stacks_into_105_sell_tier() {
        let ring = "Item Class: Rings\nRarity: Rare\nMiracle Band\nPrismatic Ring\n--------\nItem Level: 80\n--------\n+9% to all Elemental Resistances (implicit)\n--------\n+120 to maximum Life\n+39% to Fire Resistance\n+18% to Chaos Resistance (crafted)\n+15% to Lightning and Chaos Resistances (desecrated)\n";
        let r_item = parse_clipboard_item(ring).unwrap();
        let m = evaluate_craft_price(&r_item, &sample_book()).expect("match 105+ ring");
        assert_eq!(m.rule_id, "ring_sell_105");
        assert_eq!(m.features.tot_res, 114);
        assert_eq!(m.features.chaos_res, 33);
    }

    #[test]
    fn alt_copy_bom_minion_lvl_slot_boundaries_and_market_knn() {
        // 1. UTF-8 BOM + Alt-copy headers + roll ranges + Plate Belt word-boundary classification
        let alt = "\u{FEFF}Item Class: Belts\nRarity: Rare\nPandemonium Clasp\nPlate Belt\n--------\nItem Level: 78\n--------\n{ Implicit Modifier — Armour }\n+120(100-140) to Armour\n--------\n{ Prefix Modifier \"Virile\" (Tier: 3) }\n+132(120-139) to maximum Life\n{ Fractured Suffix Modifier \"of the Lightning\" (Tier: 1) }\n+42(41-45)% to Lightning Resistance\n{ Crafted Suffix Modifier \"of Expulsion\" (Tier: 3) }\n+16(16-19)% to Chaos Resistance\n";
        let it = parse_clipboard_item(alt).expect("parse alt belt with BOM");
        let f = parse_item_features(&it);
        assert_eq!(f.slot, "Belt");
        assert_eq!(f.life, 132);
        assert_eq!(f.ele_res, 42);
        assert_eq!(f.chaos_res, 16);
        assert!(f.has_crafted);
        assert_eq!(f.single_ele_rolls, vec![("Lightning".to_string(), 42, true)]);
        assert_eq!(normalize_slot("", "Plate Belt"), "Belt");
        assert_eq!(normalize_slot("", "Offering Sceptre"), "Sceptre");

        // 2. MarketCompBook kNN estimate + Void Flux detection
        let mut book = MarketCompBook {
            schema_version: 1,
            league: "Conquerors of Wraeclast".into(),
            ex_per_div: 120.0,
            chaos_per_div: 20.0,
            flux_prices_ex: [("Void Flux".into(), 18.0)].into_iter().collect(),
            listings: Vec::new(),
        };
        for i in 0..5 {
            book.listings.push(MarketCompListing {
                slot: "ring".into(),
                rarity: "Rare".into(),
                base_type: "Prismatic Ring".into(),
                ilvl: 80,
                price_ex: 60.0 + (i as f64) * 5.0,
                life: 120,
                ele_res: 105,
                chaos_res: 0,
                ..Default::default()
            });
            book.listings.push(MarketCompListing {
                slot: "ring".into(),
                rarity: "Rare".into(),
                base_type: "Prismatic Ring".into(),
                ilvl: 80,
                price_ex: 240.0 + (i as f64) * 10.0,
                life: 120,
                ele_res: 65,
                chaos_res: 20,
                ..Default::default()
            });
        }
        let ring_raw = "Item Class: Rings\nRarity: Rare\nTest Band\nPrismatic Ring\n--------\nItem Level: 80\n--------\n+120 to maximum Life\n+42% to Fire Resistance\n+40% to Cold Resistance\n";
        let ring = parse_clipboard_item(ring_raw).unwrap();
        let est = evaluate_market_comp_price(&ring, &book).expect("knn ring estimate");
        assert_eq!(est.kind, "flip");
        assert!(est.headline.contains("Void Flux"), "expected Void Flux flip callout, got {}", est.headline);

        // Fractured resist + corrupted item must NOT recommend Void Flux
        let corr_ring = parse_clipboard_item(&format!("{ring_raw}--------\nCorrupted\n")).unwrap();
        let est_c = evaluate_market_comp_price(&corr_ring, &book).expect("corrupted ring estimate");
        assert_eq!(est_c.kind, "est");
        assert!(!est_c.headline.contains("Void Flux"));

        // 3. UTF-8 preservation + en-dash ranges + negative parens + Minion resist guard + Rune mod_count guard
        assert_eq!(
            clean_alt_roll_ranges("Adds 12(10–14) to 28(25-30) Feuerschaden — Größe 10(-5)"),
            "Adds 12 to 28 Feuerschaden — Größe 10(-5)"
        );
        let minion_helm_raw = "Item Class: Helmets\nRarity: Rare\nRunic Crown\nAncestral Tiara\n--------\nEnergy Shield: 350 (augmented)\n--------\nItem Level: 81\n--------\n+24% to Cold Resistance (rune)\n+24% to Fire Resistance (rune)\n--------\n+2 to Level of all Minion Skills\nMinions have +30% to Fire Resistance\n+60 to maximum Energy Shield\n100% increased Energy Shield\n";
        let mh = parse_clipboard_item(minion_helm_raw).unwrap();
        let mhf = parse_item_features(&mh);
        assert_eq!(mhf.minion_lvl, 2);
        assert_eq!(mhf.mod_count, 4, "runes must not inflate explicit mod_count");
        assert!(mhf.single_ele_rolls.is_empty(), "minion & rune resists must not be Flux-eligible");
        // Helmet kNN with es_q20 == 0 comps must still rank +2 Minion comps above +0 Minion comps
        let mut hbook = MarketCompBook {
            schema_version: 1,
            league: "Conquerors of Wraeclast".into(),
            ex_per_div: 120.0,
            chaos_per_div: 20.0,
            flux_prices_ex: [("Void Flux".into(), 18.0)].into_iter().collect(),
            listings: Vec::new(),
        };
        for _ in 0..4 {
            hbook.listings.push(MarketCompListing {
                slot: "helmet".into(),
                rarity: "Rare".into(),
                base_type: "Ancestral Tiara".into(),
                ilvl: 81,
                price_ex: 240.0,
                es_q20: 0,
                minion_lvl: 2,
                ele_res: 40,
                ..Default::default()
            });
            hbook.listings.push(MarketCompListing {
                slot: "helmet".into(),
                rarity: "Rare".into(),
                base_type: "Ancestral Tiara".into(),
                ilvl: 81,
                price_ex: 24.0,
                es_q20: 0,
                minion_lvl: 0,
                ele_res: 40,
                ..Default::default()
            });
        }
        let hest = evaluate_market_comp_price(&mh, &hbook).expect("helmet knn");
        assert!(hest.headline.contains("1.") || hest.headline.contains("2."), "expected ~2d minion helm price, got {}", hest.headline);
    }

    #[test]
    fn test_bonded_forgemark_and_amethyst_void_flux() {
        // 1. Bonded rune lines must not inflate mod_count or pollute Life/Mana features;
        //    Forgemark line must set is_forgemarked.
        let helm_raw = "Item Class: Helmets\nRarity: Rare\nSpirit Visage\nSorcerous Tiara\n--------\nEnergy Shield: 350\n--------\nItem Level: 78\n--------\n+18% to Fire Resistance (rune)\nBonded: +20 to maximum Life\nBonded: +20 to maximum Mana\n--------\n+68 to maximum Energy Shield\n112% increased Energy Shield\n+31% to Fire Resistance\nForgemarked\n";
        let it = parse_clipboard_item(helm_raw).unwrap();
        let f = parse_item_features(&it);
        assert_eq!(f.mod_count, 4, "Bonded rune lines must not inflate mod_count");
        assert_eq!(f.life, 0, "Bonded rune life must not pollute rare life feature");
        assert_eq!(f.mana, 0, "Bonded rune mana must not pollute rare mana feature");
        assert!(f.is_forgemarked, "Forgemarked flag must be detected");
        assert!(f.summary_line().contains("Forgemarked"));

        // 2. Amethyst Ring (implicit Chaos Res, 0 explicit Chaos Res) MUST remain Void Flux eligible!
        let amy_raw = "Item Class: Rings\nRarity: Rare\nChaos Band\nAmethyst Ring\n--------\nItem Level: 80\n--------\n+11% to Chaos Resistance (implicit)\n--------\n+120 to maximum Life\n+42% to Fire Resistance\n+40% to Cold Resistance\n";
        let amy = parse_clipboard_item(amy_raw).unwrap();
        let af = parse_item_features(&amy);
        assert_eq!(af.chaos_res, 11);
        assert_eq!(af.explicit_chaos_res, 0);
        assert_eq!(af.single_ele_rolls.len(), 2);

        let mut book = MarketCompBook {
            schema_version: 1,
            league: "Conquerors of Wraeclast".into(),
            ex_per_div: 150.0,
            chaos_per_div: 25.0,
            flux_prices_ex: [("Void Flux".into(), 20.0)].into_iter().collect(),
            listings: Vec::new(),
        };
        for i in 0..5 {
            book.listings.push(MarketCompListing {
                slot: "ring".into(),
                rarity: "Rare".into(),
                base_type: "Amethyst Ring".into(),
                ilvl: 80,
                price_ex: 50.0 + (i as f64) * 5.0,
                life: 120,
                ele_res: 82,
                chaos_res: 11,
                ..Default::default()
            });
            book.listings.push(MarketCompListing {
                slot: "ring".into(),
                rarity: "Rare".into(),
                base_type: "Amethyst Ring".into(),
                ilvl: 80,
                price_ex: 260.0 + (i as f64) * 10.0,
                life: 120,
                ele_res: 40,
                chaos_res: 36,
                ..Default::default()
            });
        }
        let est = evaluate_market_comp_price(&amy, &book).expect("amethyst ring knn");
        assert_eq!(est.kind, "flip");
        assert!(est.headline.contains("Void Flux"), "Amethyst ring with implicit Chaos Res should recommend Void Flux, got {}", est.headline);
    }

    #[test]
    fn test_minion_ring_magic_separation_and_void_flux_quality_gate() {
        // 1. Minion Ring affixes populate minion_ring_score without polluting player resists/life
        let ring_raw = "Item Class: Rings\nRarity: Rare\nBrood Grip\nUnset Ring\n--------\nItem Level: 80\n--------\nGrants 1 additional Skill Slot (implicit)\n--------\n17% increased Rarity of Items found\nMinions have 22% increased maximum Life\nMinions deal 27% increased Damage\nMinions have +15% to all Elemental Resistances\n";
        let it = parse_clipboard_item(ring_raw).unwrap();
        let f = parse_item_features(&it);
        assert_eq!(f.ele_res, 0);
        assert_eq!(f.life, 0);
        assert_eq!(f.minion_ring_score, 22 + 27 + 15);

        // 2. Magic items must NOT silently fall back to Rare comps when <3 Magic comps exist
        let mut qbook = MarketCompBook {
            schema_version: 1,
            league: "Conquerors of Wraeclast".into(),
            ex_per_div: 180.0,
            chaos_per_div: 30.0,
            flux_prices_ex: [("Void Flux".into(), 25.0)].into_iter().collect(),
            listings: Vec::new(),
        };
        for _ in 0..5 {
            qbook.listings.push(MarketCompListing {
                slot: "quiver".into(),
                rarity: "Rare".into(),
                base_type: "Primed Quiver".into(),
                ilvl: 84,
                price_ex: 1200.0,
                ..Default::default()
            });
        }
        let magic_quiv = parse_clipboard_item(
            "Item Class: Quivers\nRarity: Magic\nPrimed Quiver\n--------\nItem Level: 84\n--------\n7% increased Attack Speed (implicit)\n--------\nAdds 9 to 15 Physical Damage to Attacks\n",
        )
        .unwrap();
        assert!(evaluate_market_comp_price(&magic_quiv, &qbook).is_none());

        // 3. Void Flux quality gate blocks vendor-tier 246 ES body & 1-charm trash belt
        let vendor_body = parse_clipboard_item(
            "Item Class: Body Armours\nRarity: Rare\nSpirit Hide\nFlowing Raiment\n--------\nEnergy Shield: 205\n--------\nItem Level: 83\n--------\n+52 to maximum Energy Shield\n+80 to maximum Life\n+32% to Fire Resistance\n+39% to Cold Resistance\n",
        )
        .unwrap();
        assert!(!passes_void_flux_quality_gate("body", &parse_item_features(&vendor_body)));

        let belt2 = parse_clipboard_item(
            "Item Class: Belts\nRarity: Rare\nFate Lock\nDouble Belt\n--------\nItem Level: 70\n--------\nHas 2 Charm Slots (implicit)\n--------\n+158 to maximum Life\n+35% to Fire Resistance\n",
        )
        .unwrap();
        let bf2 = parse_item_features(&belt2);
        assert_eq!(bf2.charm_slots, 2);
        assert!(passes_void_flux_quality_gate("belt", &bf2));
    }

    #[test]
    fn gbdt_and_unified_rare_pricing_cover_drivers_corruption_vendor_and_fallback() {
        use poe2_craft_solver::gbdt::{GbdtBank, MAX_SLOTS, N_FEATURES, SingleGbdt, SlotGbdt, TreeNode};

        // Synthetic GBDT bank with ONLY slot 0 (Boots) loaded:
        // Movement Speed (feature 6) > 25 adds +1.5 to log1p(div), else baseline (~0.03d -> < 2c at 20 c/d).
        let make_tree = |baseline: f64| SingleGbdt {
            baseline,
            tree_offsets: vec![0],
            nodes: vec![
                TreeNode {
                    is_leaf: 0,
                    feat: 6,
                    left: 1,
                    right: 2,
                    val_or_thr: 25.0,
                },
                TreeNode {
                    is_leaf: 1,
                    feat: 0,
                    left: 0,
                    right: 0,
                    val_or_thr: 0.0,
                },
                TreeNode {
                    is_leaf: 1,
                    feat: 0,
                    left: 0,
                    right: 0,
                    val_or_thr: 1.5,
                },
            ],
            compact_nodes: Vec::new(),
        };
        let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
        let fnames: Vec<String> = poe2_craft_solver::FEATURE_NAMES
            .iter()
            .map(|s| s.to_string())
            .collect();
        slots[0] = Some(SlotGbdt {
            n_features: N_FEATURES,
            feature_names: fnames,
            q25: make_tree(0.02),
            q50: make_tree(0.03),
            knn: None,
        });
        let bank = GbdtBank {
            slots,
            n_features: N_FEATURES,
        };

        // 1. High-MS Boots -> GBDT predicts ~3.62d with Movement Speed driver
        let fast_boots_raw = "Item Class: Boots\nRarity: Rare\nWind Stride\nSekhema Sandals\n--------\nEnergy Shield: 220 (augmented)\n--------\nItem Level: 82\n--------\n35% increased Movement Speed\n+60 to maximum Energy Shield\n+35% to Fire Resistance\n";
        let fast_boots = parse_clipboard_item(fast_boots_raw).unwrap();
        let m_fast = evaluate_gbdt_rare_price(fast_boots_raw, &fast_boots, &bank, None, 20.0)
            .expect("gbdt boots prediction");
        assert_eq!(m_fast.rule_id, "gbdt_boots");
        assert_eq!(m_fast.kind, "est");
        assert!(m_fast.headline.contains("3.62d"), "got {}", m_fast.headline);
        assert!(m_fast.headline.contains("GBDT"), "got {}", m_fast.headline);
        assert!(m_fast.detail.contains("Movement Speed"), "got {}", m_fast.detail);

        // 2. Corrupted Boots -> 0.85x multiplier applied (~3.08d)
        let corr_boots_raw = format!("{fast_boots_raw}--------\nCorrupted\n");
        let corr_boots = parse_clipboard_item(&corr_boots_raw).unwrap();
        let m_corr = evaluate_gbdt_rare_price(&corr_boots_raw, &corr_boots, &bank, None, 20.0)
            .expect("corrupted gbdt boots prediction");
        assert!(m_corr.headline.contains("3.08d"), "got {}", m_corr.headline);
        assert!(m_corr.headline.contains("Corrupted"), "got {}", m_corr.headline);

        // 3. Low-value Boots (< 2c) -> "Vendor for Gold (< 2c)"
        let slow_boots_raw = "Item Class: Boots\nRarity: Rare\nBrick Tread\nSekhema Sandals\n--------\nEnergy Shield: 120\n--------\nItem Level: 75\n--------\n+12 to maximum Life\n+10% to Fire Resistance\n";
        let slow_boots = parse_clipboard_item(slow_boots_raw).unwrap();
        let m_vendor = evaluate_gbdt_rare_price(slow_boots_raw, &slow_boots, &bank, None, 20.0)
            .expect("vendor boots prediction");
        assert_eq!(m_vendor.kind, "vendor");
        assert_eq!(m_vendor.headline, "Vendor for Gold (< 2c)");

        // 4. Unloaded slot (Ring, slot 5) -> GBDT returns None so unified falls back to kNN comps
        let ring_raw = "Item Class: Rings\nRarity: Rare\nTest Band\nPrismatic Ring\n--------\nItem Level: 80\n--------\n+120 to maximum Life\n+42% to Fire Resistance\n+40% to Cold Resistance\n";
        let ring = parse_clipboard_item(ring_raw).unwrap();
        assert!(evaluate_gbdt_rare_price(ring_raw, &ring, &bank, None, 20.0).is_none());

        let mut comps = MarketCompBook {
            schema_version: 1,
            league: "Conquerors of Wraeclast".into(),
            ex_per_div: 120.0,
            chaos_per_div: 20.0,
            flux_prices_ex: [("Void Flux".into(), 18.0)].into_iter().collect(),
            listings: Vec::new(),
        };
        for i in 0..5 {
            comps.listings.push(MarketCompListing {
                slot: "ring".into(),
                rarity: "Rare".into(),
                base_type: "Prismatic Ring".into(),
                ilvl: 80,
                price_ex: 120.0 + (i as f64) * 5.0,
                life: 120,
                ele_res: 82,
                chaos_res: 0,
                ..Default::default()
            });
        }
        let unified_ring = evaluate_rare_price_unified(
            ring_raw,
            &ring,
            &[],
            Some(&comps),
            Some(&bank),
            None,
            20.0,
        )
        .expect("unified kNN fallback for unloaded ring slot");
        assert_eq!(unified_ring.rule_id, "market_knn_ring");

        // 5. Rules take priority over GBDT in evaluate_rare_price_unified
        let rule = CraftPriceRule {
            id: "boots_custom".into(),
            slot: "Boots".into(),
            rarity: Some("Rare".into()),
            kind: "sell".into(),
            ms_min: Some(35),
            headline: "LIST: 5d".into(),
            detail: "Rule wins".into(),
            ..Default::default()
        };
        let unified_rule = evaluate_rare_price_unified(
            fast_boots_raw,
            &fast_boots,
            &[rule],
            Some(&comps),
            Some(&bank),
            None,
            20.0,
        )
        .expect("rule should win over GBDT");
        assert_eq!(unified_rule.rule_id, "boots_custom");
    }

    #[test]
    fn parses_sanctified_grants_skill_catalyst_quality_and_exceptional_base() {
        let raw = "\
Item Class: Boots
Rarity: Rare
Rift Pace
Exceptional Totemic Greaves
--------
Quality (Defence Modifiers): +50% (augmented)
Armour: 987 (augmented)
--------
Requires: Level 61, 78 Str
--------
Sockets: S S
--------
Item Level: 81
--------
Grants Skill: Level 18 Decompose
--------
{ Prefix Modifier \"Cheetah's\" (Tier: 2) — Speed }
30% increased Movement Speed
{ Fractured Suffix Modifier \"of Blood\" (Tier: 1) }
Grants Skill: Decompose — Unscalable Value
--------
Sanctified
--------
Fractured Item
";
        let item = parse_clipboard_item(raw).expect("parse Rift Pace");
        assert_eq!(item.base_type, "Totemic Greaves");
        assert_eq!(item.quality, 50);
        assert!(item.corrupted, "Sanctified must set corrupted=true");
        assert!(
            item.explicits.iter().any(|m| m.contains("30% increased Movement Speed")),
            "must preserve explicit mods after Grants Skill section: {:?}",
            item.explicits
        );
        assert!(
            item.explicits.iter().any(|m| m.contains("Grants Skill: Decompose")),
            "must preserve explicit Grants Skill: Decompose mod: {:?}",
            item.explicits
        );
        assert!(
            !item.explicits.iter().any(|m| m == "Fractured Item" || m == "Sanctified"),
            "must not leak footer tags into explicits: {:?}",
            item.explicits
        );

        let jewel_raw = "\
Item Class: Jewels
Rarity: Rare
Echoes of Time
Superior Time-Lost Sapphire
--------
Radius: Medium
Limited to: 1
--------
Item Level: 82
--------
Small Passive Skills in Radius also grant 3% increased maximum Energy Shield
--------
Mirrored
";
        let jw = parse_clipboard_item(jewel_raw).expect("parse Time-Lost Jewel");
        assert_eq!(jw.base_type, "Time-Lost Sapphire");
        assert!(jw.corrupted, "Mirrored must set corrupted=true");
        assert_eq!(jw.explicits.len(), 1, "Radius:/Limited to: must be skipped: {:?}", jw.explicits);
    }

    #[test]
    fn rare_trade_query_schema_sceptre_quiver_distance_and_focus_void_flux_gate() {
        // 1. build_rare_trade_query sets rarity=nonunique in type_filters and places ilvl in misc_filters
        let raw_boot = "Item Class: Boots\nRarity: Rare\nWind Tread\nSekhema Sandals\n--------\nItem Level: 82\n--------\n35% increased Movement Speed\n";
        let boot = parse_clipboard_item(raw_boot).unwrap();
        let q = build_rare_trade_query(&boot, 5, false);
        assert_eq!(
            q["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "nonunique"
        );
        assert!(
            q["query"]["filters"]["type_filters"]["filters"]["ilvl"].is_null(),
            "ilvl must NOT be inside type_filters.filters"
        );
        assert!(
            q["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"]
                .as_i64()
                .is_some_and(|v| v > 0),
            "ilvl.min must live under misc_filters.filters"
        );
        assert_eq!(
            q["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "false"
        );

        // 2. Sceptre comp_distance matches minion_lvl + spirit (NOT Ring fallback)
        let scep_raw = "Item Class: Sceptres\nRarity: Rare\nBone Baton\nRattling Sceptre\n--------\nSpirit: 185 (augmented)\n--------\nItem Level: 80\n--------\n+4 to Level of all Minion Skills\nMinions deal 40% increased Damage\n";
        let scep = parse_clipboard_item(scep_raw).unwrap();
        let sf = parse_item_features(&scep);
        assert_eq!(sf.slot, "Sceptre");
        assert_eq!(sf.minion_lvl, 4);
        assert_eq!(sf.spirit, 185);
        let good_scep = MarketCompListing {
            slot: "sceptre".into(),
            base_type: "Rattling Sceptre".into(),
            ilvl: 80,
            minion_lvl: 4,
            spirit: 180,
            minion_ring_score: 40,
            price_ex: 1200.0,
            ..Default::default()
        };
        let junk_scep = MarketCompListing {
            slot: "sceptre".into(),
            base_type: "Rattling Sceptre".into(),
            ilvl: 80,
            minion_lvl: 0,
            spirit: 100,
            price_ex: 10.0,
            ..Default::default()
        };
        assert!(
            comp_distance("sceptre", "rattling sceptre", 80, &sf, &good_scep)
                < comp_distance("sceptre", "rattling sceptre", 80, &sf, &junk_scep) * 0.25,
            "Sceptre distance must strongly prefer matching +4 Minion & 180 Spirit over junk"
        );

        // 3. Quiver comp_distance matches flat_atk_dmg / bow_dmg / proj_speed / atk_speed / crit / proj_lvl
        let qv_raw = "Item Class: Quivers\nRarity: Rare\nGale Spine\nVisceral Quiver\n--------\nItem Level: 82\n--------\n25% increased Critical Hit Chance for Attacks (implicit)\n--------\n+1 to Level of all Projectile Skills\nAdds 18 to 32 Physical Damage to Attacks\n38% increased Damage with Bow Skills\n34% increased Projectile Speed\n12% increased Attack Speed\n30% increased Critical Damage Bonus\n";
        let qv = parse_clipboard_item(qv_raw).unwrap();
        let qf = parse_item_features(&qv);
        assert_eq!(qf.proj_lvl, 1);
        assert_eq!(qf.flat_atk_dmg, 25);
        assert_eq!(qf.bow_dmg, 38);
        assert_eq!(qf.proj_speed, 34);
        assert_eq!(qf.atk_speed, 12);
        assert!(qf.crit_score >= 55);
        let good_qv = MarketCompListing {
            slot: "quiver".into(),
            base_type: "Visceral Quiver".into(),
            ilvl: 82,
            proj_lvl: 1,
            flat_atk_dmg: 24,
            bow_dmg: 36,
            proj_speed: 32,
            atk_speed: 11,
            crit_score: 52,
            price_ex: 1800.0,
            ..Default::default()
        };
        let junk_qv = MarketCompListing {
            slot: "quiver".into(),
            base_type: "Visceral Quiver".into(),
            ilvl: 82,
            life: 60,
            price_ex: 10.0,
            ..Default::default()
        };
        assert!(
            comp_distance("quiver", "visceral quiver", 82, &qf, &good_qv)
                < comp_distance("quiver", "visceral quiver", 82, &qf, &junk_qv) * 0.25,
            "Quiver distance must strongly match DPS/skill/crit affixes"
        );

        // 4. Focus Void Flux quality gate accepts +1 Spell Skills (PoE2 1.0 max on Focus)
        let foc_raw = "Item Class: Foci\nRarity: Rare\nSpell Ward\nSacred Focus\n--------\nEnergy Shield: 220\n--------\nItem Level: 80\n--------\n+1 to Level of all Spell Skills\n+40% to Fire Resistance\n";
        let foc = parse_clipboard_item(foc_raw).unwrap();
        let ff = parse_item_features(&foc);
        assert_eq!(ff.spell_lvl, 1);
        assert!(
            passes_void_flux_quality_gate("focus", &ff),
            "Focus with +1 Spell Skills must pass Void Flux quality gate"
        );
    }
}
