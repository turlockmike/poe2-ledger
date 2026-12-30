//! Craft Stash (Wisdom Tabs) model, per-league configuration, atomic done persistence,
//! orb-bucket classification, sweep filters, and mtime-cached [`CraftStashCache`].
//!
//! Stores per-league files under `<app_data_root>/leagues/<slug>/`:
//! - `craft_stash_config.json`: `{ account, currency, prices, grid_override }`
//! - `craft_stash_sheet.json`: evaluated items & tabs from Trade2 Wisdom-tab buyout scan
//! - `craft_stash_done.json`: atomic sidecar tracking checked-off / vendored item IDs

use crate::paths::{craft_stash_config_path, craft_stash_done_path, craft_stash_sheet_path};
use crate::sheet::{
    CellBounds, DEFAULT_GRID_DIM, DEFAULT_POLL_COOLDOWN, DoneState, GridRect, PixelRect,
    QUAD_GRID_DIM, atomic_write_bytes, normalize_grid_dim,
};
use anyhow::{Context, Result};
use poe2_craft_solver::state::{SLOT_AMULET, SLOT_RING};
use poe2_craft_solver::{Poe2Db, parse_poe2_item, resolve_slot_key, slot_key_to_id};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Current schema version written to `craft_stash_sheet.json`.
pub const CRAFT_STASH_SCHEMA_VERSION: u32 = 1;

/// Returns `true` if a cached PoE2 clipboard `item_text` is corrupted or incomplete
/// (e.g. contains raw Python dict-repr strings like `{'description':`, has `Item Class: Unknown`,
/// or is a Magic item missing all mod lines after `Item Level:`).
///
/// For data-driven stale merged-prefix eviction backed by `poe2db_1_0.json`, prefer
/// [`is_corrupted_item_text_with_db`].
pub fn is_corrupted_item_text(text: &str) -> bool {
    is_corrupted_item_text_with_db(text, &Poe2Db::empty())
}

/// Returns `true` if a cached PoE2 clipboard `item_text` is corrupted, incomplete, or has a stale
/// Trade2 merged prefix exceeding the single-tier `% increased Energy Shield` or `+# to maximum
/// Mana` cap derived directly from `pdb` (`poe2db_1_0.json`) for the item's `slot_key`.
pub fn is_corrupted_item_text_with_db(text: &str, pdb: &Poe2Db) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.contains("{'description':")
        || trimmed.contains("{\"description\":")
        || trimmed.contains("Item Class: Unknown")
    {
        return true;
    }
    // Stale Trade2 fractured items cached before domain/flags preservation have a `Fractured Item`
    // footer without any per-mod `(fractured)` or `{ Fractured` marker and must re-fetch.
    let has_fractured_footer = trimmed.lines().any(|l| l.trim() == "Fractured Item");
    if has_fractured_footer
        && !trimmed.contains("(fractured)")
        && !trimmed.contains("{ Fractured")
    {
        return true;
    }
    // Magic items always carry 1-2 explicit/implicit mods; if no non-footer section follows
    // `Item Level:`, the Trade2 serializer dropped object-format mod lines and must re-fetch.
    if trimmed.contains("Rarity: Magic") {
        let sections: Vec<&str> = trimmed.split("\n--------\n").collect();
        if let Some(ilvl_pos) = sections
            .iter()
            .position(|sec| sec.lines().any(|l| l.trim_start().starts_with("Item Level:")))
        {
            let has_mod_section = sections[ilvl_pos + 1..].iter().any(|sec| {
                sec.lines().any(|l| {
                    let lt = l.trim();
                    !lt.is_empty()
                        && lt != "Corrupted"
                        && lt != "Sanctified"
                        && lt != "Fractured Item"
                        && lt != "Mirrored"
                        && lt != "Unidentified"
                        && !lt.starts_with("Note:")
                })
            });
            if !has_mod_section {
                return true;
            }
        }
    }
    // Stale Trade2 merged-mod items cached before `mods[1..]` preservation have `< 3` explicit
    // Prefix headers while carrying a single combined stat line exceeding the slot's single-tier
    // cap in `poe2db_1_0.json`. Evict so refresh re-fetches exact 3P/3S.
    has_stale_merged_prefix_line(trimmed, pdb)
}

fn extract_leading_u32(s: &str) -> Option<u32> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    s[start..i].parse::<u32>().ok()
}

/// Extract the upper bound integer directly before `needle_pos` in a `poe2db` mod string,
/// e.g. `"(101—110)% increased Energy Shield"` -> `Some(110)` or
/// `"+(150—164) to maximum Mana"` -> `Some(164)`.
fn extract_range_hi_before(text: &str, needle_pos: usize) -> Option<u32> {
    let prefix = text[..needle_pos].trim_end();
    let bytes = prefix.as_bytes();
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'%' | b')' | b' ') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && bytes[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start == end {
        return None;
    }
    prefix[start..end].parse::<u32>().ok()
}

/// Scan a single `poe2db` prefix mod template for local `% increased ... Energy Shield` and
/// flat `+# to maximum Mana` upper bounds (ignoring multi-clause trailing stats like Stun
/// Threshold, ES Recharge Rate, and Amulet global `% increased maximum Energy Shield`).
fn accumulate_single_tier_caps_from_text(
    text: &str,
    es_pct_max: &mut Option<u32>,
    mana_max: &mut Option<u32>,
) {
    let low = text.to_ascii_lowercase();

    let mut search_from = 0;
    while let Some(rel) = low[search_from..].find("% increased ") {
        let pct_pos = search_from + rel;
        let after_inc = pct_pos + "% increased ".len();
        let clause_end = low[after_inc..]
            .find(['+', '(', '\n'])
            .map_or(low.len(), |off| after_inc + off);
        let clause = &low[after_inc..clause_end];
        if clause.contains("energy shield")
            && !clause.contains("recharge")
            && !clause.contains("maximum")
            && let Some(hi) = extract_range_hi_before(&low, pct_pos)
        {
            *es_pct_max = Some(es_pct_max.map_or(hi, |cur| cur.max(hi)));
        }
        search_from = after_inc;
    }

    let mut mana_from = 0;
    while let Some(rel) = low[mana_from..].find(" to maximum mana") {
        let mana_pos = mana_from + rel;
        let before = low[..mana_pos].trim_end();
        let after_pos = mana_pos + " to maximum mana".len();
        let tail_end = low[after_pos..]
            .find(['+', '(', '\n'])
            .map_or(low.len(), |off| after_pos + off);
        let tail = &low[after_pos..tail_end];
        if !before.ends_with('%')
            && !tail.contains("regen")
            && !tail.contains("leech")
            && let Some(hi) = extract_range_hi_before(&low, mana_pos)
        {
            *mana_max = Some(mana_max.map_or(hi, |cur| cur.max(hi)));
        }
        mana_from = after_pos;
    }
}

