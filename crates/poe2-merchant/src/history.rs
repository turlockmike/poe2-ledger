//! Append-only per-league Craft Lab solve history persistence (`craft_history.jsonl`).
//!
//! Designed so the GPUI desktop Craft Lab and `pcb history` CLI share a single
//! zero-dependency JSONL persistence layer with consecutive-duplicate suppression
//! and resilient tail reading.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Current JSONL record schema version written to `craft_history.jsonl`.
pub const CRAFT_HISTORY_SCHEMA_VERSION: u32 = 2;

const FNV1A_64_OFFSET: u64 = 0xcbf29ce484222325;
const FNV1A_64_PRIME: u64 = 0x00000100000001b3;
const TAIL_CHECK_BYTES: u64 = 64 * 1024;

/// Non-craftable PoE2 `Item Class:` values (case-insensitive) excluded from Craft Lab
/// auto-solving and `craft_history.jsonl` telemetry.
const NON_CRAFTABLE_ITEM_CLASSES: &[&str] = &[
    "stackable currency",
    "currency",
    "waystones",
    "waystone",
    "maps",
    "map",
    "tablets",
    "tablet",
    "precursor tablets",
    "precursor tablet",
    "omen",
    "omens",
    "soul cores",
    "soul core",
    "runes",
    "rune",
    "augments",
    "idols",
    "skill gems",
    "support gems",
    "meta gems",
    "uncut skill gems",
    "uncut support gems",
    "uncut spirit gems",
    "quest items",
    "divination cards",
    "expedition logbooks",
    "trial coins",
    "inscribed ultimatums",
    "pinnacle keys",
    "map fragments",
    "life flasks",
    "life flask",
    "mana flasks",
    "mana flask",
    "hybrid flasks",
    "hybrid flask",
    "flasks",
    "flask",
    "charms",
    "charm",
    "relics",
    "relic",
    "sanctum relics",
    "sanctum relic",
    "traps",
    "trap",
    "socketable",
    "socketables",
];

/// Return `Some(reason)` when raw PoE2 clipboard text (`Ctrl+C` / `Ctrl+Alt+C`) is non-craftable
/// (e.g. Flask, Charm, Relic, Currency, Gem, Map, Waystone, Tablet, Omen, Rune, Trap, Socketable),
/// or `None` when it is a craftable equipment/jewel item.
pub fn non_craftable_reason(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some("Non-craftable item: empty clipboard text".to_string());
    }
    let mut saw_header = false;
    let mut item_class_raw: Option<String> = None;
    let mut item_class_low: Option<String> = None;
    let mut rarity_raw: Option<String> = None;
    let mut rarity_low: Option<String> = None;
    for line in trimmed.lines().take(12) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Item Class:") {
            saw_header = true;
            let val = rest.trim();
            item_class_raw = Some(val.to_string());
            item_class_low = Some(val.to_ascii_lowercase());
        } else if let Some(rest) = t.strip_prefix("Rarity:") {
            saw_header = true;
            let val = rest.trim();
            rarity_raw = Some(val.to_string());
            rarity_low = Some(val.to_ascii_lowercase());
        }
    }
    if !saw_header {
        return Some("Non-craftable item: missing Item Class / Rarity header".to_string());
    }
    if let Some(ref r) = rarity_low
        && matches!(
            r.as_str(),
            "currency" | "gem" | "divination card" | "quest"
        )
    {
        return Some(format!(
            "Non-craftable item rarity: {}",
            rarity_raw.as_deref().unwrap_or(r)
        ));
    }
    if let Some(ref cls) = item_class_low
        && (NON_CRAFTABLE_ITEM_CLASSES.contains(&cls.as_str())
            || cls.contains("currency")
            || cls.contains("waystone")
            || cls.contains("tablet")
            || cls.contains("omen")
            || cls.contains("soul core")
            || cls.contains("rune")
            || cls.contains("gem")
            || cls.contains("logbook")
            || cls.contains("ultimatum")
            || cls.contains("trial coin")
            || cls.contains("quest")
            || cls.contains("divination")
            || cls.contains("flask")
            || cls.contains("charm")
            || cls.contains("relic")
            || cls.contains("trap")
            || cls.contains("socketable"))
    {
        return Some(format!(
            "Non-craftable item class: {}",
            item_class_raw.as_deref().unwrap_or(cls)
        ));
    }
    None
}

