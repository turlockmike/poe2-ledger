//! Headless, 100% deterministic PoE2 1.0 Craft Brief (`CraftBrief`) generator (`pcb brief`).
//!
//! Combines deterministic `poe2-craft-solver` item state + legal moves + blocked categories,
//! disk-cached live Trade2 comps (As-Is AND optional top deterministic Rare Essence/Alloy
//! post-craft outcome), and plain-file Invariant #9 In-Context Memory (`trades.jsonl`,
//! `craft_lessons.json`, `morning_craft_playbook.json`) into a crisp ~35–60 line brief
//! ready for terminal review or AI crafting chat.
//!
//! Zero GBDT guesswork, zero UI/OS coupling, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::history::hash_item_text;
use crate::live_comps::{
    LiveCompQueryInput, LiveCompsResult, build_live_comp_search_query, fetch_live_comps,
    format_price_label,
};
use crate::paths::{craft_lessons_path, playbook_path, trades_path_in_league_dir};
use crate::playbook::{CraftPlaybook, PlaybookStrategy, StrategyVerdict};
use crate::poe2price::{Poe2PriceEstimate, fetch_poe2price_estimate};
use crate::trades::{TradeRecord, TradeSide, read_trades};
use anyhow::Result;
use chrono::{DateTime, Utc};
use poe2_craft_solver::{
    CraftSolverEngine, IllegalMoveReason, LegalMovesReport, ParsedItem, is_attack_weapon_slot,
    projected_defences, slot_key_to_short, state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// Current schema version for [`CraftBrief`].
pub const CRAFT_BRIEF_SCHEMA_VERSION: u32 = 1;

/// Maximum recent slot-matched sales included from `trades.jsonl`.
pub const MAX_BRIEF_RECENT_SALES: usize = 5;

/// Maximum active slot lessons included from `craft_lessons.json`.
pub const MAX_BRIEF_LESSONS: usize = 8;

/// Maximum playbook hits included from `morning_craft_playbook.json`.
pub const MAX_BRIEF_PLAYBOOK_HITS: usize = 4;

/// Maximum legal moves shown in the compact prompt.
const MAX_PROMPT_LEGAL_MOVES: usize = 14;

/// Maximum live comp listings shown per block in the compact prompt.
const MAX_PROMPT_COMP_LISTINGS: usize = 5;

/// One active slot-scoped craft lesson persisted in `craft_lessons.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftLesson {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub lesson: String,
    #[serde(default)]
    pub expires_utc: String,
    #[serde(default)]
    pub patch: String,
}

impl CraftLesson {
    /// Returns `true` if `expires_utc` is empty or strictly in the future relative to `now`.
    pub fn is_active_at(&self, now: DateTime<Utc>) -> bool {
        let exp = self.expires_utc.trim();
        if exp.is_empty() {
            return true;
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(exp) {
            return dt.with_timezone(&Utc) > now;
        }
        // Fallback: YYYY-MM-DD date string treated as active through end of day UTC
        if let Ok(date) = chrono::NaiveDate::parse_from_str(exp, "%Y-%m-%d")
            && let Some(end_of_day) = date.and_hms_opt(23, 59, 59)
        {
            return end_of_day.and_utc() > now;
        }
        true
    }
}

/// Deterministic item flags relevant to PoE2 1.0 crafting legality.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefItemFlags {
    #[serde(default)]
    pub crafted: bool,
    #[serde(default)]
    pub fractured: bool,
    #[serde(default)]
    pub desecrated: bool,
    #[serde(default)]
    pub corrupted: bool,
    #[serde(default = "default_crafted_cap")]
    pub crafted_mod_cap: u8,
}

fn default_crafted_cap() -> u8 {
    1
}

/// One parsed modifier line preserved in [`CraftBrief`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefModLine {
    #[serde(default)]
    pub side: String,
    #[serde(default)]
    pub tier: u8,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub fractured: bool,
    #[serde(default)]
    pub crafted: bool,
    #[serde(default)]
    pub desecrated: bool,
}

fn side_letter(side: &str) -> &'static str {
    if side.eq_ignore_ascii_case("prefix") {
        "P"
    } else if side.eq_ignore_ascii_case("suffix") {
        "S"
    } else {
        "M"
    }
}

fn extract_delimited_tag<'a>(text: &'a str, prefix: &str, close: char) -> Option<&'a str> {
    let start = text.find(prefix)?;
    let rel_end = text[start..].find(close)?;
    Some(&text[start..=start + rel_end])
}

impl BriefModLine {
    /// Compact single-line representation (`[P T2 i64] 85% increased Energy Shield (desecrated)`).
    pub fn compact_label(&self) -> String {
        let mut head = String::from(side_letter(&self.side));
        if self.tier > 0 {
            let _ = write!(head, " T{}", self.tier);
        }
        if self.ilvl > 0 {
            let _ = write!(head, " i{}", self.ilvl);
        }
        let mut tags = Vec::new();
        if self.fractured {
            tags.push("fractured");
        }
        if self.crafted {
            tags.push("crafted");
        }
        if self.desecrated {
            tags.push("desecrated");
        }
        if tags.is_empty() {
            format!("[{head}] {}", self.text)
        } else {
            format!("[{head}] {} ({})", self.text, tags.join(", "))
        }
    }
}

/// Deterministic item state snapshot inside [`CraftBrief`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefItemState {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub slot_key: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub quality: u8,
    #[serde(default)]
    pub sockets: u8,
    #[serde(default)]
    pub prefixes: u8,
    #[serde(default)]
    pub max_prefixes: u8,
    #[serde(default)]
    pub suffixes: u8,
    #[serde(default)]
    pub max_suffixes: u8,
    #[serde(default)]
    pub flags: BriefItemFlags,
    #[serde(default)]
    pub current_es: i32,
    #[serde(default)]
    pub current_ev: i32,
    #[serde(default)]
    pub current_ar: i32,
    #[serde(default)]
    pub projected_es_q20_iron: i32,
    #[serde(default)]
    pub projected_ev_q20_iron: i32,
    #[serde(default)]
    pub projected_ar_q20_iron: i32,
    #[serde(default)]
    pub total_dps: f64,
    #[serde(default)]
    pub phys_dps: f64,
    #[serde(default)]
    pub ele_dps: f64,
    #[serde(default)]
    pub projected_dps_q20_iron: i32,
    #[serde(default)]
    pub finishing_cost_div: f64,
    #[serde(default)]
    pub finishing_cost_c: f64,
    #[serde(default)]
    pub finishing_summary: String,
    #[serde(default)]
    pub implicits: Vec<String>,
    #[serde(default)]
    pub runes: Vec<String>,
    #[serde(default)]
    pub mods: Vec<BriefModLine>,
}

/// One deterministic legal crafting move (no GBDT valuation guesswork).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefLegalMove {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub omen: String,
    #[serde(default)]
    pub outcome_summary: String,
    #[serde(default)]
    pub step_cost_d: f64,
    #[serde(default)]
    pub step_cost_c: f64,
}

impl BriefLegalMove {
    /// Crisp, deterministic compact label synced with PoE2 1.0 `short_action_name`
    /// (`WHITTLE_ERASURE_P/S`, `LORD_DESEC`, `VOID_FLUX`, `ANNUL_P/S`, Regular/Greater/Perfect
    /// Chaos, etc.) while preserving tactical target/snipe notes and forcing/warning tags.
    pub fn compact_label(&self) -> String {
        let raw = self.name.trim();
        let k = self.kind.trim().to_ascii_uppercase();
        if k.is_empty() {
            return raw.to_string();
        }
        let (mut label, _) = poe2_craft_solver::parser::short_action_name(&k, raw);
        if label.is_empty() {
            return raw.to_string();
        }

        match k.as_str() {
            "LORD_DESEC" => {
                let low = raw.to_ascii_lowercase();
                let lord = if low.contains("sovereign") || low.contains("ulaman") {
                    Some("Ulaman")
                } else if low.contains("liege") || low.contains("amanamu") {
                    Some("Amanamu")
                } else if low.contains("blackblooded") || low.contains("kurgal") {
                    Some("Kurgal")
                } else {
                    None
                };
                if let Some(lord) = lord
                    && !label.contains(lord)
                {
                    let _ = write!(label, " ({lord})");
                }
            }
            "ANNUL_P" => label.push_str(" (Prefix)"),
            "ANNUL_S" => label.push_str(" (Suffix)"),
            "CATALYSE_P" | "CATALYSE_S" => {
                if let Some(pos) = raw.find("20x ")
                    && let Some(end) = raw[pos..].find(" + ")
                {
                    let cat_nm = raw[pos + 4..pos + end].trim();
                    if !cat_nm.is_empty() {
                        let _ = write!(label, " ({cat_nm})");
                    }
                }
            }
            _ => {}
        }

        if let Some(target_note) = extract_delimited_tag(raw, "(targets ", ')')
            .or_else(|| extract_delimited_tag(raw, "(snipes ", ')'))
        {
            let _ = write!(label, " {target_note}");
        }
        for prefix in ["[100% forced ", "[WARN:", "[NO Omen"] {
            if let Some(tag) = extract_delimited_tag(raw, prefix, ']') {
                let _ = write!(label, " {tag}");
            }
        }
        label
    }
}

/// One compact live Trade2 comp listing included in [`BriefCompSummary`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefCompListing {
    #[serde(default)]
    pub price_label: String,
    #[serde(default)]
    pub price_div: f64,
    #[serde(default)]
    pub age_label: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub key_stats: String,
}

/// Compact live Trade2 comps summary (As-Is or Post-Craft Outcome).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefCompSummary {
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_tested: Option<String>,
    #[serde(default)]
    pub query_summary: Vec<String>,
    #[serde(default)]
    pub total_matches: u64,
    #[serde(default)]
    pub comp_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_div: Option<f64>,
    #[serde(default)]
    pub from_cache: bool,
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub trade_url: String,
    #[serde(default)]
    pub listings: Vec<BriefCompListing>,
}

/// One recent completed sale from `trades.jsonl` matching the item's slot.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefRecentSale {
    #[serde(default)]
    pub ts_utc: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub price_label: String,
    #[serde(default)]
    pub div_value: f64,
}

/// One matching `GO` / `TRAP` strategy from `morning_craft_playbook.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefPlaybookHit {
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cost_per_attempt: String,
    #[serde(default)]
    pub exit_summary: String,
    #[serde(default)]
    pub note: String,
}

/// Complete deterministic PoE2 1.0 Craft Brief produced by `pcb brief`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CraftBrief {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at_utc: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub item_hash: String,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub ex_per_div: f64,
    #[serde(default)]
    pub item: BriefItemState,
    #[serde(default)]
    pub legal_moves: Vec<BriefLegalMove>,
    #[serde(default)]
    pub illegal_reasons: Vec<IllegalMoveReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poe2price: Option<Poe2PriceEstimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_is_comps: Option<BriefCompSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_comps: Option<BriefCompSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comps_note: Option<String>,
    #[serde(default)]
    pub recent_sales: Vec<BriefRecentSale>,
    #[serde(default)]
    pub slot_lessons: Vec<CraftLesson>,
    #[serde(default)]
    pub playbook_hits: Vec<BriefPlaybookHit>,
}

fn default_schema_version() -> u32 {
    CRAFT_BRIEF_SCHEMA_VERSION
}

/// Configuration for [`build_craft_brief`].
#[derive(Clone, Debug)]
pub struct CraftBriefOptions {
    pub league: String,
    pub league_dir: PathBuf,
    pub data_dir: Option<PathBuf>,
    /// When `true`, fetch cached (15m TTL) live Trade2 comps (As-Is + optional top Rare Essence outcome).
    /// When `false` (`--offline`), zero network calls are made.
    pub live_comps: bool,
    /// When `true`, bypass the 15-minute live comps disk cache.
    pub no_cache_comps: bool,
}

impl CraftBriefOptions {
    pub fn offline(league: impl Into<String>, league_dir: PathBuf) -> Self {
        Self {
            league: league.into(),
            league_dir,
            data_dir: None,
            live_comps: false,
            no_cache_comps: false,
        }
    }
}

/// Load active, non-expired lessons matching `slot_key` (or `"all"` / `"*"`) from `craft_lessons.json`.
/// Gracefully returns an empty vector if the file does not exist or cannot be parsed.
pub fn load_active_slot_lessons(
    league_dir: &Path,
    slot_key: &str,
    now: DateTime<Utc>,
) -> Vec<CraftLesson> {
    let path = craft_lessons_path(league_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let lessons: Vec<CraftLesson> = if let Ok(arr) = serde_json::from_str::<Vec<CraftLesson>>(&raw)
    {
        arr
    } else if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
        val.get("lessons")
            .and_then(|l| serde_json::from_value::<Vec<CraftLesson>>(l.clone()).ok())
            .unwrap_or_default()
    } else {
        return Vec::new();
    };

    lessons
        .into_iter()
        .filter(|l| !l.lesson.trim().is_empty())
        .filter(|l| l.is_active_at(now))
        .filter(|l| slot_matches(&l.slot, slot_key))
        .take(MAX_BRIEF_LESSONS)
        .collect()
}