/// Derive the exact single-tier local `% increased Energy Shield` and flat `+# to maximum Mana`
/// prefix caps for `slot_key` directly from `pdb` (`poe2db_1_0.json`), scaling flat Mana by
/// Catalyst quality on Rings and Amulets. Returns `(None, None)` gracefully when `pdb.is_empty()`
/// or `slot_key` is absent from `pdb`.
pub(crate) fn derive_single_tier_es_and_mana_caps(
    pdb: &Poe2Db,
    slot_key: &str,
    quality: u32,
) -> (Option<u32>, Option<u32>) {
    if pdb.is_empty() {
        return (None, None);
    }
    let Some(slot_db) = pdb.slot_db(slot_key) else {
        return (None, None);
    };

    let mut es_pct_max: Option<u32> = None;
    let mut mana_max: Option<u32> = None;

    for fam in &slot_db.prefix {
        for tier in &fam.tiers {
            accumulate_single_tier_caps_from_text(&tier.text, &mut es_pct_max, &mut mana_max);
        }
    }
    for d in &slot_db.desecrated_prefix {
        accumulate_single_tier_caps_from_text(&d.text, &mut es_pct_max, &mut mana_max);
    }
    for bm in &slot_db.bloodmark {
        if bm.side.eq_ignore_ascii_case("prefix") {
            accumulate_single_tier_caps_from_text(&bm.text, &mut es_pct_max, &mut mana_max);
        }
    }
    for e in slot_db.essence.iter().chain(slot_db.perfect_essence.iter()) {
        if e.side.eq_ignore_ascii_case("prefix") {
            accumulate_single_tier_caps_from_text(&e.text, &mut es_pct_max, &mut mana_max);
        }
    }

    // Breach Catalysts scale flat Mana on Rings & Amulets by `1 + quality / 100`.
    let slot_id = slot_key_to_id(slot_key);
    let scaled_mana = mana_max.map(|raw| {
        if (slot_id == SLOT_RING || slot_id == SLOT_AMULET) && quality > 0 {
            let q_scale = 1.0 + (quality as f64) * 0.01;
            ((raw as f64) * q_scale).ceil() as u32
        } else {
            raw
        }
    });

    (es_pct_max, scaled_mana)
}

fn is_local_es_pct_line(ln: &str) -> bool {
    let Some(pct_pos) = ln.find("% increased ") else {
        return false;
    };
    let tail = &ln[pct_pos + "% increased ".len()..];
    tail.contains("energy shield") && !tail.contains("recharge") && !tail.contains("maximum")
}

fn has_stale_merged_prefix_line(trimmed: &str, pdb: &Poe2Db) -> bool {
    if pdb.is_empty() || trimmed.to_ascii_lowercase().contains("(merged modifier") {
        return false;
    }

    let mut item_class = String::new();
    let mut header_lines: Vec<&str> = Vec::new();
    let mut quality: u32 = 0;
    let mut saw_mod_headers = false;
    let mut prefix_blocks: Vec<String> = Vec::new();
    let mut in_implicit = false;
    let mut cur_is_prefix = false;
    let mut past_ilvl = false;
    let mut in_header_section = true;

    for raw in trimmed.lines() {
        let ln = raw.trim();
        if ln == "Sanctified" || ln == "Corrupted" {
            return false;
        }
        if let Some(rest) = ln.strip_prefix("Item Class:") {
            item_class = rest.trim().to_string();
            continue;
        }
        if in_header_section {
            if ln.starts_with("--------") {
                in_header_section = false;
            } else if !ln.is_empty() && !ln.starts_with("Rarity:") {
                header_lines.push(ln);
            }
        }
        if ln.starts_with("Quality:") {
            if let Some(q) = extract_leading_u32(ln) {
                quality = q;
            }
            continue;
        }
        if ln.starts_with("Item Level:") {
            past_ilvl = true;
            continue;
        }
        if !past_ilvl {
            continue;
        }
        if ln.starts_with("--------") {
            in_implicit = false;
            cur_is_prefix = false;
            continue;
        }
        if ln.starts_with('{') {
            let low = ln.to_ascii_lowercase();
            in_implicit = low.contains("implicit modifier") || low.contains("enchant");
            if !in_implicit && low.contains("prefix modifier") {
                saw_mod_headers = true;
                cur_is_prefix = true;
                prefix_blocks.push(String::new());
            } else if !in_implicit && low.contains("suffix modifier") {
                saw_mod_headers = true;
                cur_is_prefix = false;
            } else {
                cur_is_prefix = false;
            }
            continue;
        }
        if cur_is_prefix
            && !in_implicit
            && let Some(cur) = prefix_blocks.last_mut()
        {
            let low = ln.to_ascii_lowercase();
            if !low.contains("(rune)") && !low.contains("(implicit)") && !low.contains("(enchant)") {
                cur.push_str(&low);
                cur.push('\n');
            }
        }
    }

    let prefix_headers = prefix_blocks.len();
    if !saw_mod_headers || !past_ilvl || prefix_headers >= 3 {
        return false;
    }

    let slot_key = parse_poe2_item(trimmed, pdb)
        .ok()
        .map(|p| p.slot_key)
        .unwrap_or_else(|| {
            let base_type = header_lines.last().copied().unwrap_or("");
            resolve_slot_key(&item_class, base_type, 0, 0, 0)
        });
    let (es_pct_cap, mana_cap) = derive_single_tier_es_and_mana_caps(pdb, &slot_key, quality);
    if es_pct_cap.is_none() && mana_cap.is_none() {
        return false;
    }

    let es_capable_headers = prefix_blocks
        .iter()
        .filter(|b| {
            b.lines().any(is_local_es_pct_line)
                || b.contains("stun threshold")
                || b.contains("maximum life")
                || b.contains("maximum mana")
        })
        .count();
    let mana_capable_headers = prefix_blocks
        .iter()
        .filter(|b| {
            b.contains("to maximum mana")
                || b.contains("spell damage")
                || b.contains("increased rarity")
                || b.lines().any(|ln| {
                    (is_local_es_pct_line(ln)
                        || ln.contains("% increased armour")
                        || ln.contains("% increased evasion"))
                        && extract_leading_u32(ln).is_some_and(|v| v <= 55)
                })
        })
        .count();

    for block in &prefix_blocks {
        for ln in block.lines() {
            if let Some(cap) = es_pct_cap
                && is_local_es_pct_line(ln)
                && let Some(val) = extract_leading_u32(ln)
                && val > cap
                && (prefix_headers < 2 || es_capable_headers < 2)
            {
                return true;
            }
            if let Some(cap) = mana_cap
                && ln.contains("to maximum mana")
                && !ln.contains("regen")
                && !ln.contains("leech")
                && let Some(val) = extract_leading_u32(ln)
                && val > cap
                && (prefix_headers < 2 || mana_capable_headers < 2)
            {
                return true;
            }
        }
    }
    false
}

/// Default Chaos-per-Divine fallback when a sheet has no recorded rate.
pub const DEFAULT_CRAFT_STASH_CPD: f64 = 22.5;

fn default_schema_version() -> u32 {
    CRAFT_STASH_SCHEMA_VERSION
}

fn default_currency() -> String {
    "wisdom".to_string()
}

fn default_prices() -> Vec<u32> {
    vec![997, 998, 999]
}

fn default_auto_discover_wisdom() -> bool {
    true
}

fn default_grid_dim() -> u32 {
    DEFAULT_GRID_DIM
}

fn default_span() -> u32 {
    1
}