/// Return `true` iff raw PoE2 clipboard text (`Ctrl+C` / `Ctrl+Alt+C`) represents a craftable
/// equipment/jewel item rather than currency, gems, maps, waystones, tablets, omens, runes,
/// flasks, charms, relics, traps, or socketables.
pub fn is_craftable_clipboard_item(raw: &str) -> bool {
    non_craftable_reason(raw).is_none()
}

/// One ranked alternative move stored in a Schema v2 [`CraftHistoryRecord`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftHistoryAlt {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub short_action: String,
    #[serde(default)]
    pub ev_div: f64,
    #[serde(default)]
    pub net_div: f64,
    #[serde(default)]
    pub cost_div: f64,
    #[serde(default)]
    pub p_hit: f64,
    #[serde(default)]
    pub badge: String,
}

/// One persisted Craft Lab item evaluation entry in `craft_history.jsonl` (Schema v2;
/// 100% backward-compatible with v1 records via `#[serde(default)]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftHistoryRecord {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub timestamp_utc: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub slot_key: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub sell_div: f64,
    #[serde(default)]
    pub top_action: String,
    #[serde(default)]
    pub top_short_action: String,
    #[serde(default)]
    pub top_badge: String,
    #[serde(default)]
    pub top_ev_div: f64,
    #[serde(default)]
    pub top_net_div: f64,
    #[serde(default)]
    pub top_cost_div: f64,
    #[serde(default)]
    pub click_target: String,
    #[serde(default)]
    pub vendor_for_gold: bool,
    // --- Schema v2 rich telemetry fields ---
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub depth: u8,
    #[serde(default)]
    pub elapsed_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_age_secs: Option<u64>,
    #[serde(default)]
    pub surface_listings: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_es: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_es: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_es_with_horror: Option<f64>,
    #[serde(default)]
    pub sockets: u8,
    #[serde(default)]
    pub n_prefixes: u8,
    #[serde(default)]
    pub n_suffixes: u8,
    #[serde(default)]
    pub is_fractured: bool,
    #[serde(default)]
    pub is_desecrated: bool,
    #[serde(default)]
    pub has_horror: bool,
    #[serde(default)]
    pub is_corrupted: bool,
    #[serde(default)]
    pub plan_steps: Vec<String>,
    #[serde(default)]
    pub alternatives: Vec<CraftHistoryAlt>,
    #[serde(default)]
    pub live_comps_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_comps_median_div: Option<f64>,
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Hideout merchant buyout ask in Divines parsed from `Note: ~b/o ...` / `Note: ~price ...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ask_div: Option<f64>,
    /// Compact ask display label (e.g. `"5d"`, `"80c"`, `"200ex"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ask_label: Option<String>,
    #[serde(default)]
    pub raw_text: String,
}

impl CraftHistoryRecord {
    /// Human-readable item title combining `item_name` and `base_type` without duplication.
    pub fn display_title(&self) -> String {
        let name = self.item_name.trim();
        let base = self.base_type.trim();
        if name.is_empty() {
            base.to_string()
        } else if base.is_empty() || name.contains(base) {
            name.to_string()
        } else {
            format!("{name} ({base})")
        }
    }
}

/// Deterministic 64-bit FNV-1a hex digest of PoE2 clipboard item text.
///
/// Normalizes leading/trailing whitespace and ignores CR (`\r`) so identical
/// Windows (`\r\n`) and Unix (`\n`) clipboard copies produce the exact same hash.
pub fn hash_item_text(raw: &str) -> String {
    let mut hash = FNV1A_64_OFFSET;
    for b in raw.trim().bytes() {
        if b == b'\r' {
            continue;
        }
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    format!("{hash:016x}")
}

/// Read the `hash` field of the last valid JSONL record in `path`, if any.
fn read_last_record_hash(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }

    let read_from = len.saturating_sub(TAIL_CHECK_BYTES);
    file.seek(SeekFrom::Start(read_from)).ok()?;
    let mut buf = Vec::with_capacity((len - read_from) as usize);
    file.read_to_end(&mut buf).ok()?;

    let chunk = String::from_utf8_lossy(&buf);
    let mut lines = chunk.lines().rev();
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) {
            return Some(rec.hash);
        }
        // If we started mid-line on a very large record, fall back to full file read.
        if read_from > 0 {
            break;
        }
    }

    if read_from > 0 {
        let full = std::fs::read_to_string(path).ok()?;
        for line in full.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) {
                return Some(rec.hash);
            }
        }
    }
    None
}