/// Load up to `MAX_BRIEF_RECENT_SALES` recent completed `Sell` records matching `slot_key` from `trades.jsonl`.
pub fn load_recent_slot_sales(
    league_dir: &Path,
    slot_key: &str,
    base_type: &str,
) -> Vec<BriefRecentSale> {
    let path = trades_path_in_league_dir(league_dir);
    let records = read_trades(&path);
    if records.is_empty() {
        return Vec::new();
    }
    let short = slot_key_to_short(slot_key);
    let base_low = base_type.trim().to_ascii_lowercase();

    let mut matched: Vec<&TradeRecord> = records
        .iter()
        .filter(|r| r.side == TradeSide::Sell && !r.item_name.trim().is_empty())
        .filter(|r| trade_item_matches_slot(&r.item_name, short, &base_low))
        .collect();

    // Newest first by RFC3339 timestamp string
    matched.sort_by(|a, b| b.ts_utc.cmp(&a.ts_utc));
    matched
        .into_iter()
        .take(MAX_BRIEF_RECENT_SALES)
        .map(|r| BriefRecentSale {
            ts_utc: r.ts_utc.clone(),
            item_name: r.item_name.clone(),
            price_label: format_price_label(r.price_amount, &r.price_currency),
            div_value: (r.div_value * 100.0).round() * 0.01,
        })
        .collect()
}

/// Load matching `GO` and `TRAP` strategies for `slot_key` from `morning_craft_playbook.json`.
pub fn load_slot_playbook_hits(
    league_dir: &Path,
    data_dir: Option<&Path>,
    slot_key: &str,
) -> Vec<BriefPlaybookHit> {
    let candidate_league = league_dir.join(crate::paths::PLAYBOOK_FILENAME);
    let pb_path = if candidate_league.is_file() {
        Some(candidate_league)
    } else if let Some(dd) = data_dir {
        let fallback = dd.join(crate::paths::PLAYBOOK_FILENAME);
        fallback.is_file().then_some(fallback)
    } else {
        // Also check parent/leagues fallback only if explicitly under league_dir
        let _ = playbook_path;
        None
    };

    let Some(path) = pb_path else {
        return Vec::new();
    };
    let Ok(pb) = CraftPlaybook::load(&path) else {
        return Vec::new();
    };

    let mut matching: Vec<&PlaybookStrategy> = pb
        .strategies
        .iter()
        .filter(|s| matches!(s.parsed_verdict(), StrategyVerdict::Go | StrategyVerdict::Trap))
        .filter(|s| slot_matches(&s.slot, slot_key))
        .collect();

    // Put TRAP warnings and high-EV GO strategies first
    matching.sort_by(|a, b| {
        let a_trap = a.is_trap();
        let b_trap = b.is_trap();
        b_trap
            .cmp(&a_trap)
            .then_with(|| b.ev_div_or_zero().total_cmp(&a.ev_div_or_zero()))
    });

    matching
        .into_iter()
        .take(MAX_BRIEF_PLAYBOOK_HITS)
        .map(|s| BriefPlaybookHit {
            verdict: s.parsed_verdict().as_str().to_string(),
            title: s.title.clone(),
            cost_per_attempt: s.cost_per_attempt.clone(),
            exit_summary: s.exit_summary.clone(),
            note: s.trap_note().to_string(),
        })
        .collect()
}

pub fn slot_matches(filter_slot: &str, item_slot_key: &str) -> bool {
    let f = filter_slot.trim().to_ascii_lowercase();
    if f.is_empty() || f == "all" || f == "*" || f == "global" {
        return true;
    }
    let item_low = item_slot_key.trim().to_ascii_lowercase();
    if f == item_low {
        return true;
    }
    let f_short = slot_key_to_short(filter_slot);
    let item_short = slot_key_to_short(item_slot_key);
    // Avoid false positives when slot_key_to_short defaults unrecognized strings to "boots"
    if f_short == item_short {
        if f_short == "boots" {
            return f.contains("boot")
                || f.contains("sandal")
                || f.contains("greave")
                || f.contains("shoe")
                || f.contains("slipper")
                || f.contains("sabaton")
                || f.contains("legging");
        }
        return true;
    }
    false
}

fn trade_item_matches_slot(item_name: &str, slot_short: &str, base_low: &str) -> bool {
    let low = item_name.to_ascii_lowercase();
    if !base_low.is_empty() && low.contains(base_low) {
        return true;
    }
    let keywords: &[&str] = match slot_short {
        "boots" => &["sandals", "boots", "greaves", "shoes", "slippers", "sabatons", "leggings"],
        "gloves" => &["gloves", "gauntlets", "mitts", "wraps", "bracers", "cuffs"],
        "helmet" => &["tiara", "circlet", "helm", "crown", "hood", "mask", "cap", "visage", "coif"],
        "focus" => &["focus", "foci"],
        "body" => &["robe", "vestment", "regalia", "armour", "jacket", "coat", "plate", "mail", "garb", "mantle", "tunic", "cuirass", "raiment"],
        "shield" => &["shield", "buckler", "targe", "aegis"],
        "ring" => &["ring"],
        "amulet" => &["amulet"],
        "belt" => &["belt", "sash"],
        "quiver" => &["quiver"],
        "wand" => &["wand"],
        "sceptre" => &["sceptre"],
        "staff" => &["staff"],
        "quarterstaff" => &["quarterstaff", "talisman"],
        "bow" => &["bow"],
        "crossbow" => &["crossbow"],
        "spear" => &["spear"],
        "mace" => &["mace", "maul", "hammer", "flail"],
        "sword" => &["sword", "blade", "axe", "dagger", "claw"],
        "jewel" => &["jewel"],
        _ => &[],
    };
    keywords.iter().any(|kw| low.contains(kw))
}