/// Per-league configuration for Wisdom-tab Trade2 scanning (`craft_stash_config.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftStashConfig {
    #[serde(default)]
    pub account: String,
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default = "default_prices")]
    pub prices: Vec<u32>,
    /// Auto-discover ALL public tabs priced in `currency` (`min: 1`, e.g. `995`, `997`, `998`,
    /// `999` wisdom) instead of only scanning hardcoded `prices`. Defaults to `true`.
    #[serde(default = "default_auto_discover_wisdom")]
    pub auto_discover_wisdom: bool,
    #[serde(default)]
    pub grid_override: HashMap<String, u32>,
}

impl Default for CraftStashConfig {
    fn default() -> Self {
        Self {
            account: String::new(),
            currency: default_currency(),
            prices: default_prices(),
            auto_discover_wisdom: true,
            grid_override: HashMap::new(),
        }
    }
}

impl CraftStashConfig {
    pub fn parse_json(raw: &str) -> Result<Self> {
        let mut cfg = serde_json::from_str::<Self>(raw)
            .context("invalid craft_stash_config.json")?;
        if cfg.currency.trim().is_empty() {
            cfg.currency = default_currency();
        }
        if cfg.prices.is_empty() {
            cfg.prices = default_prices();
        }
        Ok(cfg)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        Self::parse_json(&raw)
    }

    pub fn load_for_league(root: &Path, league: &str) -> Option<Self> {
        let path = craft_stash_config_path(root, league);
        Self::load(&path).ok()
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize CraftStashConfig")?;
        atomic_write_bytes(path, json.as_bytes())
    }

    pub fn is_configured(&self) -> bool {
        !self.account.trim().is_empty()
    }

    pub fn prices_summary(&self) -> String {
        if self.auto_discover_wisdom {
            format!("all {} (auto-discover >=1)", self.currency.trim())
        } else {
            let nums: Vec<String> = self.prices.iter().map(u32::to_string).collect();
            format!("{} {}", nums.join("/"), self.currency.trim())
        }
    }
}

/// Top-level triage verdict for a Craft Stash item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CraftVerdict {
    Craft,
    Sell,
    Junk,
}

impl CraftVerdict {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CRAFT" => Self::Craft,
            "SELL" => Self::Sell,
            _ => Self::Junk,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Craft => "CRAFT",
            Self::Sell => "SELL",
            Self::Junk => "JUNK",
        }
    }
}

impl fmt::Display for CraftVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Orb / workflow grouping so a player can filter a stash tab by one currency stack
/// and batch-click every highlighted tile in a single pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrbBucket {
    TransmuteAug,
    Essence,
    ExaltOmen,
    Desecrate,
    AnnulChaos,
    SellAsIs,
    Junk,
    Other,
}

impl OrbBucket {
    pub fn label(self) -> &'static str {
        match self {
            Self::TransmuteAug => "Transmute/Aug",
            Self::Essence => "Essence",
            Self::ExaltOmen => "Exalt/Omen",
            Self::Desecrate => "Desecrate",
            Self::AnnulChaos => "Annul/Chaos",
            Self::SellAsIs => "Sell As-Is",
            Self::Junk => "Junk",
            Self::Other => "Other Craft",
        }
    }

    /// Derive [`OrbBucket`] from solver verdict, `top_kind`, and `best_move` label.
    pub fn classify(verdict: CraftVerdict, top_kind: &str, best_move: &str) -> Self {
        match verdict {
            CraftVerdict::Junk => return Self::Junk,
            CraftVerdict::Sell => return Self::SellAsIs,
            CraftVerdict::Craft => {}
        }

        let k = top_kind.trim().to_ascii_uppercase();
        match k.as_str() {
            "TRANSMUTE" | "AUGMENT" | "REGAL" | "ALCHEMY" | "REFORGE_3TO1" => {
                return Self::TransmuteAug;
            }
            "ESSENCE_RARE"
            | "ESSENCE_RARE_CROSS_P"
            | "ESSENCE_RARE_CROSS_S"
            | "HORROR"
            | "G_ESSENCE"
            | "PE_BATTLE"
            | "PE_SORCERY" => {
                if best_move.to_ascii_lowercase().contains("alloy") {
                    return Self::ExaltOmen;
                }
                return Self::Essence;
            }
            "EXALT_P" | "EXALT_S" | "EXALT_P2" | "EXALT_S2" | "CATALYSE_P" | "CATALYSE_S"
            | "CATALYSE" | "FINISH" | "ELDRA" | "OMEN_LIGHT" | "FRACTURE" | "SOV_ALLOY"
            | "SOCKET_ASTRID" | "VOID_FLUX" | "BLAZING_FLUX" | "CHILLING_FLUX"
            | "CRACKLING_FLUX" => return Self::ExaltOmen,
            "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" | "GNAWED_RIB_P"
            | "GNAWED_RIB_S" | "LORD_DESEC" | "HIDE_1" | "HIDE_35" | "HIDE_50" | "HIDE_S_1"
            | "HIDE_S_35" | "HIDE_S_50" | "HIDE_2X_P" | "HIDE_2X_S" | "UNVEIL_NO_ECHO"
            | "UNVEIL_ECHO" | "UNVEIL_FM" | "UPGRADE_FM" => {
                return Self::Desecrate;
            }
            "ANNUL" | "ANNUL_P" | "ANNUL_S" | "CHAOS_LOOP" | "CHAOS_1C" | "WHITTLE"
            | "WHITTLE_G" | "WHITTLE_P" | "ERASURE_P" | "ERASURE_S" | "WHITTLE_ERASURE_P"
            | "WHITTLE_ERASURE_S" => return Self::AnnulChaos,
            "STOP" => return Self::SellAsIs,
            "VENDOR" => return Self::Junk,
            _ => {}
        }

        let low = best_move.to_ascii_lowercase();
        if low.contains("transmut")
            || low.contains("augment")
            || low.contains("regal")
            || low.contains("alchemy")
        {
            Self::TransmuteAug
        } else if low.contains("essence") || low.contains("horror") {
            Self::Essence
        } else if low.contains("desecrat")
            || low.contains("unveil")
            || low.contains("preserved rib")
            || low.contains("ancient rib")
            || low.contains("gnawed rib")
            || low.contains("collarbone")
            || low.contains("jawbone")
            || low.contains("scarlet hide")
            || low.contains("incurable hide")
            || low.contains("undying hide")
            || low.contains("vermilion")
            || low.contains("crimson")
            || low.contains("auric gold")
            || low.contains("sanguine iron")
            || low.contains("bloodstone")
            || low.contains("eternal gold")
            || low.contains("sovereign iron")
            || low.contains("ulaman")
            || low.contains("amanamu")
            || low.contains("kurgal")
        {
            Self::Desecrate
        } else if low.contains("annul")
            || low.contains("chaos")
            || low.contains("whittl")
            || low.contains("erasure")
        {
            Self::AnnulChaos
        } else if low.contains("exalt")
            || low.contains("eldra")
            || low.contains("bloodvial")
            || low.contains("omen")
            || low.contains("fractur")
            || low.contains("flux")
        {
            Self::ExaltOmen
        } else {
            Self::Other
        }
    }
}