/// Append a [`CraftHistoryRecord`] to `path` as a single compact JSONL line.
///
/// Creates parent directories automatically and skips writing when the immediately
/// preceding valid record already has the same non-empty `hash`.
///
/// Returns `Ok(true)` if the record was appended, or `Ok(false)` if skipped as a
/// consecutive duplicate.
pub fn append_history_record(path: &Path, record: &CraftHistoryRecord) -> Result<bool> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!("failed to create history directory {}", parent.display())
        })?;
    }

    if !record.hash.is_empty()
        && read_last_record_hash(path).as_deref() == Some(record.hash.as_str())
    {
        return Ok(false);
    }

    let line = serde_json::to_string(record)
        .context("failed to serialize CraftHistoryRecord to JSONL")?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open craft history at {}", path.display()))?;
    writeln!(file, "{line}")
        .with_context(|| format!("failed to append craft history to {}", path.display()))?;
    Ok(true)
}

/// Read up to `limit` most recent valid [`CraftHistoryRecord`] entries from `path`,
/// returned **newest-first**.
///
/// Returns an empty `Vec` if `path` does not exist or `limit == 0`, and skips any
/// blank or malformed JSONL lines gracefully.
pub fn read_history_tail(path: &Path, limit: usize) -> Vec<CraftHistoryRecord> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(limit.min(64));
    for line in raw.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) {
            out.push(rec);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wave2_history_schema_v2_roundtrip_and_v1_compat() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_history_v2_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("craft_history.jsonl");

        // 1. Write a legacy Schema v1 JSONL line (missing all v2 fields)
        std::fs::create_dir_all(&dir).unwrap();
        let v1_line = r#"{"schema_version":1,"timestamp_utc":"2026-12-19T01:00:00Z","league":"Conquerors of Wraeclast","hash":"0000000000000001","item_name":"Legacy Boot","base_type":"Studded Sandals","slot_key":"Boots (INT)","ilvl":82,"rarity":"Rare","sell_div":8.0,"top_action":"Sell As-Is","top_short_action":"Sell","top_badge":"STOP","top_ev_div":8.0,"top_net_div":0.0,"top_cost_div":0.0,"click_target":"","vendor_for_gold":false,"raw_text":"Item Class: Boots\nRarity: Rare\nLegacy Boot\nStudded Sandals"}"#;
        std::fs::write(&path, format!("{v1_line}\n")).unwrap();

        // 2. Append a full Schema v2 record
        let v2_rec = CraftHistoryRecord {
            schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
            timestamp_utc: "2026-12-19T02:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            hash: hash_item_text("Item Class: Boots\nRarity: Rare\nWrath Road\nElaborate Sandals"),
            item_name: "Wrath Road".into(),
            base_type: "Elaborate Sandals".into(),
            slot_key: "Boots (INT)".into(),
            ilvl: 82,
            rarity: "Rare".into(),
            sell_div: 2.65,
            top_action: "Essence of Horror".into(),
            top_short_action: "Horror".into(),
            top_badge: "CRAFT".into(),
            top_ev_div: 9.31,
            top_net_div: 6.66,
            top_cost_div: 0.25,
            click_target: "3/3 S full".into(),
            vendor_for_gold: false,
            raw_text: "Item Class: Boots\nRarity: Rare\nWrath Road\nElaborate Sandals".into(),
            source: "desktop_ui".into(),
            engine: "LiveSurface".into(),
            depth: 4,
            elapsed_ms: 142.5,
            surface_age_secs: Some(320),
            surface_listings: 140,
            observed_es: Some(120.0),
            projected_es: Some(211.0),
            projected_es_with_horror: Some(248.0),
            sockets: 2,
            n_prefixes: 3,
            n_suffixes: 3,
            is_fractured: false,
            is_desecrated: false,
            has_horror: false,
            is_corrupted: false,
            plan_steps: vec![
                "Essence of Horror -> 3/3 S full".into(),
                "Incurable Hide -> Prefix".into(),
            ],
            alternatives: vec![CraftHistoryAlt {
                action: "Essence of Horror".into(),
                short_action: "Horror".into(),
                ev_div: 9.31,
                net_div: 6.66,
                cost_div: 0.25,
                p_hit: 0.67,
                badge: "CRAFT".into(),
            }],
            live_comps_count: 8,
            live_comps_median_div: Some(8.5),
            warnings: vec!["ES hidden behind runes".into()],
            listed_ask_div: Some(5.0),
            listed_ask_label: Some("5d".into()),
        };
        assert_eq!(CRAFT_HISTORY_SCHEMA_VERSION, 2);
        assert!(append_history_record(&path, &v2_rec).unwrap());
        // Duplicate hash immediately skipped
        assert!(!append_history_record(&path, &v2_rec).unwrap());

        let tail = read_history_tail(&path, 10);
        assert_eq!(tail.len(), 2, "must deserialize both v2 and legacy v1 lines");
        // Newest-first: index 0 is v2, index 1 is v1
        assert_eq!(tail[0].schema_version, 2);
        assert_eq!(tail[0].source, "desktop_ui");
        assert_eq!(tail[0].engine, "LiveSurface");
        assert_eq!(tail[0].depth, 4);
        assert_eq!(tail[0].plan_steps.len(), 2);
        assert_eq!(tail[0].alternatives.len(), 1);
        assert_eq!(tail[0].live_comps_count, 8);
        assert_eq!(tail[0].warnings.len(), 1);
        assert_eq!(tail[1].schema_version, 1);
        assert_eq!(tail[1].item_name, "Legacy Boot");
        assert_eq!(tail[1].source, "");
        assert_eq!(tail[1].depth, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_wave2_is_craftable_clipboard_item_filters_non_craftables() {
        let non_craftables = [
            "Item Class: Stackable Currency\nRarity: Currency\nExalted Orb\n--------\nStack Size: 14/20",
            "Item Class: Waystones\nRarity: Rare\nDread Passage\nWaystone (Tier 15)",
            "Item Class: Tablets\nRarity: Magic\nBreach Precursor Tablet",
            "Item Class: Omen\nRarity: Currency\nOmen of Light",
            "Item Class: Soul Cores\nRarity: Currency\nSoul Core of Tacati",
            "Item Class: Runes\nRarity: Currency\nGreater Iron Rune",
            "Item Class: Skill Gems\nRarity: Gem\nDetonate Dead",
            "Item Class: Support Gems\nRarity: Gem\nMinion Mastery",
            "Item Class: Uncut Skill Gems\nRarity: Currency\nUncut Skill Gem (Level 20)",
            "Item Class: Quest Items\nRarity: Quest\nAncient Idol",
            "Item Class: Divination Cards\nRarity: Divination Card\nThe Doctor",
            "Item Class: Expedition Logbooks\nRarity: Rare\nExpedition Logbook",
            "Item Class: Trial Coins\nRarity: Currency\nDjinn Barya",
            "Item Class: Inscribed Ultimatums\nRarity: Currency\nInscribed Ultimatum",
            "Item Class: Life Flasks\nRarity: Magic\nSaturated Ultimate Life Flask of the Alchemist",
            "Item Class: Mana Flasks\nRarity: Magic\nAmple Ultimate Mana Flask of Refilling",
            "Item Class: Charms\nRarity: Magic\nExperimenter's Thawing Charm of the Alchemist",
            "Item Class: Relics\nRarity: Magic\nHonoured Urn Relic of the Merchant",
            "Item Class: Sanctum Relics\nRarity: Magic\nUrn Relic",
            "Item Class: Traps\nRarity: Normal\nSpike Trap",
            "Item Class: Socketable\nRarity: Currency\nGreater Iron Rune",
            "not even a poe2 item",
        ];
        for raw in &non_craftables {
            assert!(
                !is_craftable_clipboard_item(raw),
                "must reject non-craftable clipboard text: {raw}"
            );
            assert!(
                non_craftable_reason(raw).is_some(),
                "must explain non-craftable rejection: {raw}"
            );
        }

        let craftables = [
            "Item Class: Boots\nRarity: Rare\nWrath Road\nElaborate Sandals\n--------\nItem Level: 82",
            "Item Class: Gloves\nRarity: Rare\nCorruption Knuckle\nSirenscale Gloves",
            "Item Class: Foci\nRarity: Rare\nEagle Weaver\nSacred Focus",
            "Item Class: Rings\nRarity: Rare\nGrim Coil\nAmethyst Ring",
            "Item Class: Amulets\nRarity: Rare\nSoul Pendant\nSolar Amulet",
            "Item Class: Quarterstaves\nRarity: Rare\nBane Pillar\nGothic Quarterstaff",
            "Item Class: Jewels\nRarity: Rare\nGale Shard\nSapphire",
        ];
        for raw in &craftables {
            assert!(
                is_craftable_clipboard_item(raw),
                "must accept craftable gear clipboard text: {raw}"
            );
        }
    }
}