fn format_age_label(indexed_utc: &str, now: DateTime<Utc>) -> String {
    let Ok(dt) = DateTime::parse_from_rfc3339(indexed_utc.trim()) else {
        return String::new();
    };
    let secs = (now - dt.with_timezone(&Utc)).num_seconds().max(0);
    if secs < 3600 {
        format!("{}m", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

fn summarize_live_comps(
    label: &str,
    move_tested: Option<String>,
    res: &LiveCompsResult,
    now: DateTime<Utc>,
) -> BriefCompSummary {
    let listings = res
        .listings
        .iter()
        .take(MAX_PROMPT_COMP_LISTINGS)
        .map(|l| BriefCompListing {
            price_label: l.price_label.clone(),
            price_div: l.price_div,
            age_label: format_age_label(&l.indexed_utc, now),
            base_type: l.base_type.clone(),
            ilvl: l.ilvl,
            key_stats: l.key_stats.clone(),
        })
        .collect();
    BriefCompSummary {
        label: label.to_string(),
        move_tested,
        query_summary: res.filter_summary.clone(),
        total_matches: res.total_matches,
        comp_count: res.comp_count,
        floor_div: res.floor_div,
        median_div: res.median_div,
        from_cache: res.from_cache,
        stale: res.stale,
        trade_url: res.trade_url.clone(),
        listings,
    }
}

/// Build a [`LiveCompQueryInput`] from a parsed PoE2 item, using Q20+Greater Iron Rune projected
/// defences / weapon DPS for uncorrupted items (and exact observed values for corrupted items).
pub fn live_comp_input_from_parsed(parsed: &ParsedItem, league: &str) -> LiveCompQueryInput {
    let (root, meta) = state_from_parsed(parsed);
    let (proj_a, proj_b, proj_c) = projected_defences(&root, &meta, false);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (es, ev, ar, total_dps) = if parsed.corrupted {
        (
            parsed.energy_shield.max(0) as f64,
            parsed.evasion.max(0) as f64,
            parsed.armour.max(0) as f64,
            parsed.total_dps,
        )
    } else if is_atk_weapon {
        (
            0.0,
            0.0,
            0.0,
            (proj_a.max(0) as f64).max(parsed.total_dps),
        )
    } else {
        (
            proj_a.max(parsed.energy_shield).max(0) as f64,
            proj_b.max(parsed.evasion).max(0) as f64,
            proj_c.max(parsed.armour).max(0) as f64,
            parsed.total_dps,
        )
    };

    let mods: Vec<String> = parsed
        .mods
        .iter()
        .filter(|m| !m.text.trim().is_empty())
        .map(|m| {
            if m.desecrated && !m.text.contains("(desecrated)") {
                format!("{} (desecrated)", m.text)
            } else {
                m.text.clone()
            }
        })
        .collect();
    LiveCompQueryInput {
        league: league.to_string(),
        slot_key: parsed.slot_key.clone(),
        base_type: parsed.base_type.clone(),
        ilvl: parsed.ilvl,
        corrupted: parsed.corrupted,
        es,
        ev,
        ar,
        total_dps,
        mods,
        mod_factors: Vec::new(),
    }
}

/// Extract the clean added modifier line from a legal `ESSENCE_RARE` `outcome_summary`
/// (e.g. `"[Suffix] +2 to Level of all Minion Skills"` -> `"+2 to Level of all Minion Skills"`).
fn extract_essence_added_mod(outcome_summary: &str) -> Option<String> {
    let trimmed = outcome_summary.trim();
    let stripped = trimmed
        .strip_prefix("[Prefix]")
        .or_else(|| trimmed.strip_prefix("[Suffix]"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if stripped.is_empty() || stripped.eq_ignore_ascii_case("Guaranteed essence modifier") {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Returns `true` when `m` is genuinely a weak/dead Whittling target (never a keeper mod!).
fn is_whittle_dead_mod(m: &poe2_craft_solver::ParsedMod) -> bool {
    if m.fractured || m.ilvl == 0 || m.ilvl > 45 {
        return false;
    }
    // Never Whittle a keeper mod (`is_good == true`) unless it is a T5+ junk roll.
    if m.is_good && m.tier < 5 {
        return false;
    }
    // Never Whittle T1/T2 mods (e.g. Ring T1 Minion AS at i18)
    if matches!(m.tier, 1 | 2) {
        return false;
    }
    true
}

/// Maximum distinct Whittle replacement queries tried when the first returns thin comps (`n < 3`).
const MAX_WHITTLE_OUTCOME_TRIES: usize = 3;

fn annotate_whittle_for_side(
    mods: &[poe2_craft_solver::ParsedMod],
    move_name: &str,
    side_filter: Option<&str>,
) -> String {
    let mut unfrac: Vec<&poe2_craft_solver::ParsedMod> = mods
        .iter()
        .filter(|m| {
            !m.fractured
                && m.ilvl > 0
                && side_filter.is_none_or(|s| m.side.eq_ignore_ascii_case(s))
        })
        .collect();
    if unfrac.len() < 2 {
        return move_name.to_string();
    }
    unfrac.sort_by_key(|m| m.ilvl);
    let lo = unfrac[0];
    let next = unfrac[1];
    let side_ch = side_letter(&lo.side);
    let verb = if side_filter.is_some() { "snipes" } else { "targets" };
    let scope = if side_filter.is_some() {
        format!(" {side_ch}")
    } else {
        String::new()
    };
    let note = if next.ilvl > lo.ilvl {
        format!(
            "{verb} {side_ch} i{}; next-lowest{scope} i{} -> any <i{}{scope} miss stays re-whittleable!",
            lo.ilvl, next.ilvl, next.ilvl
        )
    } else {
        format!(
            "{verb} {side_ch} i{}; tied with another{scope} i{} mod (50/50 target!)",
            lo.ilvl, next.ilvl
        )
    };

    for marker in ["(targets ", "(snipes "] {
        if let Some(start) = move_name.find(marker)
            && let Some(rel_end) = move_name[start..].find(')')
        {
            let end = start + rel_end;
            return format!("{}({note}){}", &move_name[..start], &move_name[end + 1..]);
        }
    }
    format!("{move_name} ({note})")
}

/// Annotate an `Omen of Whittling` move name with the second-lowest unfractured mod `ilvl`
/// (e.g. `targets S i11; next-lowest i65 -> any <i65 miss stays re-whittleable!`) so the reader knows
/// immediately when a Whittle miss remains safely re-whittleable.
pub fn annotate_whittle_rewhittle_note(
    mods: &[poe2_craft_solver::ParsedMod],
    move_name: &str,
) -> String {
    annotate_whittle_for_side(mods, move_name, None)
}

/// Build ordered outcome comp candidates for `Omen of Whittling` when it targets a dead/low-ilvl mod
/// (e.g., `i11` T5 Spell Crit on a high-ES `+1 Minion` Focus), simulating replacing that dead mod
/// with desirable non-duplicate suffixes/prefixes so `build_craft_brief` can fall back to broader
/// liquid comps (`n >= 3`) if the first candidate (e.g. `ChaosRes>=20%`) returns `n < 3`.
fn select_whittle_outcome_candidates(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    max_target_ilvl: u8,
    require_opp_side_full: bool,
) -> Vec<(String, LiveCompQueryInput)> {
    let Some(whittle_mv) = legal_report
        .legal_moves
        .iter()
        .find(|m| m.kind == "WHITTLE_P")
        .or_else(|| {
            legal_report
                .legal_moves
                .iter()
                .find(|m| m.kind == "WHITTLE_G")
        })
    else {
        return Vec::new();
    };

    // Find lowest-ilvl unfractured mod that Whittling will remove
    let Some(target) = parsed
        .mods
        .iter()
        .filter(|m| !m.fractured && m.ilvl > 0)
        .min_by_key(|m| m.ilvl)
    else {
        return Vec::new();
    };

    // Never Whittle a keeper mod or high-ilvl mod
    if !is_whittle_dead_mod(target) || target.ilvl > max_target_ilvl {
        return Vec::new();
    }

    let target_is_suffix = target.side.eq_ignore_ascii_case("suffix");
    if require_opp_side_full {
        let opp_side_full = if target_is_suffix {
            legal_report.max_prefixes == 0 || legal_report.prefixes >= legal_report.max_prefixes
        } else {
            legal_report.max_suffixes == 0 || legal_report.suffixes >= legal_report.max_suffixes
        };
        if !opp_side_full {
            return Vec::new();
        }
    }

    let base_mods: Vec<String> = as_is_input
        .mods
        .iter()
        .filter(|m| !m.eq_ignore_ascii_case(&target.text))
        .cloned()
        .collect();
    let base_factors: Vec<(String, f64)> = as_is_input
        .mod_factors
        .iter()
        .filter(|(txt, _)| !txt.eq_ignore_ascii_case(&target.text))
        .cloned()
        .collect();
    let all_low = base_mods.join(" | ").to_ascii_lowercase();
    let is_atk_wep = is_attack_weapon_slot(legal_report.slot_id);

    let mut out = Vec::new();
    let mut seen_hashes = std::collections::HashSet::new();
    seen_hashes.insert(as_is_query_hash.to_string());

    let mut push_mod_replacements = |reps: &[(&str, &str)]| {
        for &(rep_mod, rep_lbl) in reps {
            let mut sim = as_is_input.clone();
            let mut sim_mods = base_mods.clone();
            sim_mods.push(rep_mod.to_string());
            sim.mods = sim_mods;
            let mut sim_factors = base_factors.clone();
            sim_factors.push((rep_mod.to_string(), 3.0));
            sim.mod_factors = sim_factors;
            let built = build_live_comp_search_query(&sim);
            if seen_hashes.insert(built.query_hash) {
                out.push((format!("{} -> hit {rep_lbl}", whittle_mv.name), sim));
            }
        }
    };

    if is_atk_wep {
        // Attack weapons CANNOT roll ChaosRes, EleRes, Life, Rarity, Cast Speed, or More Spell Dmg.
        // Simulate realistic weapon-legal Suffix (+Skills / Attack Speed DPS bump) or Prefix DPS hits.
        let (dps_mult, dps_lbl) = if target_is_suffix {
            let is_ranged = matches!(
                legal_report.slot_id,
                poe2_craft_solver::state::SLOT_BOW | poe2_craft_solver::state::SLOT_CROSSBOW
            );
            let mut wep_reps: Vec<(&str, &str)> = Vec::new();
            if is_ranged && !all_low.contains("projectile skills") {
                wep_reps.push(("+4 to Level of all Projectile Skills", "+4 Proj"));
            } else if !is_ranged && !all_low.contains("melee skills") {
                wep_reps.push(("+4 to Level of all Melee Skills", "+4 Melee"));
            }
            if !all_low.contains("attack skills") {
                wep_reps.push(("+3 to Level of all Attack Skills", "+3 Attack"));
            }
            push_mod_replacements(&wep_reps);
            (1.18, "Attack Speed (~+18% DPS)")
        } else {
            (1.25, "Phys/Ele Prefix (~+25% DPS)")
        };
        if as_is_input.total_dps >= 150.0 {
            let mut sim = as_is_input.clone();
            sim.mods = base_mods;
            sim.mod_factors = base_factors;
            sim.total_dps = (as_is_input.total_dps * dps_mult).round();
            let built = build_live_comp_search_query(&sim);
            if seen_hashes.insert(built.query_hash) {
                out.push((format!("{} -> hit {dps_lbl}", whittle_mv.name), sim));
            }
        }
        return out;
    }

    let has_chaos_res = all_low.contains("chaos resistance");
    let has_int = all_low.contains("to intelligence") || all_low.contains("to all attributes");
    let has_cold_res = all_low.contains("cold resistance");
    let has_light_res = all_low.contains("lightning resistance");
    let has_fire_res = all_low.contains("fire resistance");
    let has_cast_spd = all_low.contains("cast speed");
    let has_life = base_mods.iter().any(|m| {
        let l = m.to_ascii_lowercase();
        l.contains("to maximum life") && !l.contains("minions")
    });
    let has_rarity = all_low.contains("rarity of items found");
    let has_more_spell = all_low.contains("more spell damage");

    // Try high-value realistic replacement suffixes/prefixes without duplicating existing families
    let replacements: Vec<(&str, &str)> = if target_is_suffix {
        let mut r = Vec::new();
        if !has_chaos_res {
            r.push(("+25% to Chaos Resistance", "Chaos Res"));
        }
        if !has_int {
            r.push(("+30 to Intelligence", "Int"));
        }
        if !has_cold_res {
            r.push(("+38% to Cold Resistance", "Cold Res"));
        } else if !has_light_res {
            r.push(("+38% to Lightning Resistance", "Lightning Res"));
        } else if !has_fire_res {
            r.push(("+38% to Fire Resistance", "Fire Res"));
        }
        if !has_cast_spd {
            r.push(("20% increased Cast Speed", "Cast Speed"));
        }
        r
    } else {
        let mut r = Vec::new();
        if !has_life {
            r.push(("+90 to maximum Life", "Life"));
        }
        if !has_rarity {
            r.push(("20% increased Rarity of Items found", "Rarity"));
        }
        if !has_more_spell {
            r.push(("25% more Spell Damage", "more Spell Dmg"));
        }
        r
    };

    push_mod_replacements(&replacements);
    out
}

/// First Whittle outcome comp candidate (convenience wrapper over [`select_whittle_outcome_candidates`]).
#[cfg(test)]
fn select_whittle_outcome_candidate(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    max_target_ilvl: u8,
) -> Option<(String, LiveCompQueryInput)> {
    select_whittle_outcome_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        max_target_ilvl,
        false,
    )
    .into_iter()
    .next()
}

/// Returns `true` when an `ESSENCE_RARE` / Alloy mod is too low-impact or mismatched for the
/// item's archetype to justify an extra Trade2 outcome comp query.
fn is_low_impact_or_mismatched_essence(
    added_mod: &str,
    omen: &str,
    is_atk_weapon: bool,
) -> bool {
    // Skip completely un-omened Rare Essences/Alloys (random mod removal across both sides)
    if omen.trim().eq_ignore_ascii_case("NONE") {
        return true;
    }
    let low = added_mod.to_ascii_lowercase();
    // Skip caster stats on martial attack weapons (e.g. Mana Cost Efficiency / Cast Speed on Quarterstaff)
    if is_atk_weapon
        && (low.contains("mana cost efficiency")
            || low.contains("cast speed")
            || low.contains("spell damage"))
    {
        return true;
    }
    // Skip tiny <=10 All Attributes riders (e.g. Transcendent Alloy `+(7—10) to all Attributes`)
    if low.contains("to all attributes") {
        for clause in crate::live_comps::split_mod_clauses(added_mod) {
            let cl = clause.to_ascii_lowercase();
            if cl.contains("to all attributes") {
                let first_num = cl
                    .split(|c: char| !c.is_ascii_digit())
                    .find(|s| !s.is_empty())
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                if first_num <= 10 {
                    return true;
                }
            }
        }
    }
    false
}

/// Pick the best deterministic post-craft outcome comp candidate(s): dead-mod `Omen of Whittling`
/// FIRST when a clean `ilvl <= 30` dead mod exists (returning ordered replacement fallbacks so thin
/// `n < 3` queries can broaden to liquid comps), then top Rare Essence/Alloy, then broader
/// `ilvl <= 45` Whittle fallback. Returns `Vec<(move_name, is_essence_rare, sim_input)>`.
fn select_outcome_comp_candidates(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    as_is_total_matches: u64,
) -> Vec<(String, bool, LiveCompQueryInput)> {
    // 1) Clean low-ilvl dead-mod Whittle (only when opposite affix side is full, e.g. Eagle Weaver's
    //    3P/3S S T5 i11 Spell Crit) takes priority so Essences never starve clean Whittle comps!
    let whittle_clean = select_whittle_outcome_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        30,
        true,
    );
    if !whittle_clean.is_empty() {
        return whittle_clean
            .into_iter()
            .map(|(mv_name, sim)| (mv_name, false, sim))
            .collect();
    }

    // 2) Top high-signal Rare Essence/Alloy (skip when As-Is market is already ultra-thin n <= 2)
    let is_atk_wep = is_attack_weapon_slot(legal_report.slot_id);
    if as_is_total_matches > 2 {
        let mut candidates: Vec<(&str, f64, String)> = legal_report
            .legal_moves
            .iter()
            .filter(|m| {
                matches!(
                    m.kind.as_str(),
                    "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
                )
            })
            .filter_map(|m| {
                let added_mod = extract_essence_added_mod(&m.outcome_summary)?;
                if is_low_impact_or_mismatched_essence(&added_mod, &m.omen, is_atk_wep) {
                    return None;
                }
                Some((m.name.as_str(), m.step_cost_d, added_mod))
            })
            .collect();

        // Prioritize high-signal essence mods that Trade2 live comps can filter on, then lowest step cost
        candidates.sort_by(|a, b| {
            let score = |s: &str| -> u8 {
                let low = s.to_ascii_lowercase();
                if low.contains("minion skills")
                    || low.contains("melee skills")
                    || low.contains("spell skills")
                    || low.contains("projectile skills")
                    || low.contains("attack skills")
                    || low.contains("movement speed")
                    || low.contains("to spirit")
                    || low.contains("cast speed")
                    || low.contains("mana cost efficiency")
                    || low.contains("more spell damage")
                    || low.contains("rarity of items found")
                    || low.contains("chaos resistance")
                    || low.contains("maximum life")
                    || low.contains("all elemental resistances")
                    || low.contains("all attributes")
                    || low.contains("minions have")
                {
                    0
                } else {
                    1
                }
            };
            score(&a.2)
                .cmp(&score(&b.2))
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.0.cmp(b.0))
        });

        for (mv_name, _, added_mod) in candidates {
            let mut sim = as_is_input.clone();
            sim.mods.push(added_mod.clone());
            sim.mod_factors.push((added_mod, 3.0));
            let built = build_live_comp_search_query(&sim);
            if built.query_hash != as_is_query_hash {
                return vec![(mv_name.to_string(), true, sim)];
            }
        }
    }

    // 2b) Open-Prefix attack weapon (e.g. P=2/3, S=3/3 physical weapon with Preserved Jawbone / Greater Exalt):
    //     simulate hitting a strong 3rd Prefix (~+25% DPS) instead of jumping straight to a risky
    //     [WARN: opp side open!] Whittle.
    if is_atk_wep
        && legal_report.prefixes < legal_report.max_prefixes
        && as_is_input.total_dps >= 150.0
        && let Some(open_p_mv) = legal_report
            .legal_moves
            .iter()
            .find(|m| m.kind == "RIB_P")
            .or_else(|| legal_report.legal_moves.iter().find(|m| m.kind == "EXALT_P"))
    {
        let mut sim = as_is_input.clone();
        sim.total_dps = (as_is_input.total_dps * 1.25).round();
        let built = build_live_comp_search_query(&sim);
        if built.query_hash != as_is_query_hash {
            return vec![(
                format!("{} -> hit Flat Phys/Ele Prefix (~+25% DPS)", open_p_mv.name),
                false,
                sim,
            )];
        }
    }

    // 3) Broader dead-mod Whittle fallback (ilvl <= 45)
    select_whittle_outcome_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        45,
        false,
    )
    .into_iter()
    .map(|(mv_name, sim)| (mv_name, false, sim))
    .collect()
}

#[cfg(test)]
fn select_outcome_comp_candidate(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    as_is_total_matches: u64,
) -> Option<(String, bool, LiveCompQueryInput)> {
    select_outcome_comp_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        as_is_total_matches,
    )
    .into_iter()
    .next()
}

fn format_finishing_summary(fc: &poe2_craft_solver::FinishingCost, cpd: f64) -> String {
    let mut parts = Vec::new();
    if fc.missing_quality > 0 {
        let curr = fc.quality_currency.as_deref().unwrap_or("Quality");
        parts.push(format!("+{}% Q ({curr})", fc.missing_quality));
    }
    if fc.missing_sockets > 0 {
        parts.push(format!("+{}S Artificer", fc.missing_sockets));
    }
    if fc.missing_iron_runes > 0 {
        parts.push(format!("+{} Iron Rune", fc.missing_iron_runes));
    }
    if parts.is_empty() {
        "Finished (Q20+Runes)".to_string()
    } else {
        format!("{} = {}", parts.join(" + "), fmt_cost(fc.total_div, cpd))
    }
}

fn effective_cpd(cpd: f64) -> f64 {
    if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 }
}

fn fmt_cost(val_d: f64, cpd: f64) -> String {
    let eff_cpd = effective_cpd(cpd);
    if !val_d.is_finite() || val_d <= 1e-6 {
        return "0c".to_string();
    }
    if val_d < 0.85 {
        let c = val_d * eff_cpd;
        if c < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else {
        format!("{val_d:.2}d")
    }
}

fn fmt_opt_cost(opt: Option<f64>, cpd: f64) -> String {
    opt.map_or_else(|| "none".to_string(), |d| fmt_cost(d, cpd))
}

/// Build a complete, deterministic [`CraftBrief`] for a raw PoE2 item (`Ctrl+C` / `Ctrl+Alt+C`).
pub fn build_craft_brief(
    item_text: &str,
    engine: &mut CraftSolverEngine,
    opts: &CraftBriefOptions,
) -> Result<CraftBrief> {
    let now = Utc::now();
    let parsed = engine
        .parse_item(item_text)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (root, meta) = state_from_parsed(&parsed);
    let legal_report = engine
        .list_legal_moves(item_text)
        .map_err(|e| anyhow::anyhow!("Failed to compute legal moves: {e}"))?;

    let pr = engine.prices();
    let cpd = pr.effective_cpd();
    let epd = if pr.ex_per_div.is_finite() && pr.ex_per_div > 0.0 {
        pr.ex_per_div
    } else {
        250.0
    };

    let (max_p, max_s) = meta.max_ps();
    let (proj_a, proj_b, proj_c) = projected_defences(&root, &meta, false);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (cur_es, cur_ev, cur_ar, proj_es, proj_ev, proj_ar, proj_dps) = if is_atk_weapon {
        let p_dps = if parsed.corrupted {
            parsed.total_dps.round() as i32
        } else {
            proj_a.max(parsed.total_dps.round() as i32)
        };
        (0, 0, 0, 0, 0, 0, p_dps)
    } else {
        (
            parsed.energy_shield,
            parsed.evasion,
            parsed.armour,
            proj_a,
            proj_b,
            proj_c,
            0,
        )
    };

    let fc = &legal_report.finishing_cost;
    let finishing_cost_div = (fc.total_div * 1000.0).round() / 1000.0;
    let finishing_cost_c = (fc.total_div * cpd * 10.0).round() / 10.0;

    let mods: Vec<BriefModLine> = parsed
        .mods
        .iter()
        .filter(|m| !m.text.trim().is_empty())
        .map(|m| BriefModLine {
            side: m.side.clone(),
            tier: m.tier,
            ilvl: m.ilvl,
            text: m.text.clone(),
            fractured: m.fractured,
            crafted: m.crafted,
            desecrated: m.desecrated,
        })
        .collect();

    let item_state = BriefItemState {
        name: parsed.name.clone(),
        base_type: parsed.base_type.clone(),
        slot_key: parsed.slot_key.clone(),
        rarity: parsed.rarity.clone(),
        ilvl: parsed.ilvl,
        quality: parsed.quality,
        sockets: parsed.sockets,
        prefixes: legal_report.prefixes,
        max_prefixes: max_p,
        suffixes: legal_report.suffixes,
        max_suffixes: max_s,
        flags: BriefItemFlags {
            crafted: legal_report.has_crafted,
            fractured: legal_report.has_fractured,
            desecrated: legal_report.has_desecrated,
            corrupted: legal_report.corrupted,
            crafted_mod_cap: meta.crafted_mod_cap.max(1),
        },
        current_es: cur_es,
        current_ev: cur_ev,
        current_ar: cur_ar,
        projected_es_q20_iron: proj_es,
        projected_ev_q20_iron: proj_ev,
        projected_ar_q20_iron: proj_ar,
        total_dps: parsed.total_dps,
        phys_dps: parsed.phys_dps,
        ele_dps: parsed.ele_dps,
        projected_dps_q20_iron: proj_dps,
        finishing_cost_div,
        finishing_cost_c,
        finishing_summary: format_finishing_summary(fc, cpd),
        implicits: parsed.implicits.clone(),
        runes: parsed.runes.clone(),
        mods,
    };

    // Deterministic legal moves sorted cleanly (STOP first, then cheapest-to-priciest so no GBDT bias!)
    let mut legal_moves: Vec<BriefLegalMove> = legal_report
        .legal_moves
        .iter()
        .map(|m| {
            let name = match m.kind.as_str() {
                "WHITTLE_P" | "WHITTLE_G" => annotate_whittle_rewhittle_note(&parsed.mods, &m.name),
                "WHITTLE_ERASURE_P" => {
                    annotate_whittle_for_side(&parsed.mods, &m.name, Some("prefix"))
                }
                "WHITTLE_ERASURE_S" => {
                    annotate_whittle_for_side(&parsed.mods, &m.name, Some("suffix"))
                }
                _ => m.name.clone(),
            };
            BriefLegalMove {
                kind: m.kind.clone(),
                name,
                omen: m.omen.clone(),
                outcome_summary: m.outcome_summary.clone(),
                step_cost_d: m.step_cost_d,
                step_cost_c: m.step_cost_c,
            }
        })
        .collect();
    legal_moves.sort_by(|a, b| {
        let a_stop = a.kind == "STOP";
        let b_stop = b.kind == "STOP";
        b_stop
            .cmp(&a_stop)
            .then_with(|| a.step_cost_d.total_cmp(&b.step_cost_d))
            .then_with(|| a.name.cmp(&b.name))
    });

    // PoE Overlay II price model (`poe2price -m`, 20m disk cache; hits cache even in `--offline` mode)
    let poe2price = fetch_poe2price_estimate(
        item_text,
        &opts.league,
        &opts.league_dir,
        epd,
        !opts.live_comps,
        opts.no_cache_comps,
        None,
    )
    .ok()
    .flatten();

    // Live Trade2 Comps (cached 15m TTL) — As-Is + optional top deterministic Whittle / Rare Essence outcome
    let mut as_is_comps: Option<BriefCompSummary> = None;
    let mut outcome_comps: Option<BriefCompSummary> = None;
    let mut comps_note: Option<String> = None;

    if opts.live_comps {
        let mut as_is_input = live_comp_input_from_parsed(&parsed, &opts.league);
        if let Some(ref p2p) = poe2price {
            as_is_input.mod_factors = p2p.as_factor_pairs();
        }
        let as_is_built = build_live_comp_search_query(&as_is_input);
        match fetch_live_comps(
            &as_is_input,
            &opts.league_dir,
            cpd,
            epd,
            opts.no_cache_comps,
        ) {
            Ok(res) => {
                as_is_comps = Some(summarize_live_comps("As-Is", None, &res, now));
                // Dead-mod Whittle (with liquid n >= 3 fallback across replacement candidates)
                // or single top deterministic Rare Essence/Alloy outcome
                let candidates = select_outcome_comp_candidates(
                    &parsed,
                    &as_is_input,
                    &as_is_built.query_hash,
                    &legal_report,
                    res.total_matches,
                );
                let mut best_outcome: Option<(String, LiveCompsResult)> = None;
                let (max_tries, require_liquid) = match candidates.first() {
                    Some((_, true, _)) => (1usize, true),
                    Some((_, false, _)) => (MAX_WHITTLE_OUTCOME_TRIES, false),
                    None => (0, false),
                };
                for (mv_name, _, sim_input) in candidates.into_iter().take(max_tries) {
                    let Ok(out_res) = fetch_live_comps(
                        &sim_input,
                        &opts.league_dir,
                        cpd,
                        epd,
                        opts.no_cache_comps,
                    ) else {
                        break;
                    };
                    let matches = out_res.total_matches;
                    if require_liquid && matches <= 2 {
                        break;
                    }
                    if best_outcome
                        .as_ref()
                        .is_none_or(|(_, prev)| matches > prev.total_matches)
                    {
                        best_outcome = Some((mv_name, out_res));
                    }
                    if matches >= 3 {
                        break;
                    }
                }
                if let Some((mv_name, out_res)) = best_outcome {
                    outcome_comps = Some(summarize_live_comps(
                        "Post-Craft Outcome",
                        Some(mv_name),
                        &out_res,
                        now,
                    ));
                }
            }
            Err(err) => {
                comps_note = Some(format!("Live Trade2 comps unavailable: {err}"));
            }
        }
    } else {
        comps_note = Some("Offline mode (--offline): live Trade2 comps skipped.".to_string());
    }

    // In-Context Memory (plain Invariant #9 files in league_dir)
    let recent_sales = load_recent_slot_sales(&opts.league_dir, &parsed.slot_key, &parsed.base_type);
    let slot_lessons = load_active_slot_lessons(&opts.league_dir, &parsed.slot_key, now);
    let playbook_hits =
        load_slot_playbook_hits(&opts.league_dir, opts.data_dir.as_deref(), &parsed.slot_key);

    Ok(CraftBrief {
        schema_version: CRAFT_BRIEF_SCHEMA_VERSION,
        generated_at_utc: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        league: opts.league.clone(),
        item_hash: hash_item_text(item_text),
        chaos_per_div: cpd,
        ex_per_div: epd,
        item: item_state,
        legal_moves,
        illegal_reasons: legal_report.illegal_reasons,
        poe2price,
        as_is_comps,
        outcome_comps,
        comps_note,
        recent_sales,
        slot_lessons,
        playbook_hits,
    })
}

impl CraftBrief {
    /// Render a compact, zero-bloat deterministic context pack (~35–60 lines) for `pcb brief`.
    pub fn to_compact_prompt(&self) -> String {
        let mut out = String::with_capacity(2048);
        let cpd = effective_cpd(self.chaos_per_div);
        let it = &self.item;
        let title = if it.name.is_empty() {
            it.base_type.clone()
        } else {
            format!("{} ({})", it.name, it.base_type)
        };

        let _ = writeln!(
            out,
            "POE2 1.0 CRAFT BRIEF | League: {} | 1d = {:.1}c / {:.0}ex | Hash: {}",
            self.league, cpd, self.ex_per_div, self.item_hash
        );
        let _ = writeln!(
            out,
            "ITEM: {} | {} | Slot: {} | iLvl {} | Q{}% | {}S | P={}/{} S={}/{}",
            title,
            it.rarity,
            it.slot_key,
            it.ilvl,
            it.quality,
            it.sockets,
            it.prefixes,
            it.max_prefixes,
            it.suffixes,
            it.max_suffixes
        );
        let _ = writeln!(
            out,
            "FLAGS: crafted={} (cap {}) | fractured={} | desecrated={} | corrupted={}",
            it.flags.crafted,
            it.flags.crafted_mod_cap,
            it.flags.fractured,
            it.flags.desecrated,
            it.flags.corrupted
        );

        let is_atk_weapon = is_attack_weapon_slot(poe2_craft_solver::slot_key_to_id(&it.slot_key));
        let mut stat_bits = Vec::new();
        if is_atk_weapon {
            if it.total_dps > 0.0 || it.projected_dps_q20_iron > 0 {
                stat_bits.push(format!(
                    "DPS {:.0} (phys {:.0} / ele {:.0}, Q20+Iron proj {})",
                    it.total_dps, it.phys_dps, it.ele_dps, it.projected_dps_q20_iron
                ));
            }
        } else {
            if it.current_es > 0 || it.projected_es_q20_iron > 0 {
                stat_bits.push(format!(
                    "ES {} (Q20+Iron proj {})",
                    it.current_es, it.projected_es_q20_iron
                ));
            }
            if it.current_ev > 0 || it.projected_ev_q20_iron > 0 {
                stat_bits.push(format!(
                    "EV {} (proj {})",
                    it.current_ev, it.projected_ev_q20_iron
                ));
            }
            if it.current_ar > 0 || it.projected_ar_q20_iron > 0 {
                stat_bits.push(format!(
                    "AR {} (proj {})",
                    it.current_ar, it.projected_ar_q20_iron
                ));
            }
            if it.total_dps > 0.0 {
                stat_bits.push(format!(
                    "DPS {:.0} (phys {:.0} / ele {:.0}, Q20+Iron proj {})",
                    it.total_dps, it.phys_dps, it.ele_dps, it.projected_dps_q20_iron
                ));
            }
        }
        stat_bits.push(format!("Finish: {}", it.finishing_summary));
        let _ = writeln!(out, "STATS: {}", stat_bits.join(" | "));

        if !it.implicits.is_empty() {
            let _ = writeln!(out, "IMPLICITS: {}", it.implicits.join(" ; "));
        }
        if !it.runes.is_empty() {
            let _ = writeln!(out, "RUNES: {}", it.runes.join(" ; "));
        }

        let _ = writeln!(out, "MODS:");
        if it.mods.is_empty() {
            let _ = writeln!(out, "  (none)");
        } else {
            for m in &it.mods {
                let _ = writeln!(out, "  - {}", m.compact_label());
            }
        }

        // PoE Overlay II price & per-mod multiplier signal (when cached or fetched)
        if let Some(ref p2p) = self.poe2price {
            out.push_str(&p2p.format_compact_block());
        }

        // Live Trade2 Comps (As-Is + Outcome)
        let _ = writeln!(out, "LIVE TRADE2 COMPS:");
        if let Some(ref c) = self.as_is_comps {
            write_comp_block(&mut out, c, cpd);
        } else if let Some(ref note) = self.comps_note {
            let _ = writeln!(out, "  As-Is: {note}");
        } else {
            let _ = writeln!(out, "  As-Is: none fetched");
        }
        if let Some(ref oc) = self.outcome_comps {
            write_comp_block(&mut out, oc, cpd);
        }

        // Deterministic Legal Moves (family-diverse selection + Catalysing Exaltation collapse)
        let (selected_moves, collapsed_catalyse) = select_prompt_legal_moves(&self.legal_moves);
        let _ = writeln!(out, "LEGAL MOVES ({} total):", self.legal_moves.len());
        for mv in &selected_moves {
            let omen_part = if mv.omen.is_empty() || mv.omen.starts_with("NONE") {
                String::new()
            } else {
                format!(" [Omen: {}]", mv.omen)
            };
            let _ = writeln!(
                out,
                "  - {} | Cost {}{} -> {}",
                mv.compact_label(),
                fmt_cost(mv.step_cost_d, cpd),
                omen_part,
                mv.outcome_summary
            );
        }
        let omitted = self.legal_moves.len().saturating_sub(selected_moves.len());
        if omitted > 0 {
            if collapsed_catalyse > 0 {
                let _ = writeln!(
                    out,
                    "  (+{omitted} more legal moves omitted, incl. {collapsed_catalyse} Catalysing Exaltation variants)"
                );
            } else {
                let _ = writeln!(out, "  (+{omitted} more legal moves omitted)");
            }
        }

        if !self.illegal_reasons.is_empty() {
            let _ = writeln!(out, "BLOCKED / ILLEGAL (NEVER RECOMMEND):");
            for r in &self.illegal_reasons {
                let _ = writeln!(out, "  - {}: {}", r.category, r.reason);
            }
        }

        // In-Context Memory
        if !self.recent_sales.is_empty() {
            let _ = writeln!(out, "RECENT SLOT SALES (trades.jsonl):");
            for s in &self.recent_sales {
                let date = s.ts_utc.get(..10).unwrap_or(&s.ts_utc);
                let _ = writeln!(out, "  - {date}: {} sold {}", s.item_name, s.price_label);
            }
        }
        if !self.slot_lessons.is_empty() {
            let _ = writeln!(out, "ACTIVE SLOT LESSONS (craft_lessons.json):");
            for l in &self.slot_lessons {
                let _ = writeln!(out, "  - [{}] {}", l.slot, l.lesson);
            }
        }
        if !self.playbook_hits.is_empty() {
            let _ = writeln!(out, "PLAYBOOK ({}):", self.item.slot_key);
            for p in &self.playbook_hits {
                let extra = if !p.note.is_empty() {
                    &p.note
                } else {
                    &p.exit_summary
                };
                let _ = writeln!(out, "  - [{}] {}: {}", p.verdict, p.title, extra);
            }
        }

        out
    }
}

fn move_action_family(kind: &str) -> &'static str {
    match kind {
        "STOP" => "STOP",
        "WHITTLE" | "WHITTLE_P" | "WHITTLE_G" | "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
            "WHITTLE"
        }
        "CHAOS_1C" | "CHAOS_LOOP" | "ERASURE_P" | "ERASURE_S" => "CHAOS",
        "ANNUL" | "ANNUL_P" | "ANNUL_S" => "ANNUL",
        "VOID_FLUX" | "BLAZING_FLUX" | "CHILLING_FLUX" | "CRACKLING_FLUX" => "FLUX",
        "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" | "GNAWED_RIB_P"
        | "GNAWED_RIB_S" | "LORD_DESEC" | "UNVEIL_NO_ECHO" | "UNVEIL_ECHO" | "OMEN_LIGHT" => {
            "DESEC"
        }
        "EXALT_P" | "EXALT_S" | "EXALT_P2" | "EXALT_S2" | "CATALYSE_P" | "CATALYSE_S" => "EXALT",
        "HIDE_1" | "HIDE_35" | "HIDE_50" | "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50"
        | "HIDE_2X_P" | "HIDE_2X_S" | "ELDRA" | "UPGRADE_FM" | "UNVEIL_FM" => "FORGEMARK",
        "FRACTURE" => "FRACTURE",
        "ESSENCE_RARE"
        | "ESSENCE_RARE_CROSS_P"
        | "ESSENCE_RARE_CROSS_S"
        | "G_ESSENCE"
        | "HORROR"
        | "PE_BATTLE"
        | "PE_SORCERY"
        | "SOV_ALLOY" => "ESSENCE",
        "SOCKET_ASTRID" => "SOCKET",
        "TRANSMUTE" | "AUGMENT" | "REGAL" | "ALCHEMY" => "UPGRADE",
        _ => "OTHER",
    }
}