/// Produce a crisp 3–6 character tile & Direct2D overlay badge for an evaluated item:
/// `JUNK`, `SELL`, `P.TRN`, `G.AUG`, `ESS`, `HORROR`, `EXALT`, `ELDRA`, `DESEC`, `ANNUL`, `CHAOS`, `CRAFT`.
pub fn short_tag_for_move(verdict: CraftVerdict, top_kind: &str, best_move: &str) -> String {
    match verdict {
        CraftVerdict::Junk => return "JUNK".to_string(),
        CraftVerdict::Sell => return "SELL".to_string(),
        CraftVerdict::Craft => {}
    }

    let k = top_kind.trim().to_ascii_uppercase();
    let low = best_move.to_ascii_lowercase();

    match k.as_str() {
        "TRANSMUTE" => {
            if low.contains("perfect") {
                "P.TRN"
            } else if low.contains("greater") {
                "G.TRN"
            } else {
                "TRNS"
            }
        }
        "AUGMENT" => {
            if low.contains("perfect") {
                "P.AUG"
            } else if low.contains("greater") {
                "G.AUG"
            } else {
                "AUG"
            }
        }
        "REGAL" => "REGAL",
        "ALCHEMY" => "ALCH",
        "REFORGE_3TO1" => "3:1",
        "FINISH" => "FINISH",
        "CATALYSE" => "CATAL",
        "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S" => {
            if low.contains("horror") {
                "HORROR"
            } else if low.contains("alloy") {
                "ALLOY"
            } else {
                "ESS"
            }
        }
        "SOCKET_ASTRID" => "ASTRID",
        "HORROR" => "HORROR",
        "G_ESSENCE" | "PE_BATTLE" | "PE_SORCERY" => "ESS",
        "ELDRA" => {
            if low.contains("rithva") {
                "RITHVA"
            } else if low.contains("sevira") {
                "SEVIRA"
            } else if low.contains("komaki") {
                "KOMAKI"
            } else {
                "ELDRA"
            }
        }
        "EXALT_P" | "EXALT_S" | "EXALT_P2" | "EXALT_S2" | "CATALYSE_P" | "CATALYSE_S" => "EXALT",
        "VOID_FLUX" => "V.FLUX",
        "BLAZING_FLUX" | "CHILLING_FLUX" | "CRACKLING_FLUX" => "FLUX",
        "LORD_DESEC" => "LORD",
        "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" | "GNAWED_RIB_P" | "GNAWED_RIB_S"
        | "HIDE_1" | "HIDE_35" | "HIDE_50" | "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50"
        | "HIDE_2X_P" | "HIDE_2X_S" | "UNVEIL_NO_ECHO" | "UNVEIL_ECHO" | "UNVEIL_FM"
        | "UPGRADE_FM" => "DESEC",
        "ANNUL" | "ANNUL_P" | "ANNUL_S" => "ANNUL",
        "CHAOS_LOOP" | "CHAOS_1C" => "CHAOS",
        "WHITTLE" | "WHITTLE_G" | "WHITTLE_P" | "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
            "WHTTL"
        }
        "ERASURE_P" | "ERASURE_S" => "ERASE",
        "OMEN_LIGHT" => "LIGHT",
        "FRACTURE" => "FRAC",
        "SOV_ALLOY" => "ALLOY",
        _ => {
            if low.contains("horror") {
                "HORROR"
            } else if low.contains("essence") {
                "ESS"
            } else if low.contains("perfect transmute") {
                "P.TRN"
            } else if low.contains("greater augment") {
                "G.AUG"
            } else if low.contains("eldra") || low.contains("bloodvial") {
                "ELDRA"
            } else if low.contains("void flux") {
                "V.FLUX"
            } else if low.contains("flux") {
                "FLUX"
            } else if low.contains("exalt") {
                "EXALT"
            } else if low.contains("ulaman") || low.contains("amanamu") || low.contains("kurgal") {
                "LORD"
            } else if low.contains("desecrat") || low.contains("unveil") || low.contains("hide") {
                "DESEC"
            } else if low.contains("annul") {
                "ANNUL"
            } else if low.contains("chaos") {
                "CHAOS"
            } else {
                "CRAFT"
            }
        }
    }
    .to_string()
}

/// Fast-sweep filter chips for the Craft Stash visual grid & CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CraftStashSweepFilter {
    #[default]
    All,
    JunkSweep,
    Craft,
    TransmuteAug,
    Essence,
    ExaltOmen,
    Desecrate,
    AnnulChaos,
    SellAsIs,
}

impl CraftStashSweepFilter {
    pub fn matches(self, item: &CraftStashItem) -> bool {
        match self {
            Self::All => true,
            Self::JunkSweep => item.verdict == CraftVerdict::Junk,
            Self::Craft => item.verdict == CraftVerdict::Craft,
            Self::TransmuteAug => item.orb_bucket == OrbBucket::TransmuteAug,
            Self::Essence => item.orb_bucket == OrbBucket::Essence,
            Self::ExaltOmen => item.orb_bucket == OrbBucket::ExaltOmen,
            Self::Desecrate => item.orb_bucket == OrbBucket::Desecrate,
            Self::AnnulChaos => item.orb_bucket == OrbBucket::AnnulChaos,
            Self::SellAsIs => item.verdict == CraftVerdict::Sell,
        }
    }

    pub fn is_filtered(self) -> bool {
        self != Self::All
    }
}

/// Per-tab metadata stored in `craft_stash_sheet.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftStashTabMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_grid_dim")]
    pub grid: u32,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub craft: usize,
    #[serde(default)]
    pub sell: usize,
    #[serde(default)]
    pub junk: usize,
}

/// Live computed summary counts for one Craft Stash tab (accounting for `done_ids`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftTabSummary {
    pub name: String,
    pub grid: u32,
    pub total: usize,
    pub craft: usize,
    pub sell: usize,
    pub junk: usize,
    pub done: usize,
    pub pending_craft: usize,
    pub pending_sell: usize,
    pub pending_junk: usize,
}

/// One evaluated item from a Wisdom buyout stash tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CraftStashItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub slot: String,
    pub tab: String,
    pub x: u32,
    pub y: u32,
    #[serde(default = "default_span")]
    pub w: u32,
    #[serde(default = "default_span")]
    pub h: u32,
    #[serde(default)]
    pub price_tag: String,
    pub verdict: CraftVerdict,
    pub orb_bucket: OrbBucket,
    #[serde(default)]
    pub short_tag: String,
    #[serde(default)]
    pub as_is_d: f64,
    #[serde(default)]
    pub opt_ev_d: f64,
    #[serde(default)]
    pub net_gain_d: f64,
    #[serde(default)]
    pub step_cost_d: f64,
    #[serde(default)]
    pub best_move: String,
    #[serde(default)]
    pub top_kind: String,
    #[serde(default)]
    pub summary_line: String,
    #[serde(default)]
    pub item_text: String,
}

