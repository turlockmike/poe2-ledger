//! `history` subcommand: inspect per-league persistent `craft_history.jsonl` entries
//! recorded by the Craft Lab solver (`pcb history [--limit 20] [--league <LEAGUE>] [--json] [--full]`).

use anyhow::{Context, Result};
use clap::Args;
use poe2_merchant::history::{CraftHistoryRecord, read_history_tail};
use poe2_merchant::paths::{craft_history_path, league_dir_under, resolve_league_dir};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Arguments for `pcb history`.
#[derive(Args, Debug, Clone)]
pub struct HistoryArgs {
    /// Maximum number of most recent craft solves to display (newest first).
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON (`HistoryReport` with full `CraftHistoryRecord` entries) for agents.
    #[arg(long)]
    pub json: bool,
    /// Show full details per entry (full action, click target, hash, and raw clipboard text).
    #[arg(long)]
    pub full: bool,
}

/// Top-level JSON payload emitted by `pcb history --json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryReport {
    pub league: String,
    pub history_path: String,
    pub count: usize,
    pub records: Vec<CraftHistoryRecord>,
}

/// Resolve `craft_history.jsonl` path for `league`.
pub fn resolve_history_file(explicit_state_dir: Option<&Path>, league: &str) -> PathBuf {
    let league_dir = match explicit_state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    };
    craft_history_path(&league_dir)
}

/// Execute `pcb history` and return formatted terminal output or pretty JSON.
pub fn run_history(
    args: &HistoryArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
) -> Result<String> {
    let path = resolve_history_file(explicit_state_dir, league);
    let records = read_history_tail(&path, args.limit);

    if args.json {
        let report = HistoryReport {
            league: league.to_string(),
            history_path: path.display().to_string(),
            count: records.len(),
            records,
        };
        serde_json::to_string_pretty(&report).context("Failed to serialize HistoryReport to JSON")
    } else {
        Ok(format_history_terminal(league, &path, &records, args.full))
    }
}