/// Select up to [`MAX_PROMPT_LEGAL_MOVES`] legal moves while:
/// 1. Collapsing repeated `Omen of Catalysing Exaltation` (`CATALYSE_P`/`CATALYSE_S`) variants
///    to at most 1 per side so they never flood the prompt.
/// 2. Guaranteeing representation from every distinct PoE2 1.0 action family present
///    (`STOP`, `WHITTLE` incl. `WHITTLE_ERASURE_P/S`, `CHAOS` incl. Greater/Perfect Chaos,
///    `FLUX`, `DESEC` incl. `LORD_DESEC`, `ANNUL`, `EXALT`, `FORGEMARK`, `FRACTURE`, `ESSENCE`,
///    `UPGRADE`) before filling remaining slots by ascending step cost.
fn select_prompt_legal_moves(moves: &[BriefLegalMove]) -> (Vec<&BriefLegalMove>, usize) {
    let mut filtered: Vec<&BriefLegalMove> = Vec::with_capacity(moves.len());
    let mut seen_cat_p = false;
    let mut seen_cat_s = false;
    let mut collapsed_catalyse = 0usize;

    for mv in moves {
        if mv.kind == "CATALYSE_P" {
            if seen_cat_p {
                collapsed_catalyse += 1;
                continue;
            }
            seen_cat_p = true;
        } else if mv.kind == "CATALYSE_S" {
            if seen_cat_s {
                collapsed_catalyse += 1;
                continue;
            }
            seen_cat_s = true;
        }
        filtered.push(mv);
    }

    if filtered.len() <= MAX_PROMPT_LEGAL_MOVES {
        return (filtered, collapsed_catalyse);
    }

    let mut picked_idx: Vec<usize> = Vec::with_capacity(MAX_PROMPT_LEGAL_MOVES);
    let mut picked_flags = vec![false; filtered.len()];
    let mut pick_first = |pred: &dyn Fn(&BriefLegalMove) -> bool| -> bool {
        if picked_idx.len() >= MAX_PROMPT_LEGAL_MOVES {
            return false;
        }
        if let Some((idx, _)) = filtered
            .iter()
            .enumerate()
            .find(|&(i, m)| !picked_flags[i] && pred(m))
        {
            picked_flags[idx] = true;
            picked_idx.push(idx);
            true
        } else {
            false
        }
    };

    // Pass 1: reserve core 1.0 action families (incl. WHITTLE_P/G/ERASURE_P/S, Greater/Perfect
    // Chaos, Void Flux, Abyssal Lord Desecration, Annul) BEFORE multiple Essences fill the 14 slots!
    pick_first(&|m| m.kind == "STOP");
    for kind in [
        "WHITTLE_P",
        "WHITTLE_G",
        "WHITTLE_ERASURE_P",
        "WHITTLE_ERASURE_S",
    ] {
        pick_first(&|m| m.kind == kind);
    }
    pick_first(&|m| m.kind == "CHAOS_1C" && m.name.to_ascii_lowercase().contains("greater"));
    pick_first(&|m| m.kind == "CHAOS_1C" && m.name.to_ascii_lowercase().contains("perfect"));
    pick_first(&|m| move_action_family(&m.kind) == "CHAOS");
    if !pick_first(&|m| m.kind == "VOID_FLUX") {
        pick_first(&|m| move_action_family(&m.kind) == "FLUX");
    }
    pick_first(&|m| m.kind == "LORD_DESEC");
    for fam in [
        "DESEC", "ANNUL", "EXALT", "FORGEMARK", "FRACTURE", "ESSENCE", "SOCKET", "UPGRADE",
    ] {
        pick_first(&|m| move_action_family(&m.kind) == fam);
    }

    // Pass 2a: fill non-Essence moves first (and at most 3 total ESSENCE_RARE* moves) so high-leverage
    // non-Essence moves (Annul, Erasure, Forgemark, Desecrate) aren't crowded out by 4+ Essences.
    let mut essence_picked = picked_idx
        .iter()
        .filter(|&&i| {
            matches!(
                filtered[i].kind.as_str(),
                "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
            )
        })
        .count();
    for (idx, mv) in filtered.iter().enumerate() {
        if picked_idx.len() >= MAX_PROMPT_LEGAL_MOVES {
            break;
        }
        if picked_flags[idx] {
            continue;
        }
        if matches!(
            mv.kind.as_str(),
            "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
        ) {
            if essence_picked >= 3 {
                continue;
            }
            essence_picked += 1;
        }
        picked_flags[idx] = true;
        picked_idx.push(idx);
    }

    // Pass 2b: if slots remain, fill any remaining moves in ascending cost order
    for (idx, _) in filtered.iter().enumerate() {
        if picked_idx.len() >= MAX_PROMPT_LEGAL_MOVES {
            break;
        }
        if !picked_flags[idx] {
            picked_flags[idx] = true;
            picked_idx.push(idx);
        }
    }

    // Preserve deterministic display order (STOP first, then ascending cost)
    picked_idx.sort_unstable();
    let out = picked_idx.into_iter().map(|i| filtered[i]).collect();
    (out, collapsed_catalyse)
}