impl CraftStashItem {
    /// Human-readable item title without duplicating the base name.
    pub fn display_label(&self) -> String {
        if self.name.trim().is_empty() {
            self.base.clone()
        } else if self.base.trim().is_empty() || self.name.contains(&self.base) {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.base)
        }
    }

    /// 1-based coordinate string with dimensions, e.g. `"C04,R02 (2x2)"`.
    pub fn coord_label(&self) -> String {
        format!(
            "C{:02},R{:02} ({}x{})",
            self.x + 1,
            self.y + 1,
            self.w.max(1),
            self.h.max(1)
        )
    }

    /// Compact 1-based coordinate string, e.g. `"C04R02"`.
    pub fn coord_compact(&self) -> String {
        format!("C{:02}R{:02}", self.x + 1, self.y + 1)
    }

    /// Validate and clamp `(x, y, w, h)` cell coordinates against `grid_dim`.
    pub fn cell_bounds(&self, grid_dim: u32) -> Option<CellBounds> {
        let dim = normalize_grid_dim(grid_dim);
        if self.x >= dim || self.y >= dim {
            return None;
        }
        let w = self.w.max(1).min(dim - self.x);
        let h = self.h.max(1).min(dim - self.y);
        Some(CellBounds {
            x: self.x,
            y: self.y,
            w,
            h,
        })
    }

    /// Returns `true` if `(x, y)` lies inside `[0, normalize_grid_dim(grid_dim))`.
    pub fn in_bounds(&self, grid_dim: u32) -> bool {
        let dim = normalize_grid_dim(grid_dim);
        self.x < dim && self.y < dim
    }

    /// Map `(x, y, w, h)` onto an arbitrary [`GridRect`] (e.g. 1440p PoE2 overlay grid).
    pub fn tile_rect_in_grid(&self, grid_rect: GridRect, grid_dim: u32) -> PixelRect {
        let dim = normalize_grid_dim(grid_dim) as f64;
        let cell_w = grid_rect.width / dim;
        let cell_h = grid_rect.height / dim;
        let x0 = grid_rect.x + self.x as f64 * cell_w;
        let y0 = grid_rect.y + self.y as f64 * cell_h;
        let x1 = grid_rect.x + (self.x + self.w.max(1)) as f64 * cell_w;
        let y1 = grid_rect.y + (self.y + self.h.max(1)) as f64 * cell_h;
        PixelRect {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
        }
    }

    /// Map `(x, y, w, h)` onto a square UI canvas of `canvas_px × canvas_px` pixels.
    pub fn tile_rect_in_canvas(
        &self,
        canvas_px: f32,
        grid_dim: u32,
        padding_px: f32,
        min_px: f32,
    ) -> (f32, f32, f32, f32) {
        let dim = normalize_grid_dim(grid_dim) as f32;
        let cell_px = canvas_px / dim;
        let max_origin = (canvas_px - cell_px).max(0.0);
        let tile_x = (self.x as f32 * cell_px + padding_px).min(max_origin);
        let tile_y = (self.y as f32 * cell_px + padding_px).min(max_origin);
        let tile_w = (self.w.max(1) as f32 * cell_px - 2.0 * padding_px).max(min_px);
        let tile_h = (self.h.max(1) as f32 * cell_px - 2.0 * padding_px).max(min_px);
        (tile_x, tile_y, tile_w, tile_h)
    }
}

/// Top-level per-league `craft_stash_sheet.json` payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftStashSheet {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub at_utc: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_rect: Option<GridRect>,
    #[serde(default)]
    pub tabs: HashMap<String, CraftStashTabMeta>,
    #[serde(default)]
    pub items: Vec<CraftStashItem>,
    #[serde(default)]
    pub done_ids: HashSet<String>,
}

impl CraftStashSheet {
    pub fn parse_json(raw: &str) -> Result<Self> {
        serde_json::from_str::<Self>(raw).context("invalid craft_stash_sheet.json")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read craft stash sheet at {}", path.display()))?;
        Self::parse_json(&raw)
    }

    pub fn load_for_league(root: &Path, league: &str) -> Option<Self> {
        let path = craft_stash_sheet_path(root, league);
        Self::load(&path).ok()
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize CraftStashSheet")?;
        atomic_write_bytes(path, json.as_bytes())
    }

    pub fn effective_cpd(&self) -> f64 {
        if self.chaos_per_div.is_finite() && self.chaos_per_div > 0.0 {
            self.chaos_per_div
        } else {
            DEFAULT_CRAFT_STASH_CPD
        }
    }

    pub fn merge_done_state(&mut self, done: &DoneState) {
        for id in &done.done_ids {
            self.done_ids.insert(id.clone());
        }
    }

    /// Detect `12` vs `24` grid dimension for `tab` from tab metadata or item bounds.
    pub fn grid_dim_for_tab(&self, tab: &str) -> u32 {
        if let Some(meta) = self.tabs.get(tab)
            && meta.grid > 0
        {
            return normalize_grid_dim(meta.grid);
        }
        let max_extent = self
            .items
            .iter()
            .filter(|it| it.tab == tab)
            .map(|it| (it.x + it.w.max(1)).max(it.y + it.h.max(1)))
            .max()
            .unwrap_or(DEFAULT_GRID_DIM);
        if max_extent > DEFAULT_GRID_DIM {
            QUAD_GRID_DIM
        } else {
            DEFAULT_GRID_DIM
        }
    }

