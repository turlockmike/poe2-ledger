//! Headless, 100% deterministic PoE2 1.0 Craft Brief (`CraftBrief`) generator (`pcb brief`).
//!
//! Combines deterministic `poe2-craft-solver` item state + legal moves + blocked categories,
//! disk-cached live Trade2 comps (As-Is AND optional top deterministic Rare Essence/Alloy
//! post-craft outcome), and plain-file Invariant #9 In-Context Memory (`trades.jsonl`,
//! `craft_lessons.json`, `morning_craft_playbook.json`) into a crisp ~35–60 line brief
//! ready for terminal review or AI crafting chat.
//!
//! Zero UI/OS coupling, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

mod evidence;
mod outcomes;
mod render;

use crate::history::hash_item_text;
use crate::live_comps::{
    LiveCompQueryInput, LiveCompsResult, build_live_comp_search_query, fetch_live_comps,
    format_price_label,
};
use crate::paths::{craft_lessons_path, playbook_path, trades_path_in_league_dir};
use crate::playbook::{CraftPlaybook, PlaybookStrategy, StrategyVerdict};
use crate::local_model::{load_local_factor_model_cached, load_model_overrides_cached};
use crate::poe2price::{Poe2PriceEstimate, normalize_ctrl_alt_c_for_poe2price};
use crate::trades::{TradeRecord, TradeSide, read_trades};
use anyhow::Result;
use chrono::{DateTime, Utc};
use poe2_craft_solver::{
    IllegalMoveReason, LegalMovesReport, ParsedItem, Poe2Db, SolverPrices, compute_legal_moves,
    is_attack_weapon_slot, parse_poe2_item, projected_defences, slot_key_to_short,
    state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

pub use evidence::*;
pub use outcomes::*;
use render::*;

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

/// Build a complete, deterministic [`CraftBrief`] for a raw PoE2 item (`Ctrl+C` / `Ctrl+Alt+C`).
pub fn build_craft_brief(
    item_text: &str,
    poe2db: &Poe2Db,
    prices: &SolverPrices,
    opts: &CraftBriefOptions,
) -> Result<CraftBrief> {
    let now = Utc::now();
    let parsed = parse_poe2_item(item_text, poe2db)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (root, meta) = state_from_parsed(&parsed);
    let (pools, _) = poe2db.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let legal_report = compute_legal_moves(&parsed, &root, &meta, prices, &pools);

    let cpd = prices.effective_cpd();
    let epd = if prices.ex_per_div.is_finite() && prices.ex_per_div > 0.0 {
        prices.ex_per_div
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

    // Deterministic legal moves sorted cleanly (STOP first, then cheapest-to-priciest).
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

    // Native Local Factor Model (<2ms offline, zero external poe2price dependency)
    let local_model = load_local_factor_model_cached(&opts.league_dir, &opts.league);
    let overrides = load_model_overrides_cached(&opts.league_dir);
    let local_pred = local_model.predict_item_local(
        &overrides,
        &parsed.slot_key,
        &parsed.base_type,
        item_text,
        &parsed,
        epd,
    );
    let item_title = if parsed.name.trim().is_empty() {
        parsed.base_type.clone()
    } else {
        format!("{}, {}", parsed.name.trim(), parsed.base_type.trim())
    };
    let poe2price = (local_pred.price_div.is_finite() && local_pred.price_div > 0.0).then(|| {
        local_pred.to_poe2price_estimate(
            &opts.league,
            &hash_item_text(&normalize_ctrl_alt_c_for_poe2price(item_text)),
            &item_title,
            epd,
        )
    });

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

#[cfg(test)]
mod tests;
