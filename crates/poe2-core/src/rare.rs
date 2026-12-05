//! Rare gear clipboard/tooltip parser, Trade2 `status: securable` comparable query builder,
//! and `pob2-core` CLI/RPC bridge for build-specific DPS & EHP upgrade deltas.

use crate::market::lower_with_tolerance;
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

/// Parse standard PoE2 `Ctrl+C` clipboard item text separated by `--------`.
pub fn parse_clipboard_item(raw: &str) -> Option<ClipboardItem> {
    let normalized = raw.replace("\r\n", "\n");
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
        item.base_type = name_lines[1].to_string();
    } else if name_lines.len() == 1 {
        item.base_type = name_lines[0].to_string();
    }
    if item.rarity.is_empty() {
        return None;
    }

    for sec in sections.iter().skip(1) {
        if sec.len() == 1 && sec[0] == "Corrupted" {
            item.corrupted = true;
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
        // Skip metadata-only sections (Requirements, Sockets, Quality/Armour/Damage)
        let is_meta = sec.iter().any(|l| {
            l.starts_with("Requirements:")
                || l.starts_with("Sockets:")
                || l.starts_with("Quality:")
                || l.starts_with("Physical Damage:")
                || l.starts_with("Armour:")
                || l.starts_with("Evasion Rating:")
                || l.starts_with("Energy Shield:")
                || l.starts_with("Note:")
        });
        if is_meta {
            continue;
        }
        let has_implicit = sec.iter().any(|l| l.ends_with("(implicit)"));
        if has_implicit {
            for &l in sec {
                item.implicits
                    .push(l.trim_end_matches("(implicit)").trim().to_string());
            }
        } else {
            for &l in sec {
                if !l.starts_with("Place into ") && !l.starts_with("Right click ") {
                    item.explicits.push(l.to_string());
                }
            }
        }
    }
    Some(item)
}

/// Build a Trade2 `status: securable` comparable search for a rare or unique item.
pub fn build_rare_trade_query(item: &ClipboardItem, tolerance_pct: i32, in_person: bool) -> serde_json::Value {
    let status = if in_person { "available" } else { "securable" };
    let mut query = json!({
        "status": { "option": status },
    });
    if item.rarity.eq_ignore_ascii_case("Unique") && !item.name.is_empty() {
        query["name"] = json!(item.name);
        query["type"] = json!(item.base_type);
    } else if !item.base_type.is_empty() {
        query["type"] = json!(item.base_type);
    }
    if let Some(ilvl) = item.item_level {
        let min_ilvl = lower_with_tolerance(ilvl, tolerance_pct.min(5));
        query["filters"] = json!({
            "type_filters": {
                "filters": {
                    "ilvl": { "min": min_ilvl }
                }
            },
            "misc_filters": {
                "filters": {
                    "corrupted": { "option": if item.corrupted { "true" } else { "false" } }
                }
            }
        });
    }
    json!({ "query": query, "sort": { "price": "asc" } })
}

/// Evaluate an item's DPS & EHP delta against a PoB2 build via the local `pob2` CLI (`pob2-core`).
pub fn evaluate_pob2_upgrade(
    pob2_exe: &Path,
    build_xml: &Path,
    item_text: &str,
) -> anyhow::Result<UpgradeDelta> {
    let output = Command::new(pob2_exe)
        .args(["compare-item", "--build"])
        .arg(build_xml)
        .arg("--json")
        .arg("--item-text")
        .arg(item_text)
        .output()?;
    if !output.status.success() {
        anyhow::bail!(
            "pob2 compare-item exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let dps_pct = v.get("dpsDeltaPct").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let ehp_pct = v.get("ehpDeltaPct").and_then(|x| x.as_f64()).unwrap_or(0.0);
    Ok(UpgradeDelta {
        dps_pct,
        ehp_pct,
        summary: format!("{dps_pct:+.1}% DPS | {ehp_pct:+.1}% EHP"),
    })
}