    /// Order tabs by undone `CRAFT` count descending, then undone `JUNK` descending,
    /// then total items descending, then tab name ascending.
    pub fn ordered_tabs(&self) -> Vec<String> {
        let mut counts: HashMap<&str, (usize, usize, usize)> = HashMap::new();
        for it in &self.items {
            let entry = counts.entry(it.tab.as_str()).or_insert((0, 0, 0));
            entry.2 += 1;
            if !self.done_ids.contains(it.id.as_str()) {
                match it.verdict {
                    CraftVerdict::Craft => entry.0 += 1,
                    CraftVerdict::Junk => entry.1 += 1,
                    CraftVerdict::Sell => {}
                }
            }
        }
        let mut tabs: Vec<(&str, usize, usize, usize)> = counts
            .into_iter()
            .map(|(name, (craft, junk, total))| (name, craft, junk, total))
            .collect();
        tabs.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.0.cmp(b.0))
        });
        tabs.into_iter().map(|(n, _, _, _)| n.to_string()).collect()
    }

    /// Resolve an optional tab filter (exact match first, then ASCII case-insensitive).
    pub fn matching_tabs(&self, tab_filter: Option<&str>) -> Vec<String> {
        let all = self.ordered_tabs();
        let Some(filter) = tab_filter else {
            return all;
        };
        let exact: Vec<String> = all.iter().filter(|t| t.as_str() == filter).cloned().collect();
        if !exact.is_empty() {
            exact
        } else {
            all.into_iter()
                .filter(|t| t.eq_ignore_ascii_case(filter))
                .collect()
        }
    }

    /// Live summary counts for one tab.
    pub fn tab_summary(&self, tab: &str) -> CraftTabSummary {
        let grid = self.grid_dim_for_tab(tab);
        let mut total = 0usize;
        let mut craft = 0usize;
        let mut sell = 0usize;
        let mut junk = 0usize;
        let mut done = 0usize;
        let mut pending_craft = 0usize;
        let mut pending_sell = 0usize;
        let mut pending_junk = 0usize;

        for it in self.items.iter().filter(|i| i.tab == tab) {
            total += 1;
            let is_done = self.done_ids.contains(&it.id);
            if is_done {
                done += 1;
            }
            match it.verdict {
                CraftVerdict::Craft => {
                    craft += 1;
                    if !is_done {
                        pending_craft += 1;
                    }
                }
                CraftVerdict::Sell => {
                    sell += 1;
                    if !is_done {
                        pending_sell += 1;
                    }
                }
                CraftVerdict::Junk => {
                    junk += 1;
                    if !is_done {
                        pending_junk += 1;
                    }
                }
            }
        }

        CraftTabSummary {
            name: tab.to_string(),
            grid,
            total,
            craft,
            sell,
            junk,
            done,
            pending_craft,
            pending_sell,
            pending_junk,
        }
    }

    /// Return all items belonging to `tab` in reading order `(y, x)`.
    pub fn items_for_tab(&self, tab: &str) -> Vec<&CraftStashItem> {
        let mut out: Vec<&CraftStashItem> =
            self.items.iter().filter(|it| it.tab == tab).collect();
        out.sort_by_key(|it| (it.y, it.x));
        out
    }

    /// Undone items across all tabs (for sub-tab badge count).
    pub fn pending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|it| !self.done_ids.contains(&it.id))
            .count()
    }

    /// Return all undone `JUNK` item IDs in `tab` (for 1-click "Mark All Junk Done").
    pub fn undone_junk_ids_for_tab(&self, tab: &str) -> Vec<String> {
        self.items
            .iter()
            .filter(|it| {
                it.tab == tab
                    && it.verdict == CraftVerdict::Junk
                    && !self.done_ids.contains(&it.id)
            })
            .map(|it| it.id.clone())
            .collect()
    }

    /// Select default inspector item for a tab: keep `current_id` if present in `tab`,
    /// else pick the highest-net-gain undone `CRAFT` item, else first undone item, else first item.
    pub fn select_default_item<'a>(
        &'a self,
        tab: &str,
        current_id: Option<&str>,
    ) -> Option<&'a CraftStashItem> {
        let tab_items: Vec<&CraftStashItem> = self.items.iter().filter(|it| it.tab == tab).collect();
        if let Some(id) = current_id
            && let Some(found) = tab_items.iter().copied().find(|it| it.id == id)
        {
            return Some(found);
        }
        tab_items
            .iter()
            .copied()
            .filter(|it| it.verdict == CraftVerdict::Craft && !self.done_ids.contains(&it.id))
            .max_by(|a, b| a.net_gain_d.total_cmp(&b.net_gain_d))
            .or_else(|| {
                tab_items
                    .iter()
                    .copied()
                    .find(|it| !self.done_ids.contains(&it.id))
            })
            .or_else(|| tab_items.first().copied())
    }

    /// Toggle `id` in `self.done_ids` in memory. Returns `true` if now done.
    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        if self.done_ids.remove(id) {
            false
        } else {
            self.done_ids.insert(id.to_string());
            true
        }
    }

    /// Mark all `ids` done in memory. Returns count newly inserted.
    pub fn mark_batch_done_local(&mut self, ids: &[String]) -> usize {
        let mut added = 0usize;
        for id in ids {
            if self.done_ids.insert(id.clone()) {
                added += 1;
            }
        }
        added
    }
}

/// Toggle `id` in per-league `craft_stash_done.json` atomically.
/// Returns `true` if `id` is now marked done, `false` if undone.
pub fn toggle_craft_stash_done_atomic(root: &Path, league: &str, id: &str) -> Result<bool> {
    let path = craft_stash_done_path(root, league);
    DoneState::toggle_and_save(&path, id)
}

/// Mark a batch of item IDs done in per-league `craft_stash_done.json` atomically
/// (e.g. 1-click "Mark All Junk Done" per tab). Returns the number of newly added IDs.
pub fn mark_craft_stash_batch_done_atomic(
    root: &Path,
    league: &str,
    ids: &[String],
) -> Result<usize> {
    let path = craft_stash_done_path(root, league);
    let mut state = DoneState::load(&path)?;
    let mut added = 0usize;
    for id in ids {
        if state.insert(id.clone()) {
            added += 1;
        }
    }
    if added > 0 || !path.exists() {
        state.save_atomic(&path)?;
    }
    Ok(added)
}

/// Status returned by [`CraftStashCache::ensure_loaded`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CraftStashLoadStatus {
    pub league_changed: bool,
    pub config_reloaded: bool,
    pub sheet_reloaded: bool,
    pub done_reloaded: bool,
}

impl CraftStashLoadStatus {
    pub fn any_changed(self) -> bool {
        self.league_changed || self.config_reloaded || self.sheet_reloaded || self.done_reloaded
    }
}

/// Mtime-cached loader combining `craft_stash_config.json`, `craft_stash_sheet.json`,
/// and `craft_stash_done.json` for zero-I/O idle GPUI rendering.
#[derive(Debug)]
pub struct CraftStashCache {
    poll_cooldown: Duration,
    cached_league: String,
    last_stat_check: Option<Instant>,
    config_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    config: Option<CraftStashConfig>,
    sheet_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    raw_sheet: Option<CraftStashSheet>,
    done_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    done_state: DoneState,
    merged_sheet: Option<std::sync::Arc<CraftStashSheet>>,
}

impl Default for CraftStashCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CraftStashCache {
    pub fn new() -> Self {
        Self::with_cooldown(DEFAULT_POLL_COOLDOWN)
    }

    pub fn with_cooldown(poll_cooldown: Duration) -> Self {
        Self {
            poll_cooldown,
            cached_league: String::new(),
            last_stat_check: None,
            config_cache_key: None,
            config: None,
            sheet_cache_key: None,
            raw_sheet: None,
            done_cache_key: None,
            done_state: DoneState::default(),
            merged_sheet: None,
        }
    }

    pub fn ensure_loaded(&mut self, root: &Path, league: &str, force: bool) -> CraftStashLoadStatus {
        let league_changed = self.cached_league != league;
        if !force
            && !league_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < self.poll_cooldown)
        {
            return CraftStashLoadStatus::default();
        }
        self.cached_league = league.to_string();
        self.last_stat_check = Some(Instant::now());

        let mut status = CraftStashLoadStatus {
            league_changed,
            ..CraftStashLoadStatus::default()
        };