fn compact_timestamp(ts: &str) -> String {
    let trimmed = ts.trim();
    if trimmed.len() >= 19
        && trimmed.as_bytes().get(10) == Some(&b'T')
    {
        // "2026-12-18T08:15:32Z" -> "12-18 08:15:32"
        format!("{} {}", &trimmed[5..10], &trimmed[11..19])
    } else {
        truncate_chars(trimmed, 14)
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
}

fn fmt_div(v: f64) -> String {
    format!("{v:.2}d")
}

fn fmt_signed_div(v: f64) -> String {
    format!("{v:+.2}d")
}

/// Format persisted `CraftHistoryRecord`s (newest-first) as a crisp terminal table or full report.
pub fn format_history_terminal(
    league: &str,
    history_path: &Path,
    records: &[CraftHistoryRecord],
    full: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== Craft History: {} ({} recent item{}) ===",
        league,
        records.len(),
        if records.len() == 1 { "" } else { "s" }
    );
    let _ = writeln!(out, "File: {}", history_path.display());

    if records.is_empty() {
        let _ = writeln!(
            out,
            "No craft solves recorded yet. Hover an item in PoE2 and press Ctrl+C while Craft Lab is running."
        );
        return out;
    }

    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "  {:>2}  {:<14}  {:<24}  {:<12}  {:>4}  {:>5}  {:<11}  {:>7}  {:<8}  {:<16}  {:>7}  {:>8}  {:<18}",
        "#", "Time (UTC)", "Item", "Slot", "iLvl", "ES", "Eng/D/Src", "Sell", "Verdict", "Top Action", "EV", "Net", "Alt #2"
    );
    let _ = writeln!(out, "  {}", "-".repeat(156));

    for (idx, rec) in records.iter().enumerate() {
        let title = {
            let t = rec.display_title();
            if t.is_empty() {
                rec.slot_key.clone()
            } else {
                t
            }
        };
        let verdict = if rec.vendor_for_gold {
            "VENDOR".to_string()
        } else if !rec.top_badge.trim().is_empty() {
            rec.top_badge.trim().to_ascii_uppercase()
        } else {
            "STOP".to_string()
        };
        let action = if !rec.top_short_action.trim().is_empty() {
            rec.top_short_action.trim()
        } else if !rec.top_action.trim().is_empty() {
            rec.top_action.trim()
        } else {
            "Sell As-Is"
        };
        let es_col = rec
            .projected_es
            .or(rec.observed_es)
            .filter(|v| *v > 0.0)
            .map(|v| format!("{:.0}", v.round()))
            .unwrap_or_else(|| "-".to_string());
        let eng_short = match rec.engine.as_str() {
            "LiveSurface" => "LS",
            "GBDT" => "GB",
            "" => "-",
            other => other,
        };
        let src_short = match rec.source.as_str() {
            "desktop_ui" => "ui",
            "pcb_advise" => "cli",
            "hud" => "hud",
            "" => "-",
            other => other,
        };
        let depth_str = if rec.depth > 0 {
            format!("d{}", rec.depth)
        } else {
            "d-".to_string()
        };
        let meta_col = format!("{eng_short}/{depth_str}/{src_short}");
        let alt2_col = rec
            .alternatives
            .get(1)
            .map(|a| {
                let nm = if !a.short_action.is_empty() {
                    a.short_action.as_str()
                } else {
                    a.action.as_str()
                };
                format!("{} {:.1}d", truncate_chars(nm, 11), a.ev_div)
            })
            .unwrap_or_else(|| "-".to_string());

        let _ = writeln!(
            out,
            "  {:>2}  {:<14}  {:<24}  {:<12}  i{:<3}  {:>5}  {:<11}  {:>7}  {:<8}  {:<16}  {:>7}  {:>8}  {:<18}",
            idx + 1,
            compact_timestamp(&rec.timestamp_utc),
            truncate_chars(&title, 24),
            truncate_chars(&rec.slot_key, 12),
            rec.ilvl,
            es_col,
            truncate_chars(&meta_col, 11),
            fmt_div(rec.sell_div),
            truncate_chars(&verdict, 8),
            truncate_chars(action, 16),
            fmt_div(rec.top_ev_div),
            fmt_signed_div(rec.top_net_div),
            truncate_chars(&alt2_col, 18),
        );

        if full {
            let _ = writeln!(
                out,
                "      Action: {} | Cost: {} | Rarity: {} | Engine: {} (d{}, {:.1}ms, src={}) | Hash: {}",
                if rec.top_action.is_empty() {
                    action
                } else {
                    rec.top_action.as_str()
                },
                fmt_div(rec.top_cost_div),
                if rec.rarity.is_empty() {
                    "-"
                } else {
                    rec.rarity.as_str()
                },
                if rec.engine.is_empty() {
                    "-"
                } else {
                    rec.engine.as_str()
                },
                rec.depth,
                rec.elapsed_ms,
                if rec.source.is_empty() {
                    "-"
                } else {
                    rec.source.as_str()
                },
                if rec.hash.is_empty() {
                    "-"
                } else {
                    rec.hash.as_str()
                },
            );
            if !rec.click_target.trim().is_empty() {
                let _ = writeln!(out, "      Target: {}", rec.click_target.trim());
            }
            if !rec.plan_steps.is_empty() {
                let _ = writeln!(out, "      Plan:   {}", rec.plan_steps.join(" -> "));
            }
            if !rec.warnings.is_empty() {
                let _ = writeln!(out, "      Warn:   {}", rec.warnings.join(" | "));
            }
            if !rec.raw_text.trim().is_empty() {
                let _ = writeln!(out, "      Raw Item:");
                for line in rec.raw_text.lines() {
                    let _ = writeln!(out, "        {line}");
                }
            }
            let _ = writeln!(out);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::history::{
        CRAFT_HISTORY_SCHEMA_VERSION, append_history_record, hash_item_text,
    };

    fn sample_record(ts: &str, name: &str, base: &str, sell: f64, ev: f64, vendor: bool) -> CraftHistoryRecord {
        let raw = format!("Item Class: Boots\nRarity: Rare\n{name}\n{base}\nItem Level: 82");
        CraftHistoryRecord {
            schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
            timestamp_utc: ts.into(),
            league: "Conquerors of Wraeclast".into(),
            hash: hash_item_text(&raw),
            item_name: name.into(),
            base_type: base.into(),
            slot_key: "Boots (INT)".into(),
            ilvl: 82,
            rarity: "Rare".into(),
            sell_div: sell,
            top_action: if vendor {
                "Vendor for Gold".into()
            } else {
                "Greater Exalted Orb (Prefix)".into()
            },
            top_short_action: if vendor {
                "Vendor".into()
            } else {
                "Gr. Exalt P".into()
            },
            top_badge: if vendor {
                "VENDOR".into()
            } else {
                "CRAFT".into()
            },
            top_ev_div: ev,
            top_net_div: ev - sell,
            top_cost_div: if vendor { 0.0 } else { 0.25 },
            click_target: if vendor {
                String::new()
            } else {
                "P3: Open Prefix".into()
            },
            vendor_for_gold: vendor,
            source: "desktop_ui".into(),
            engine: "LiveSurface".into(),
            depth: 3,
            projected_es: Some(240.0),
            raw_text: raw,
            ..Default::default()
        }
    }

    #[test]
    fn history_terminal_and_json_format_cleanly() {
        let tmp = std::env::temp_dir().join(format!("pcb-history-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let path = resolve_history_file(Some(&tmp), "Conquerors of Wraeclast");

        // Empty state message
        let args_empty = HistoryArgs {
            limit: 20,
            league: None,
            json: false,
            full: false,
        };
        let empty_out = run_history(&args_empty, "Conquerors of Wraeclast", Some(&tmp))
            .expect("run empty history");
        assert!(empty_out.contains("0 recent items"));
        assert!(empty_out.contains("No craft solves recorded yet"));

        let r1 = sample_record("2026-12-18T08:00:00Z", "Junk Sole", "Bound Sandals", 0.01, 0.01, true);
        let r2 = sample_record("2026-12-18T08:05:12Z", "Grim Tread", "Sekhema Sandals", 5.50, 8.20, false);
        append_history_record(&path, &r1).unwrap();
        append_history_record(&path, &r2).unwrap();

        // Summary table
        let table = run_history(&args_empty, "Conquerors of Wraeclast", Some(&tmp))
            .expect("run table history");
        assert!(table.contains("2 recent items"));
        assert!(table.contains("Grim Tread"));
        assert!(table.contains("CRAFT"));
        assert!(table.contains("5.50d"));
        assert!(table.contains("8.20d"));
        assert!(table.contains("+2.70d"));
        assert!(table.contains("VENDOR"));

        // Full mode includes raw text + click target
        let args_full = HistoryArgs {
            limit: 1,
            league: None,
            json: false,
            full: true,
        };
        let full_out = run_history(&args_full, "Conquerors of Wraeclast", Some(&tmp))
            .expect("run full history");
        assert!(full_out.contains("1 recent item"));
        assert!(full_out.contains("P3: Open Prefix"));
        assert!(full_out.contains("Item Level: 82"));
        assert!(!full_out.contains("Junk Sole"));

        // JSON mode emits full structured report
        let args_json = HistoryArgs {
            limit: 20,
            league: None,
            json: true,
            full: false,
        };
        let json_out = run_history(&args_json, "Conquerors of Wraeclast", Some(&tmp))
            .expect("run json history");
        let parsed: HistoryReport = serde_json::from_str(&json_out).expect("parse history json");
        assert_eq!(parsed.count, 2);
        assert_eq!(parsed.records[0].item_name, "Grim Tread");
        assert_eq!(parsed.records[1].item_name, "Junk Sole");
        assert!(parsed.records[0].raw_text.contains("Sekhema Sandals"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