fn write_comp_block(out: &mut String, c: &BriefCompSummary, cpd: f64) {
    let head = match &c.move_tested {
        Some(mv) => format!("{} ({mv})", c.label),
        None => c.label.clone(),
    };
    let floor_s = fmt_opt_cost(c.floor_div, cpd);
    let med_s = fmt_opt_cost(c.median_div, cpd);
    let cache_tag = if c.stale {
        "stale-cached"
    } else if c.from_cache {
        "cached"
    } else {
        "live"
    };
    let filters = if c.query_summary.is_empty() {
        "base".to_string()
    } else {
        c.query_summary.join(", ")
    };
    let _ = writeln!(
        out,
        "  {head}: n={} ({} fetched, {cache_tag}) | Floor {floor_s} | Med {med_s} | Filters: {filters}",
        c.total_matches, c.comp_count
    );
    for (idx, l) in c.listings.iter().take(MAX_PROMPT_COMP_LISTINGS).enumerate() {
        let _ = write!(out, "    #{}: {}", idx + 1, l.price_label);
        if !l.age_label.is_empty() {
            let _ = write!(out, " ({})", l.age_label);
        }
        let _ = writeln!(out, " | {} | {}", l.base_type, l.key_stats);
    }
    if !c.trade_url.is_empty() {
        let _ = writeln!(out, "    URL: {}", c.trade_url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{PLAYBOOK_FILENAME, trades_path_in_league_dir};
    use crate::trades::{TRADES_SCHEMA_VERSION, TradeSource, append_trade_records_dedup};
    use std::sync::atomic::{AtomicU64, Ordering};

    static BRIEF_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let n = BRIEF_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-brief-test-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const SAMPLE_FOCUS: &str = "\
Item Class: Foci
Rarity: Rare
Sorrow Weaver
Druidic Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
+82 to maximum Mana (fractured)
85% increased Energy Shield
+49 to maximum Energy Shield (desecrated)
+36% to Cold Resistance
+32% to Fire Resistance
35% reduced Attribute Requirements
--------
Fractured Item";

    #[test]
    fn craft_brief_captures_flags_legal_moves_lessons_ttl_sales_and_prompt() {
        let tmp = TestDir::new("full");
        let lg_dir = tmp.0.clone();

        // 1) Write craft_lessons.json with 1 active matching, 1 expired matching, 1 active other slot
        let lessons_json = serde_json::json!([
            {
                "id": "focus-es-1",
                "slot": "Focus",
                "lesson": "Focuses under 320 projected ES rarely sell above 20c without +1 Minion or +2 Spell.",
                "expires_utc": "2099-01-01T00:00:00Z",
                "patch": "1.0"
            },
            {
                "id": "focus-expired",
                "slot": "Focus",
                "lesson": "Old expired lesson should be ignored.",
                "expires_utc": "2020-01-01T00:00:00Z",
                "patch": "0.4"
            },
            {
                "id": "boots-only",
                "slot": "Boots (INT)",
                "lesson": "35% MS requires ilvl 82+.",
                "expires_utc": "2099-01-01T00:00:00Z",
                "patch": "1.0"
            },
            {
                "id": "global-rule",
                "slot": "all",
                "lesson": "Never recommend Greater Essences on Rare items.",
                "expires_utc": "2099-01-01T00:00:00Z",
                "patch": "1.0"
            }
        ]);
        fs::write(
            craft_lessons_path(&lg_dir),
            serde_json::to_string_pretty(&lessons_json).unwrap(),
        )
        .unwrap();

        // 2) Write trades.jsonl with 2 Focus sales, 1 Focus buy (ignored), 1 Boots sale (ignored)
        let trades = vec![
            TradeRecord {
                schema_version: TRADES_SCHEMA_VERSION,
                id: "t1".into(),
                ts_utc: "2026-12-18T10:00:00Z".into(),
                side: TradeSide::Sell,
                source: TradeSource::Merchant,
                player: "BuyerA".into(),
                item_name: "Grim Ward Druidic Focus".into(),
                item_qty: 1,
                price_amount: 15.0,
                price_currency: "chaos".into(),
                div_value: 0.65,
                chaos_per_div_at_time: 23.0,
                ex_per_div_at_time: 260.0,
                duration_secs: None,
                raw_line: String::new(),
            },
            TradeRecord {
                schema_version: TRADES_SCHEMA_VERSION,
                id: "t2".into(),
                ts_utc: "2026-12-19T01:00:00Z".into(),
                side: TradeSide::Sell,
                source: TradeSource::Merchant,
                player: "BuyerB".into(),
                item_name: "Victory Call Tasalian Focus".into(),
                item_qty: 1,
                price_amount: 4.0,
                price_currency: "divine".into(),
                div_value: 4.0,
                chaos_per_div_at_time: 23.0,
                ex_per_div_at_time: 260.0,
                duration_secs: None,
                raw_line: String::new(),
            },
            TradeRecord {
                schema_version: TRADES_SCHEMA_VERSION,
                id: "t3".into(),
                ts_utc: "2026-12-19T02:00:00Z".into(),
                side: TradeSide::Buy,
                source: TradeSource::Whisper,
                player: "SellerC".into(),
                item_name: "Base Druidic Focus".into(),
                item_qty: 1,
                price_amount: 5.0,
                price_currency: "chaos".into(),
                div_value: 0.2,
                chaos_per_div_at_time: 23.0,
                ex_per_div_at_time: 260.0,
                duration_secs: None,
                raw_line: String::new(),
            },
            TradeRecord {
                schema_version: TRADES_SCHEMA_VERSION,
                id: "t4".into(),
                ts_utc: "2026-12-19T03:00:00Z".into(),
                side: TradeSide::Sell,
                source: TradeSource::Merchant,
                player: "BuyerD".into(),
                item_name: "Storm Stride Sekhema Sandals".into(),
                item_qty: 1,
                price_amount: 12.0,
                price_currency: "divine".into(),
                div_value: 12.0,
                chaos_per_div_at_time: 23.0,
                ex_per_div_at_time: 260.0,
                duration_secs: None,
                raw_line: String::new(),
            },
        ];
        append_trade_records_dedup(&trades_path_in_league_dir(&lg_dir), &trades).unwrap();

        // 3) Write morning_craft_playbook.json with Focus TRAP & Boots GO
        let pb_json = serde_json::json!({
            "updated_utc": "2026-12-19T00:00:00Z",
            "league": "Conquerors of Wraeclast",
            "strategies": [
                {
                    "id": "focus_trap",
                    "title": "Low-ES Focus Chaos Reroll",
                    "verdict": "TRAP",
                    "slot": "Focus",
                    "ev_div": -2.5,
                    "notes": "Never whittle sub-300 ES focuses."
                },
                {
                    "id": "boots_go",
                    "title": "35% MS Boots Horror",
                    "verdict": "GO",
                    "slot": "Boots (INT)",
                    "ev_div": 12.0
                }
            ]
        });
        fs::write(
            lg_dir.join(PLAYBOOK_FILENAME),
            serde_json::to_string_pretty(&pb_json).unwrap(),
        )
        .unwrap();

        let mut engine = CraftSolverEngine::load_optional(None, None);
        let opts = CraftBriefOptions::offline("Conquerors of Wraeclast", lg_dir);
        let brief = build_craft_brief(SAMPLE_FOCUS, &mut engine, &opts).expect("build brief");

        assert_eq!(brief.schema_version, CRAFT_BRIEF_SCHEMA_VERSION);
        assert_eq!(brief.item.name, "Sorrow Weaver");
        assert_eq!(brief.item.base_type, "Druidic Focus");
        assert_eq!(brief.item.slot_key, "Focus");
        assert_eq!(brief.item.ilvl, 81);
        assert!(brief.item.flags.fractured);
        assert!(brief.item.flags.desecrated);
        assert!(!brief.item.flags.corrupted);
        assert_eq!(brief.item.flags.crafted_mod_cap, 1);
        assert!(!brief.legal_moves.is_empty());
        assert!(
            brief
                .illegal_reasons
                .iter()
                .any(|r| r.category.contains("Forgemarks")),
            "fractured item should block Forgemarks"
        );
        assert!(
            brief
                .illegal_reasons
                .iter()
                .any(|r| r.category.contains("Desecration")),
            "desecrated item should block Desecration"
        );

        // Slot lessons TTL + slot filter
        assert_eq!(brief.slot_lessons.len(), 2);
        assert!(brief.slot_lessons.iter().any(|l| l.id == "focus-es-1"));
        assert!(brief.slot_lessons.iter().any(|l| l.id == "global-rule"));
        assert!(!brief.slot_lessons.iter().any(|l| l.id == "focus-expired"));
        assert!(!brief.slot_lessons.iter().any(|l| l.id == "boots-only"));

        // Recent slot sales (newest first, Focus sells only)
        assert_eq!(brief.recent_sales.len(), 2);
        assert_eq!(brief.recent_sales[0].item_name, "Victory Call Tasalian Focus");
        assert_eq!(brief.recent_sales[0].price_label, "4d");
        assert_eq!(brief.recent_sales[1].item_name, "Grim Ward Druidic Focus");
        assert_eq!(brief.recent_sales[1].price_label, "15c");

        // Playbook match
        assert_eq!(brief.playbook_hits.len(), 1);
        assert_eq!(brief.playbook_hits[0].verdict, "TRAP");

        // Compact prompt sanity
        let prompt = brief.to_compact_prompt();
        assert!(prompt.contains("Sorrow Weaver (Druidic Focus)"));
        assert!(prompt.contains("fractured=true"));
        assert!(prompt.contains("desecrated=true"));
        assert!(prompt.contains("LEGAL MOVES"));
        assert!(prompt.contains("BLOCKED / ILLEGAL"));
        assert!(prompt.contains("Victory Call Tasalian Focus"));
        assert!(prompt.contains("Low-ES Focus Chaos Reroll"));
        assert!(prompt.lines().count() <= 80, "prompt should stay compact");
    }

    #[test]
    fn slot_matches_prevents_quarterstaff_staff_and_crossbow_bow_collisions() {
        assert!(!slot_matches("Staff", "Quarterstaff"));
        assert!(!slot_matches("Quarterstaff", "Staff"));
        assert!(!slot_matches("Bow", "Crossbow"));
        assert!(!slot_matches("Crossbow", "Bow"));
        assert!(slot_matches("Quarterstaff", "Quarterstaff"));
        assert!(slot_matches("Boots", "Boots (INT)"));
        assert!(slot_matches("all", "Quarterstaff"));
    }

    #[test]
    fn live_comp_input_uses_projected_q20_iron_es_unless_corrupted() {
        let engine = CraftSolverEngine::load_optional(None, None);
        let uncorrupted = "\
Item Class: Foci
Rarity: Rare
Eagle Weaver
Tasalian Focus
--------
Energy Shield: 310 (augmented)
--------
Item Level: 82
--------
+88 to maximum Energy Shield
85% increased Energy Shield
+1 to Level of all Minion Skills (desecrated)
+40% to Fire Resistance
+38% to Cold Resistance";
        let parsed = engine.parse_item(uncorrupted).unwrap();
        let inp = live_comp_input_from_parsed(&parsed, "Conquerors of Wraeclast");
        assert!(!inp.corrupted);
        assert!(
            inp.es > 350.0,
            "uncorrupted Focus must project Q20+Iron ES (>350), got {}",
            inp.es
        );

        let corrupted_txt = format!("{uncorrupted}\n--------\nCorrupted");
        let parsed_corr = engine.parse_item(&corrupted_txt).unwrap();
        let inp_corr = live_comp_input_from_parsed(&parsed_corr, "Conquerors of Wraeclast");
        assert!(inp_corr.corrupted);
        assert_eq!(inp_corr.es, 310.0, "corrupted Focus must use exact observed ES");
    }

    #[test]
    fn prompt_legal_moves_collapses_catalyse_keeps_whittle_and_hides_none_omen_prefix() {
        let mut moves = vec![BriefLegalMove {
            kind: "STOP".into(),
            name: "Sell As-Is".into(),
            omen: "NONE".into(),
            outcome_summary: "Sell as-is".into(),
            step_cost_d: 0.0,
            step_cost_c: 0.0,
        }];
        for i in 0..12 {
            moves.push(BriefLegalMove {
                kind: "CATALYSE_S".into(),
                name: format!("Catalysing Exalt #{i}"),
                omen: "Omen of Catalysing Exaltation".into(),
                outcome_summary: "Roll Suffix".into(),
                step_cost_d: 0.1 + i as f64 * 0.01,
                step_cost_c: 2.0,
            });
        }
        moves.push(BriefLegalMove {
            kind: "ESSENCE_RARE".into(),
            name: "Perfect Essence of Sorcery".into(),
            omen: "NONE (3/3 Suffixes full)".into(),
            outcome_summary: "[Suffix] +2 to Level of all Spell Skills".into(),
            step_cost_d: 0.5,
            step_cost_c: 11.0,
        });
        moves.push(BriefLegalMove {
            kind: "WHITTLE_P".into(),
            name: "Omen of Whittling + Perfect Chaos".into(),
            omen: "Omen of Whittling".into(),
            outcome_summary: "Remove lowest ilvl mod".into(),
            step_cost_d: 8.5,
            step_cost_c: 191.0,
        });
        moves.push(BriefLegalMove {
            kind: "FRACTURE".into(),
            name: "Fracturing Orb".into(),
            omen: "NONE".into(),
            outcome_summary: "Fracture 1 random mod".into(),
            step_cost_d: 12.0,
            step_cost_c: 270.0,
        });

        let (selected, collapsed) = select_prompt_legal_moves(&moves);
        assert_eq!(collapsed, 11);
        assert!(selected.iter().any(|m| m.kind == "WHITTLE_P"));
        assert!(selected.iter().any(|m| m.kind == "FRACTURE"));
        assert!(selected.iter().any(|m| m.kind == "ESSENCE_RARE"));

        let brief = CraftBrief {
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            legal_moves: moves,
            ..Default::default()
        };
        let prompt = brief.to_compact_prompt();
        assert!(
            !prompt.contains("[Omen: NONE"),
            "prompt must never print [Omen: NONE ...]:\n{prompt}"
        );
    }

    #[test]
    fn round2_whittle_priority_keeper_guard_no_dup_life_and_reserved_whittle_slots() {
        use poe2_craft_solver::{LegalMoveInfo, ParsedMod};

        // 1) Eagle Weaver: S T5 i11 Spell Crit must beat Perfect Essence of Alacrity for outcome_comps
        let mut eagle = ParsedItem {
            slot_key: "Focus".into(),
            base_type: "Tasalian Focus".into(),
            ilvl: 82,
            energy_shield: 360,
            ..Default::default()
        };
        eagle.mods = vec![
            ParsedMod {
                side: "prefix".into(),
                tier: 1,
                ilvl: 74,
                text: "+105 to maximum Energy Shield".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "prefix".into(),
                tier: 2,
                ilvl: 65,
                text: "90% increased Energy Shield".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "prefix".into(),
                tier: 1,
                ilvl: 65,
                text: "+1 to Level of all Minion Skills".into(),
                desecrated: true,
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 2,
                ilvl: 60,
                text: "+39% to Fire Resistance".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 2,
                ilvl: 60,
                text: "+38% to Cold Resistance".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 5,
                ilvl: 11,
                text: "19% increased Critical Hit Chance for Spells".into(),
                is_good: false,
                ..Default::default()
            },
        ];
        let as_is = live_comp_input_from_parsed(&eagle, "Conquerors of Wraeclast");
        let built = build_live_comp_search_query(&as_is);
        let report = LegalMovesReport {
            item_name: "Eagle Weaver".into(),
            base_type: "Tasalian Focus".into(),
            slot_key: "Focus".into(),
            slot_id: poe2_craft_solver::state::SLOT_FOCUS,
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 20,
            sockets: 1,
            corrupted: false,
            prefixes: 3,
            suffixes: 3,
            max_prefixes: 3,
            max_suffixes: 3,
            has_crafted: false,
            has_fractured: false,
            has_desecrated: true,
            chaos_per_div: 22.5,
            finishing_cost: Default::default(),
            sell_as_is_ev_d: 25.0,
            comp_confidence: Default::default(),
            local_k_comps: 0,
            knn_median_div: None,
            legal_moves: vec![
                LegalMoveInfo {
                    kind: "ESSENCE_RARE".into(),
                    name: "Perfect Essence of Alacrity".into(),
                    omen: "NONE (3/3 Suffixes full)".into(),
                    outcome_summary: "[Suffix] (21—25)% increased Cast Speed".into(),
                    step_cost_d: 0.4,
                    step_cost_c: 9.0,
                    ev_1step_d: 10.0,
                    net_gain_d: 0.0,
                },
                LegalMoveInfo {
                    kind: "WHITTLE_P".into(),
                    name: "Omen of Whittling + Perfect Chaos (targets S i11)".into(),
                    omen: "Omen of Whittling".into(),
                    outcome_summary: "Remove 1 mod & roll replacement (ilvl>=50)".into(),
                    step_cost_d: 8.5,
                    step_cost_c: 191.0,
                    ev_1step_d: 45.0,
                    net_gain_d: 11.5,
                },
            ],
            illegal_reasons: Vec::new(),
        };
        let (mv_name, is_ess, _sim) =
            select_outcome_comp_candidate(&eagle, &as_is, &built.query_hash, &report, 10)
                .expect("expected Whittle outcome comp candidate");
        assert!(!is_ess, "Whittle must beat Essence on i11 dead Spell Crit");
        assert!(
            mv_name.contains("Whittling"),
            "expected Whittling candidate, got {mv_name}"
        );

        // 2) Armageddon Band: T1 i18 keeper Minion AS must NEVER be Whittled
        let mut ring = ParsedItem {
            slot_key: "Ring".into(),
            base_type: "Unset Ring".into(),
            ilvl: 82,
            ..Default::default()
        };
        ring.mods = vec![
            ParsedMod {
                side: "prefix".into(),
                tier: 2,
                ilvl: 54,
                text: "+82 to maximum Life".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 1,
                ilvl: 18,
                text: "Minions have 9% increased Attack and Cast Speed".into(),
                is_good: true,
                ..Default::default()
            },
        ];
        let ring_in = live_comp_input_from_parsed(&ring, "Conquerors of Wraeclast");
        let ring_built = build_live_comp_search_query(&ring_in);
        assert!(
            select_whittle_outcome_candidate(&ring, &ring_in, &ring_built.query_hash, &report, 45)
                .is_none(),
            "must NEVER Whittle a T1 keeper mod (i18 Minion AS)"
        );

        // 3) Dead prefix on a Life ring must NOT duplicate `+90 to maximum Life`
        let mut ring_dead_p = ring.clone();
        ring_dead_p.mods.push(ParsedMod {
            side: "prefix".into(),
            tier: 6,
            ilvl: 10,
            text: "+12 to Light Radius".into(),
            is_good: false,
            ..Default::default()
        });
        let rd_in = live_comp_input_from_parsed(&ring_dead_p, "Conquerors of Wraeclast");
        let rd_built = build_live_comp_search_query(&rd_in);
        if let Some((lbl, sim)) = select_whittle_outcome_candidate(
            &ring_dead_p,
            &rd_in,
            &rd_built.query_hash,
            &report,
            45,
        ) {
            assert!(!lbl.contains("hit Life"), "must not duplicate Life: {lbl}");
            let life_lines = sim
                .mods
                .iter()
                .filter(|m| m.to_ascii_lowercase().contains("to maximum life"))
                .count();
            assert_eq!(life_lines, 1, "Life must not be double-stacked: {:?}", sim.mods);
        }

        // 4) Low-impact / un-omened Alloy & caster ManaEff on Quarterstaff are skipped
        assert!(is_low_impact_or_mismatched_essence(
            "(15—20)% increased Physical Damage+(7—10) to all Attributes",
            "NONE",
            true
        ));
        assert!(is_low_impact_or_mismatched_essence(
            "(15—20)% increased Physical Damage+(7—10) to all Attributes",
            "Omen of Sinistral Crystallisation",
            true
        ));
        assert!(is_low_impact_or_mismatched_essence(
            "(18—22)% increased Mana Cost Efficiency",
            "Omen of Dextral Crystallisation",
            true
        ));

        // 5) P1-2: Both WHITTLE_P and WHITTLE_G reserved even with 12x ESSENCE_RARE
        let mut many_moves = vec![BriefLegalMove {
            kind: "STOP".into(),
            name: "Sell As-Is".into(),
            omen: "NONE".into(),
            outcome_summary: "Sell as-is".into(),
            step_cost_d: 0.0,
            step_cost_c: 0.0,
        }];
        for i in 0..14 {
            many_moves.push(BriefLegalMove {
                kind: "ESSENCE_RARE".into(),
                name: format!("Essence #{i}"),
                omen: "NONE (3/3 Suffixes full)".into(),
                outcome_summary: "[Suffix] mod".into(),
                step_cost_d: 0.2 + i as f64 * 0.05,
                step_cost_c: 5.0,
            });
        }
        many_moves.push(BriefLegalMove {
            kind: "WHITTLE_G".into(),
            name: "Omen of Whittling + Greater Chaos".into(),
            omen: "Omen of Whittling".into(),
            outcome_summary: "Remove lowest mod".into(),
            step_cost_d: 6.0,
            step_cost_c: 135.0,
        });
        many_moves.push(BriefLegalMove {
            kind: "WHITTLE_P".into(),
            name: "Omen of Whittling + Perfect Chaos".into(),
            omen: "Omen of Whittling".into(),
            outcome_summary: "Remove lowest mod".into(),
            step_cost_d: 9.0,
            step_cost_c: 202.0,
        });
        let (sel, _) = select_prompt_legal_moves(&many_moves);
        assert!(sel.iter().any(|m| m.kind == "WHITTLE_P"), "WHITTLE_P must be reserved");
        assert!(sel.iter().any(|m| m.kind == "WHITTLE_G"), "WHITTLE_G must be reserved");

        // 6) P2 Polish: Eagle Weaver produces multiple distinct Whittle replacement fallbacks
        //    (Chaos Res -> Int -> Cast Speed) and annotates second-lowest mod ilvl for re-whittling
        let whittle_cands =
            select_whittle_outcome_candidates(&eagle, &as_is, &built.query_hash, &report, 30, true);
        assert!(
            whittle_cands.len() >= 2,
            "expected >=2 Whittle fallback candidates for thin-comp broadening, got {:?}",
            whittle_cands.iter().map(|(l, _)| l).collect::<Vec<_>>()
        );
        assert!(whittle_cands[0].0.contains("Chaos Res"));
        assert!(whittle_cands[1].0.contains("Int"));

        let annotated = annotate_whittle_rewhittle_note(
            &eagle.mods,
            "Omen of Whittling + Perfect Chaos (targets S i11)",
        );
        assert!(
            annotated.contains("targets S i11; next-lowest i60 -> any <i60 miss stays re-whittleable!"),
            "expected second-lowest ilvl annotation, got: {annotated}"
        );
    }

    #[test]
    fn gale_song_open_prefix_two_hand_sword_uses_twosword_category_and_never_queries_impossible_resists() {
        use poe2_craft_solver::{LegalMoveInfo, ParsedMod};

        let mut gale = ParsedItem {
            item_class: "Two Hand Swords".into(),
            slot_key: "Two-Hand Sword".into(),
            name: "Gale Song".into(),
            base_type: "Holy Longsword".into(),
            ilvl: 81,
            phys_dps: 322.0,
            total_dps: 322.0,
            ..Default::default()
        };
        gale.mods = vec![
            ParsedMod {
                side: "prefix".into(),
                tier: 3,
                ilvl: 65,
                text: "61% increased Physical Damage + +140 to Accuracy Rating".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "prefix".into(),
                tier: 4,
                ilvl: 46,
                text: "111% increased Physical Damage".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 6,
                ilvl: 1,
                text: "10% increased Critical Hit Chance".into(),
                is_good: false,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 3,
                ilvl: 55,
                text: "+26 to Dexterity".into(),
                is_good: true,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".into(),
                tier: 5,
                ilvl: 20,
                text: "Causes 37% increased Stun Buildup".into(),
                is_good: false,
                ..Default::default()
            },
        ];

        let as_is = live_comp_input_from_parsed(&gale, "Conquerors of Wraeclast");
        let built = build_live_comp_search_query(&as_is);
        assert_eq!(
            built.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "weapon.twosword"
        );

        let report = LegalMovesReport {
            item_name: "Gale Song".into(),
            base_type: "Holy Longsword".into(),
            slot_key: "Two-Hand Sword".into(),
            slot_id: poe2_craft_solver::state::SLOT_SWORD,
            rarity: "Rare".into(),
            ilvl: 81,
            quality: 0,
            sockets: 0,
            corrupted: false,
            prefixes: 2,
            suffixes: 3,
            max_prefixes: 3,
            max_suffixes: 3,
            has_crafted: false,
            has_fractured: false,
            has_desecrated: false,
            chaos_per_div: 20.0,
            finishing_cost: Default::default(),
            sell_as_is_ev_d: 0.05,
            comp_confidence: Default::default(),
            local_k_comps: 0,
            knn_median_div: None,
            legal_moves: vec![
                LegalMoveInfo {
                    kind: "RIB_P".into(),
                    name: "[NO Omen] Preserved Jawbone (Desecrate Prefix)".into(),
                    omen: "NONE".into(),
                    outcome_summary: "Desecrate open Prefix".into(),
                    step_cost_d: 0.02,
                    step_cost_c: 0.4,
                    ev_1step_d: 0.1,
                    net_gain_d: 0.03,
                },
                LegalMoveInfo {
                    kind: "ESSENCE_RARE".into(),
                    name: "[NO Omen — 3/3 S full] Perfect Essence of Battle".into(),
                    omen: "NONE (3/3 Suffixes full)".into(),
                    outcome_summary: "[Suffix] +3 to Level of all Attack Skills".into(),
                    step_cost_d: 0.2,
                    step_cost_c: 4.0,
                    ev_1step_d: 0.5,
                    net_gain_d: 0.25,
                },
                LegalMoveInfo {
                    kind: "WHITTLE_P".into(),
                    name: "Omen of Whittling + Perfect Chaos (targets S i1) [WARN: opp side open!]".into(),
                    omen: "Omen of Whittling".into(),
                    outcome_summary: "Remove lowest ilvl mod".into(),
                    step_cost_d: 8.5,
                    step_cost_c: 170.0,
                    ev_1step_d: 1.0,
                    net_gain_d: -7.5,
                },
            ],
            illegal_reasons: Vec::new(),
        };

        // 1) Whittle candidates on a Two-Hand Sword must NEVER suggest ChaosRes / EleRes / CastSpeed
        let whittle_cands =
            select_whittle_outcome_candidates(&gale, &as_is, &built.query_hash, &report, 30, false);
        assert!(!whittle_cands.is_empty(), "expected weapon-legal Whittle candidates");
        for (lbl, sim) in &whittle_cands {
            let q = build_live_comp_search_query(sim);
            assert_eq!(
                q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
                "weapon.twosword"
            );
            assert!(
                !lbl.contains("Chaos Res") && !lbl.contains("Cold Res") && !lbl.contains("Cast Speed"),
                "attack weapon Whittle must never suggest Armour/Caster mods: {lbl}"
            );
            assert!(
                !q.filter_summary.iter().any(|s| s.contains("ChaosRes") || s.contains("EleRes")),
                "attack weapon Whittle query must never filter on ChaosRes/EleRes: {:?}",
                q.filter_summary
            );
        }

        // 2) Because P=2/3 (opposite side open!), select_outcome_comp_candidates must NOT jump
        //    to risky [WARN: opp side open!] Whittle ahead of deterministic Perfect Essence of Battle
        let (mv_name, is_ess, sim) =
            select_outcome_comp_candidate(&gale, &as_is, &built.query_hash, &report, 50)
                .expect("expected outcome candidate");
        assert!(is_ess, "expected Perfect Essence of Battle before opp-side-open Whittle, got {mv_name}");
        assert!(mv_name.contains("Perfect Essence of Battle"), "got {mv_name}");
        let sim_q = build_live_comp_search_query(&sim);
        assert_eq!(
            sim_q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "weapon.twosword"
        );
        assert!(sim_q.filter_summary.iter().any(|s| s == "+3 Attack"));

        // 3) When no Essences are legal (e.g. already crafted), open-Prefix physical weapon falls back
        //    to Preserved Jawbone DPS projection (+25% DPS) before opp-side-open Whittle
        let mut crafted_report = report.clone();
        crafted_report.has_crafted = true;
        crafted_report.legal_moves.retain(|m| m.kind != "ESSENCE_RARE");
        let (mv2, is_ess2, sim2) =
            select_outcome_comp_candidate(&gale, &as_is, &built.query_hash, &crafted_report, 50)
                .expect("expected Preserved Jawbone fallback");
        assert!(!is_ess2);
        assert!(mv2.contains("Preserved Jawbone"), "expected Preserved Jawbone fallback, got {mv2}");
        assert!(sim2.total_dps > as_is.total_dps, "Jawbone outcome should project higher weapon DPS");
    }

    #[test]
    fn poe2_1_0_compact_labels_and_prompt_selection_preserve_whittle_erasure_and_greater_chaos() {
        let mk_mv = |kind: &str, name: &str, omen: &str, cost_d: f64| BriefLegalMove {
            kind: kind.into(),
            name: name.into(),
            omen: omen.into(),
            outcome_summary: format!("Outcome for {kind}"),
            step_cost_d: cost_d,
            step_cost_c: cost_d * 22.5,
        };

        // 1) Crisp compact_label() formatting across all Pass 1-2 PoE2 1.0 action kinds
        let we_s = mk_mv(
            "WHITTLE_ERASURE_S",
            "Omen of Whittling + Dextral Erasure + Greater Chaos (snipes lowest S i11) [100% forced S]",
            "Omen of Whittling + Omen of Dextral Erasure",
            7.5,
        );
        assert_eq!(
            we_s.compact_label(),
            "Whittling + Dextral Erasure + Greater Chaos (snipes lowest S i11) [100% forced S]"
        );

        let we_p = mk_mv(
            "WHITTLE_ERASURE_P",
            "Omen of Whittling + Sinistral Erasure + Perfect Chaos (snipes lowest P i14) [WARN: S open!]",
            "Omen of Whittling + Omen of Sinistral Erasure",
            11.0,
        );
        assert_eq!(
            we_p.compact_label(),
            "Whittling + Sinistral Erasure + Perfect Chaos (snipes lowest P i14) [WARN: S open!]"
        );

        let greater_chaos = mk_mv(
            "CHAOS_1C",
            "Greater Chaos Orb (i35+, preserves 2-mod count)",
            "NONE",
            0.35,
        );
        assert_eq!(greater_chaos.compact_label(), "Greater Chaos (i35+)");

        let perfect_chaos = mk_mv(
            "CHAOS_1C",
            "Perfect Chaos Orb (i50+, preserves 2-mod count)",
            "NONE",
            2.2,
        );
        assert_eq!(perfect_chaos.compact_label(), "Perfect Chaos (i50+)");

        let regular_chaos = mk_mv(
            "CHAOS_1C",
            "Regular 1c Chaos Orb (preserves 2-mod count)",
            "NONE",
            0.04,
        );
        assert_eq!(regular_chaos.compact_label(), "Chaos Orb (1c)");

        let lord_desec = mk_mv(
            "LORD_DESEC",
            "Omen of the Sovereign (Ulaman) + Preserved Collarbone",
            "Omen of the Sovereign",
            1.8,
        );
        assert_eq!(lord_desec.compact_label(), "Omen of the Sovereign (Ulaman)");

        let void_flux = mk_mv(
            "VOID_FLUX",
            "Void Flux (converts 1 explicit Ele Res -> Chaos Res at same tier)",
            "NONE",
            1.2,
        );
        assert_eq!(void_flux.compact_label(), "Void Flux");

        let annul_p = mk_mv(
            "ANNUL_P",
            "Omen of Sinistral Annulment + Orb of Annulment (35.0c — removes 1 random Prefix)",
            "Omen of Sinistral Annulment",
            1.5,
        );
        assert_eq!(annul_p.compact_label(), "Sinistral Annul (Prefix)");

        let annul_s = mk_mv(
            "ANNUL_S",
            "Omen of Dextral Annulment + Orb of Annulment (35.0c — removes 1 random Suffix)",
            "Omen of Dextral Annulment",
            1.5,
        );
        assert_eq!(annul_s.compact_label(), "Dextral Annul (Suffix)");

        // 2) Prompt selection keeps WHITTLE_ERASURE_S, Greater/Perfect Chaos, VOID_FLUX, LORD_DESEC,
        //    and ANNUL_S even when 14 ESSENCE_RARE moves are cheaper!
        let mut moves = vec![mk_mv("STOP", "STOP & SELL AS-IS", "NONE", 0.0)];
        for i in 0..14 {
            moves.push(mk_mv(
                "ESSENCE_RARE",
                &format!("[NO Omen — 3/3 S full] Perfect Essence #{i}"),
                "NONE (3/3 Suffixes full)",
                0.10 + i as f64 * 0.01,
            ));
        }
        moves.push(greater_chaos);
        moves.push(perfect_chaos);
        moves.push(void_flux);
        moves.push(annul_s);
        moves.push(lord_desec);
        moves.push(we_s);

        let (selected, _) = select_prompt_legal_moves(&moves);
        assert!(
            selected.iter().any(|m| m.kind == "WHITTLE_ERASURE_S"),
            "WHITTLE_ERASURE_S must be preserved in prompt selection"
        );
        assert!(
            selected
                .iter()
                .any(|m| m.kind == "CHAOS_1C" && m.compact_label() == "Greater Chaos (i35+)"),
            "Greater Chaos must be preserved in prompt selection"
        );
        assert!(
            selected.iter().any(|m| m.kind == "VOID_FLUX"),
            "VOID_FLUX must be preserved in prompt selection"
        );
        assert!(
            selected.iter().any(|m| m.kind == "LORD_DESEC"),
            "LORD_DESEC must be preserved in prompt selection"
        );
        assert!(
            selected.iter().any(|m| m.kind == "ANNUL_S"),
            "ANNUL_S must be preserved in prompt selection"
        );

        let brief = CraftBrief {
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            legal_moves: moves,
            ..Default::default()
        };
        let prompt = brief.to_compact_prompt();
        assert!(
            prompt.contains("Whittling + Dextral Erasure + Greater Chaos (snipes lowest S i11) [100% forced S]"),
            "prompt must render WHITTLE_ERASURE_S compact label:\n{prompt}"
        );
        assert!(
            prompt.contains("Greater Chaos (i35+)"),
            "prompt must render Greater Chaos compact label:\n{prompt}"
        );
        assert!(
            prompt.contains("Omen of the Sovereign (Ulaman)"),
            "prompt must render LORD_DESEC compact label:\n{prompt}"
        );
        assert!(
            prompt.contains("Dextral Annul (Suffix)"),
            "prompt must render ANNUL_S compact label:\n{prompt}"
        );
    }

    #[test]
    fn lament_amulet_brief_header_honors_max_ps_2_of_2() {
        let tmp = TestDir::new("lament-amulet");
        let lament_txt = "\
Item Class: Amulets
Rarity: Rare
Blight Pendant
Lament Amulet
--------
Requires: Level 48
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
{ Prefix Modifier \"Marchioness'\" (Tier: 2) }
+43(43-46) to Spirit
{ Prefix Modifier \"Hopeful\" (Tier: 3) — Life }
3(3-4)% increased maximum Life
{ Fractured Suffix Modifier \"of Battle\" (Tier: 1) — Attack }
+3 to Level of all Melee Skills
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance
--------
Fractured Item";

        let mut engine = CraftSolverEngine::load_optional(None, None);
        let opts = CraftBriefOptions::offline("Conquerors of Wraeclast", tmp.0.clone());
        let brief = build_craft_brief(lament_txt, &mut engine, &opts).expect("build Lament brief");

        assert_eq!(brief.item.prefixes, 2);
        assert_eq!(brief.item.max_prefixes, 2, "Lament Amulet must cap max_prefixes at 2");
        assert_eq!(brief.item.suffixes, 2);
        assert_eq!(brief.item.max_suffixes, 3);

        let prompt = brief.to_compact_prompt();
        assert!(
            prompt.contains("P=2/2 S=2/3"),
            "Lament Amulet brief header must show P=2/2 S=2/3:\n{prompt}"
        );
        assert!(
            !prompt.contains("P=2/3"),
            "Lament Amulet brief header must NOT show P=2/3:\n{prompt}"
        );
    }

    #[test]
    fn attack_weapon_brief_shows_dps_instead_of_es() {
        let tmp = TestDir::new("attack-weapon");
        let sword_txt = "\
Item Class: Two Hand Swords
Rarity: Rare
Gale Song
Holy Longsword
--------
Physical Damage: 185-315 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.35
--------
Item Level: 81
--------
61% increased Physical Damage + +140 to Accuracy Rating
111% increased Physical Damage
+26 to Dexterity";

        let mut engine = CraftSolverEngine::load_optional(None, None);
        let opts = CraftBriefOptions::offline("Conquerors of Wraeclast", tmp.0.clone());
        let brief = build_craft_brief(sword_txt, &mut engine, &opts).expect("build sword brief");

        assert!(brief.item.total_dps > 300.0, "expected sword DPS > 300, got {}", brief.item.total_dps);
        assert_eq!(brief.item.current_es, 0);
        assert_eq!(brief.item.projected_es_q20_iron, 0);

        let prompt = brief.to_compact_prompt();
        assert!(
            prompt.contains("STATS: DPS "),
            "Attack weapon brief must show DPS on STATS line:\n{prompt}"
        );
        assert!(
            !prompt.contains("STATS: ES "),
            "Attack weapon brief must NEVER show bogus ES on STATS line:\n{prompt}"
        );
    }

    #[test]
    fn wave_g2_brief_wires_cross_side_essences_and_astrid_socket() {
        assert_eq!(move_action_family("ESSENCE_RARE"), "ESSENCE");
        assert_eq!(move_action_family("ESSENCE_RARE_CROSS_P"), "ESSENCE");
        assert_eq!(move_action_family("ESSENCE_RARE_CROSS_S"), "ESSENCE");
        assert_eq!(move_action_family("SOCKET_ASTRID"), "SOCKET");

        let mk_mv = |kind: &str, name: &str, cost: f64| BriefLegalMove {
            kind: kind.to_string(),
            name: name.to_string(),
            omen: "NONE".to_string(),
            step_cost_d: cost,
            step_cost_c: cost * 25.0,
            outcome_summary: "Adds mod".to_string(),
        };
        let mut moves = vec![
            mk_mv("STOP", "STOP & SELL AS-IS", 0.0),
            mk_mv("SOCKET_ASTRID", "Socket Astrid's Creativity", 0.35),
        ];
        for i in 0..8 {
            moves.push(mk_mv(
                if i % 2 == 0 {
                    "ESSENCE_RARE_CROSS_P"
                } else {
                    "ESSENCE_RARE_CROSS_S"
                },
                &format!("Cross Essence #{i}"),
                0.05 + (i as f64) * 0.01,
            ));
        }
        for i in 0..10 {
            moves.push(mk_mv("EXALT_P", &format!("Exalt #{i}"), 0.2 + (i as f64) * 0.05));
        }
        let (picked, _) = select_prompt_legal_moves(&moves);
        assert!(
            picked.iter().any(|m| m.kind == "SOCKET_ASTRID"),
            "SOCKET_ASTRID must be guaranteed a prompt slot"
        );
        let cross_ess_cnt = picked
            .iter()
            .filter(|m| {
                matches!(
                    m.kind.as_str(),
                    "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
                )
            })
            .count();
        assert!(
            cross_ess_cnt <= 3,
            "Cross-side rare essences must respect the 3-essence cap in Pass 2a, got {cross_ess_cnt}"
        );
    }
}