        // 1) craft_stash_config.json
        let c_path = craft_stash_config_path(root, league);
        let c_mtime = std::fs::metadata(&c_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let c_key = (c_path.clone(), c_mtime);
        if force || self.config_cache_key.as_ref() != Some(&c_key) {
            self.config_cache_key = Some(c_key);
            self.config = if c_mtime.is_some() {
                CraftStashConfig::load(&c_path).ok()
            } else {
                None
            };
            status.config_reloaded = true;
        }

        // 2) craft_stash_sheet.json
        let s_path = craft_stash_sheet_path(root, league);
        let s_mtime = std::fs::metadata(&s_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let s_key = (s_path.clone(), s_mtime);
        if force || self.sheet_cache_key.as_ref() != Some(&s_key) {
            self.sheet_cache_key = Some(s_key);
            self.raw_sheet = if s_mtime.is_some() {
                CraftStashSheet::load(&s_path).ok()
            } else {
                None
            };
            status.sheet_reloaded = true;
        }

        // 3) craft_stash_done.json
        let d_path = craft_stash_done_path(root, league);
        let d_mtime = std::fs::metadata(&d_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let d_key = (d_path.clone(), d_mtime);
        if force || self.done_cache_key.as_ref() != Some(&d_key) {
            self.done_cache_key = Some(d_key);
            self.done_state = if d_mtime.is_some() {
                DoneState::load(&d_path).unwrap_or_default()
            } else {
                DoneState::default()
            };
            status.done_reloaded = true;
        }

        if status.sheet_reloaded || status.done_reloaded {
            self.rebuild_merged_sheet();
        }

        status
    }

    fn rebuild_merged_sheet(&mut self) {
        self.merged_sheet = self.raw_sheet.clone().map(|mut sheet| {
            sheet.merge_done_state(&self.done_state);
            std::sync::Arc::new(sheet)
        });
    }

    pub fn invalidate(&mut self) {
        self.last_stat_check = None;
        self.config_cache_key = None;
        self.sheet_cache_key = None;
        self.done_cache_key = None;
    }

    pub fn config(&self) -> Option<&CraftStashConfig> {
        self.config.as_ref()
    }

    pub fn sheet(&self) -> Option<&CraftStashSheet> {
        self.merged_sheet.as_deref()
    }

    pub fn sheet_arc(&self) -> Option<std::sync::Arc<CraftStashSheet>> {
        self.merged_sheet.clone()
    }

    pub fn done_state(&self) -> &DoneState {
        &self.done_state
    }

    /// Optimistically toggle `id` in memory for 0ms UI responsiveness.
    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        if let Some(ref mut sheet) = self.merged_sheet {
            let added = std::sync::Arc::make_mut(sheet).toggle_done_local(id);
            if added {
                self.done_state.insert(id.to_string());
            } else {
                self.done_state.remove(id);
            }
            added
        } else {
            self.done_state.toggle(id)
        }
    }

    /// Optimistically mark a batch of item IDs done in memory.
    pub fn mark_batch_done_local(&mut self, ids: &[String]) -> usize {
        let mut added = 0usize;
        for id in ids {
            if self.done_state.insert(id.clone()) {
                added += 1;
            }
        }
        if let Some(ref mut sheet) = self.merged_sheet {
            std::sync::Arc::make_mut(sheet).mark_batch_done_local(ids);
        }
        added
    }

    /// Toggle `id` in memory AND atomically persist `craft_stash_done.json`.
    pub fn toggle_done_and_persist(
        &mut self,
        root: &Path,
        league: &str,
        id: &str,
    ) -> Result<bool> {
        let now_done = self.toggle_done_local(id);
        let d_path = craft_stash_done_path(root, league);
        self.done_state.save_atomic(&d_path)?;
        let d_mtime = std::fs::metadata(&d_path)
            .ok()
            .and_then(|m| m.modified().ok());
        self.done_cache_key = Some((d_path, d_mtime));
        Ok(now_done)
    }

    /// Mark `ids` done in memory AND atomically persist `craft_stash_done.json`.
    pub fn mark_batch_done_and_persist(
        &mut self,
        root: &Path,
        league: &str,
        ids: &[String],
    ) -> Result<usize> {
        let added = self.mark_batch_done_local(ids);
        let d_path = craft_stash_done_path(root, league);
        self.done_state.save_atomic(&d_path)?;
        let d_mtime = std::fs::metadata(&d_path)
            .ok()
            .and_then(|m| m.modified().ok());
        self.done_cache_key = Some((d_path, d_mtime));
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poe2_1_0_action_kinds_map_without_other_or_generic_craft_fallback() {
        let cases: &[(&str, &str, OrbBucket, &str)] = &[
            ("ANNUL_P", "Sinistral Annulment", OrbBucket::AnnulChaos, "ANNUL"),
            ("ANNUL_S", "Dextral Annulment", OrbBucket::AnnulChaos, "ANNUL"),
            ("VOID_FLUX", "Void Flux", OrbBucket::ExaltOmen, "V.FLUX"),
            ("BLAZING_FLUX", "Blazing Flux", OrbBucket::ExaltOmen, "FLUX"),
            ("CHILLING_FLUX", "Chilling Flux", OrbBucket::ExaltOmen, "FLUX"),
            ("CRACKLING_FLUX", "Crackling Flux", OrbBucket::ExaltOmen, "FLUX"),
            ("LORD_DESEC", "Omen of the Sovereign (Ulaman)", OrbBucket::Desecrate, "LORD"),
            ("ANCIENT_RIB_P", "Ancient Rib Prefix", OrbBucket::Desecrate, "DESEC"),
            ("ANCIENT_RIB_S", "Ancient Rib Suffix", OrbBucket::Desecrate, "DESEC"),
            ("GNAWED_RIB_P", "Gnawed Rib Prefix", OrbBucket::Desecrate, "DESEC"),
            ("GNAWED_RIB_S", "Gnawed Rib Suffix", OrbBucket::Desecrate, "DESEC"),
            ("HIDE_1", "Scarlet Hide Prefix", OrbBucket::Desecrate, "DESEC"),
            ("HIDE_S_1", "Scarlet Hide Suffix", OrbBucket::Desecrate, "DESEC"),
            ("WHITTLE", "Omen of Whittling", OrbBucket::AnnulChaos, "WHTTL"),
        ];

        for &(kind, move_label, expected_bucket, expected_tag) in cases {
            // Verify classification works even with empty best_move (purely from `top_kind` arm!)
            let bucket_by_kind = OrbBucket::classify(CraftVerdict::Craft, kind, "");
            assert_eq!(
                bucket_by_kind, expected_bucket,
                "kind {kind} must map explicitly to {expected_bucket:?} without relying on text fallback"
            );
            assert_ne!(bucket_by_kind, OrbBucket::Other);

            let tag_by_kind = short_tag_for_move(CraftVerdict::Craft, kind, "");
            assert_eq!(
                tag_by_kind, expected_tag,
                "kind {kind} must map explicitly to tag {expected_tag:?} without generic CRAFT fallback"
            );
            assert_ne!(tag_by_kind, "CRAFT");

            // Also verify consistency when full best_move label is provided
            assert_eq!(
                OrbBucket::classify(CraftVerdict::Craft, kind, move_label),
                expected_bucket
            );
            assert_eq!(
                short_tag_for_move(CraftVerdict::Craft, kind, move_label),
                expected_tag
            );
        }
    }

    #[test]
    fn is_corrupted_item_text_evicts_stale_merged_es_and_mana_prefixes() {
        let pdb = Poe2Db::load_from_str(
            r#"{
              "Body Armour (INT)": {
                "prefix": [
                  { "family": "DefencesPercent", "tiers": [{ "ilvl": 75, "weight": 1000, "str": "(101—110)% increased Energy Shield" }] },
                  { "family": "DefencesPercentAndStunThreshold", "tiers": [{ "ilvl": 74, "weight": 1000, "str": "(39—42)% increased Energy Shield+(95—136) to Stun Threshold" }] }
                ],
                "suffix": []
              },
              "Helmet (INT)": {
                "prefix": [
                  { "family": "DefencesPercent", "tiers": [{ "ilvl": 65, "weight": 1000, "str": "(92—100)% increased Energy Shield" }] },
                  { "family": "IncreasedMana", "tiers": [{ "ilvl": 65, "weight": 1000, "str": "+(125—149) to maximum Mana" }] }
                ],
                "suffix": []
              },
              "Focus": {
                "prefix": [
                  { "family": "DefencesPercent", "tiers": [{ "ilvl": 65, "weight": 1000, "str": "(92—100)% increased Energy Shield" }] },
                  { "family": "IncreasedMana", "tiers": [{ "ilvl": 70, "weight": 1000, "str": "+(150—164) to maximum Mana" }] }
                ],
                "suffix": []
              },
              "Ring": {
                "prefix": [
                  { "family": "IncreasedMana", "tiers": [{ "ilvl": 75, "weight": 1000, "str": "+(165—179) to maximum Mana" }] }
                ],
                "suffix": []
              }
            }"#,
        )
        .expect("load test Poe2Db");

        // Verify exact data-driven caps derived straight from Poe2Db
        assert_eq!(
            derive_single_tier_es_and_mana_caps(&pdb, "Body Armour (INT)", 20),
            (Some(110), None)
        );
        assert_eq!(
            derive_single_tier_es_and_mana_caps(&pdb, "Helmet (INT)", 20),
            (Some(100), Some(149))
        );
        assert_eq!(
            derive_single_tier_es_and_mana_caps(&pdb, "Focus", 0),
            (Some(100), Some(164))
        );
        assert_eq!(
            derive_single_tier_es_and_mana_caps(&pdb, "Ring", 20),
            (None, Some(215))
        );
        assert_eq!(
            derive_single_tier_es_and_mana_caps(&Poe2Db::empty(), "Body Armour (INT)", 20),
            (None, None)
        );

        let stale_body = "Item Class: Body Armours\n\
Rarity: Rare\n\
Corpse Sanctuary\n\
Vile Robe\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Resplendent\" (Tier: 1) }\n\
+94 to maximum Energy Shield\n\
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }\n\
125% increased Energy Shield\n\
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }\n\
+43% to Fire Resistance\n";
        assert!(
            is_corrupted_item_text_with_db(stale_body, &pdb),
            "Body Armour with 125% ES (> 110% Poe2Db cap) and only 2 prefix headers must be evicted"
        );
        // With empty Poe2Db, degrades gracefully (no hardcoded per-slot cap table).
        assert!(
            !is_corrupted_item_text_with_db(stale_body, &Poe2Db::empty()),
            "Empty Poe2Db must fall back gracefully instead of using a hardcoded cap table"
        );
        // Proves the cap is read dynamically from Poe2Db: raising the slot's T1 cap to 130% stops eviction.
        let higher_cap_pdb = Poe2Db::load_from_str(
            r#"{
              "Body Armour (INT)": {
                "prefix": [
                  { "family": "DefencesPercent", "tiers": [{ "ilvl": 75, "weight": 1000, "str": "(120—130)% increased Energy Shield" }] }
                ],
                "suffix": []
              }
            }"#,
        )
        .expect("load higher-cap Poe2Db");
        assert!(
            !is_corrupted_item_text_with_db(stale_body, &higher_cap_pdb),
            "125% ES must NOT be evicted when Poe2Db defines a 130% T1 cap for Body Armour (INT)"
        );

        let fixed_body = format!(
            "{stale_body}{{ Prefix Modifier \"Seraphim's\" (Tier: 2) }}\n(merged modifier — value included above)\n"
        );
        assert!(
            !is_corrupted_item_text_with_db(&fixed_body, &pdb),
            "Body Armour with all 3 prefix headers preserved must NOT be flagged corrupted"
        );

        let stale_helm = "Item Class: Helmets\n\
Rarity: Rare\n\
Woe Emblem\n\
Kamasan Tiara\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n\
108% increased Energy Shield\n\
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }\n\
+40% to Fire Resistance\n";
        assert!(
            is_corrupted_item_text_with_db(stale_helm, &pdb),
            "Helmet with 108% ES (> 100% Poe2Db cap) and < 3 prefixes must be evicted"
        );

        let stale_mana = "Item Class: Foci\n\
Rarity: Rare\n\
Plague Crusher\n\
Tasalian Focus\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Zaffre\" (Tier: 1) }\n\
+171 to maximum Mana\n\
{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n\
95% increased Energy Shield\n";
        assert!(
            is_corrupted_item_text_with_db(stale_mana, &pdb),
            "Focus with +171 Mana (> 164 Poe2Db T1 cap) and < 3 prefixes must be evicted"
        );

        let clean_focus = "Item Class: Foci\n\
Rarity: Rare\n\
Clean Focus\n\
Tasalian Focus\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Zaffre\" (Tier: 1) }\n\
+160 to maximum Mana\n\
{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n\
98% increased Energy Shield\n";
        assert!(
            !is_corrupted_item_text_with_db(clean_focus, &pdb),
            "Valid 2P Focus within T1 single-mod caps must NOT be evicted"
        );

        // Fix 5 regressions: Sanctified, Corrupted, already-annotated `(merged modifier`, and
        // legitimate 2-prefix hybrid merges must NEVER trigger infinite re-fetch loops.
        let sanctified_helm = format!("{stale_helm}--------\nSanctified\n");
        assert!(
            !is_corrupted_item_text_with_db(&sanctified_helm, &pdb),
            "Sanctified item exceeding un-sanctified T1 cap must NOT be evicted"
        );
        let corrupted_helm = format!("{stale_helm}--------\nCorrupted\n");
        assert!(
            !is_corrupted_item_text_with_db(&corrupted_helm, &pdb),
            "Corrupted item exceeding normal T1 cap must NOT be evicted"
        );
        let legit_2p_merged_es = "Item Class: Body Armours\n\
Rarity: Rare\n\
Legit Hybrid\n\
Vile Robe\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }\n\
128% increased Energy Shield\n\
{ Prefix Modifier \"Seraphim's\" (Tier: 2) }\n\
+110 to Stun Threshold\n";
        assert!(
            !is_corrupted_item_text_with_db(legit_2p_merged_es, &pdb),
            "Legitimate 2P Body Armour (%ES + Hybrid %ES/Stun) must NOT be flagged corrupted"
        );
    }

    #[test]
    fn k51_craft_stash_config_auto_discover_wisdom_defaults_true_and_backward_compat() {
        // Legacy JSON without `auto_discover_wisdom` defaults to `true`.
        let legacy = r#"{"account":"Exile#1234","currency":"wisdom","prices":[997,998,999]}"#;
        let cfg = CraftStashConfig::parse_json(legacy).expect("parse legacy config");
        assert!(cfg.auto_discover_wisdom);
        assert_eq!(cfg.prices, vec![997, 998, 999]);
        assert!(cfg.prices_summary().contains("auto-discover"));

        // Explicit `auto_discover_wisdom: false` is preserved for exact-price scans.
        let explicit_off =
            r#"{"account":"Exile#1234","currency":"wisdom","prices":[995,999],"auto_discover_wisdom":false}"#;
        let cfg_off = CraftStashConfig::parse_json(explicit_off).expect("parse explicit-off config");
        assert!(!cfg_off.auto_discover_wisdom);
        assert_eq!(cfg_off.prices, vec![995, 999]);
        assert_eq!(cfg_off.prices_summary(), "995/999 wisdom");
    }
}
