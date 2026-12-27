//! `history` subcommand: inspect per-league persistent `craft_history.jsonl` entries
//! recorded by the Craft Lab solver (`pcb history [--limit 20] [--league <LEAGUE>] [--json] [--full]`).

use anyhow::{Context, Result};
use clap::Args;
use poe2_craft_solver::state::{
    SLOT_SCEPTRE, SLOT_STAFF, SLOT_WAND, is_attack_weapon_slot, slot_key_to_id,
};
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

/// Arguments for `pcb last` — ultra-compact, low-token inspection of the latest Ctrl+C item(s).
#[derive(Args, Debug, Clone)]
pub struct LastArgs {
    /// Number of most recent Ctrl+C solves to show (newest first).
    #[arg(default_value_t = 1)]
    pub count: usize,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON (`HistoryReport` with full `CraftHistoryRecord` entries) to stdout.
    #[arg(long)]
    pub json: bool,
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

/// Execute `pcb last [N]` (~10ms, ~70 tokens/item): compact header, P/S mods, verdict, alts & warnings.
pub fn run_last(
    args: &LastArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
) -> Result<String> {
    let path = resolve_history_file(explicit_state_dir, league);
    let records = read_history_tail(&path, args.count.max(1));
    if args.json {
        let report = HistoryReport {
            league: league.to_string(),
            history_path: path.display().to_string(),
            count: records.len(),
            records,
        };
        return serde_json::to_string_pretty(&report)
            .context("Failed to serialize LastReport to JSON");
    }
    Ok(format_last_brief(&records))
}

fn extract_compact_mods(raw_text: &str) -> (String, Vec<String>, Vec<String>, Vec<String>) {
    let mut quality = String::new();
    let mut prefixes: Vec<String> = Vec::new();
    let mut suffixes: Vec<String> = Vec::new();
    let mut plain_mods: Vec<String> = Vec::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Side {
        None,
        Prefix,
        Suffix,
    }
    let mut cur_side = Side::None;
    let mut cur_tag = String::new();
    let mut cur_lines: Vec<String> = Vec::new();
    let flush = |side: Side, tag: &str, lines: &mut Vec<String>, p: &mut Vec<String>, s: &mut Vec<String>| {
        if lines.is_empty() {
            return;
        }
        let body = lines.join(" / ");
        let entry = if tag.is_empty() {
            body
        } else {
            format!("{tag} {body}")
        };
        match side {
            Side::Prefix => p.push(entry),
            Side::Suffix => s.push(entry),
            Side::None => {}
        }
        lines.clear();
    };

    let mut saw_tagged_header = false;
    let mut section_idx = 0usize;
    for raw_ln in raw_text.lines() {
        let ln = raw_ln.trim();
        if ln.is_empty() {
            continue;
        }
        if ln.starts_with("--------") {
            flush(cur_side, &cur_tag, &mut cur_lines, &mut prefixes, &mut suffixes);
            cur_side = Side::None;
            cur_tag.clear();
            section_idx += 1;
            continue;
        }
        if let Some(rest) = ln.strip_prefix("Quality:") {
            let q = rest.split_whitespace().next().unwrap_or("");
            if !q.is_empty() {
                quality = format!("Q{}", q.trim_start_matches('+'));
            }
            continue;
        }
        if ln.starts_with('{') && ln.contains("Modifier") {
            flush(cur_side, &cur_tag, &mut cur_lines, &mut prefixes, &mut suffixes);
            saw_tagged_header = true;
            cur_side = if ln.contains("Prefix Modifier") {
                Side::Prefix
            } else if ln.contains("Suffix Modifier") {
                Side::Suffix
            } else {
                Side::None
            };
            let mut flags = String::new();
            if ln.contains("Fractured") {
                flags.push('F');
            }
            if ln.contains("Desecrated") {
                flags.push('D');
            }
            if ln.contains("Crafted") {
                flags.push('C');
            }
            let tier = ln
                .find("(Tier: ")
                .and_then(|i| {
                    let tail = &ln[i + 7..];
                    tail.find(')').map(|j| format!("T{}", tail[..j].trim()))
                })
                .unwrap_or_default();
            cur_tag = match (flags.is_empty(), tier.is_empty()) {
                (true, true) => String::new(),
                (false, true) => format!("[{flags}]"),
                (true, false) => tier,
                (false, false) => format!("[{flags},{tier}]"),
            };
            continue;
        }
        if cur_side != Side::None {
            let clean = ln.replace(" — Unscalable Value", "");
            cur_lines.push(clean);
        } else if !saw_tagged_header
            && section_idx >= 3
            && !ln.starts_with("Item ")
            && !ln.starts_with("Rarity:")
            && !ln.starts_with("Requires:")
            && !ln.starts_with("Sockets:")
            && !ln.starts_with("Energy Shield:")
            && !ln.starts_with("Armour:")
            && !ln.starts_with("Evasion")
            && !ln.starts_with("Note:")
            && !matches!(ln, "Fractured Item" | "Corrupted" | "Sanctified" | "Mirrored")
        {
            plain_mods.push(ln.replace(" — Unscalable Value", ""));
        }
    }
    flush(cur_side, &cur_tag, &mut cur_lines, &mut prefixes, &mut suffixes);
    (quality, prefixes, suffixes, plain_mods)
}

fn is_caster_weapon_slot(slot_id: u8) -> bool {
    matches!(slot_id, SLOT_WAND | SLOT_STAFF | SLOT_SCEPTRE)
}

fn extract_weapon_dps(raw_text: &str) -> Option<f64> {
    if raw_text.trim().is_empty() {
        return None;
    }
    let parsed = poe2_craft_solver::parse_poe2_item(raw_text, &poe2_craft_solver::Poe2Db::empty())
        .ok()?;
    (parsed.total_dps > 0.0).then_some(parsed.total_dps)
}

/// Normalize any legacy 0-indexed `P0` / `S0` slot prefix in persisted `click_target` strings
/// into human-facing 1-indexed `P1` / `S1` labels without double-shifting already 1-indexed strings.
fn normalize_click_target_display(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (prefix, rest) = match trimmed.split_once(':') {
        Some((p, r)) => (p.trim(), Some(r.trim())),
        None => (trimmed, None),
    };
    let has_zero_idx = prefix
        .split('+')
        .any(|tok| matches!(tok.trim(), "P0" | "p0" | "S0" | "s0"));
    if !has_zero_idx {
        return trimmed.to_string();
    }
    let fixed = poe2_craft_solver::format_target_slot_1based(prefix);
    match rest {
        Some(r) if !r.is_empty() => format!("{fixed}: {r}"),
        _ => fixed,
    }
}

/// Format recent `CraftHistoryRecord`s in ultra-compact, low-token form for rapid chat/agent checks.
pub fn format_last_brief(records: &[CraftHistoryRecord]) -> String {
    if records.is_empty() {
        return "No Ctrl+C solves in craft_history.jsonl yet.\n".to_string();
    }
    let mut out = String::new();
    for (idx, rec) in records.iter().enumerate() {
        let title = {
            let t = rec.display_title();
            if t.is_empty() {
                rec.slot_key.clone()
            } else {
                t
            }
        };
        let (qual, prefixes, suffixes, plain_mods) = extract_compact_mods(&rec.raw_text);
        let is_sanctified = rec.raw_text.lines().any(|l| l.trim() == "Sanctified");
        let mut flags: Vec<&str> = Vec::new();
        if is_sanctified {
            flags.push("Sanctified");
        } else if rec.is_corrupted {
            flags.push("Corrupted");
        }
        if rec.is_fractured {
            flags.push("Frac");
        }
        if rec.is_desecrated {
            flags.push("Desec");
        }
        if rec.has_horror {
            flags.push("Horror");
        }
        let slot_id = slot_key_to_id(&rec.slot_key);
        let stat_bit = if is_attack_weapon_slot(slot_id) {
            extract_weapon_dps(&rec.raw_text)
                .or_else(|| rec.projected_es.filter(|v| *v > 0.0))
                .map(|dps| format!(" | DPS {:.0}", dps.round()))
                .unwrap_or_default()
        } else if is_caster_weapon_slot(slot_id) {
            String::new()
        } else {
            match (rec.observed_es, rec.projected_es) {
                (Some(o), Some(p)) if o > 0.0 && (p - o).abs() >= 1.0 => {
                    format!(" | ES {:.0}->{:.0}", o.round(), p.round())
                }
                (_, Some(p)) if p > 0.0 => format!(" | ES {:.0}", p.round()),
                (Some(o), _) if o > 0.0 => format!(" | ES {:.0}", o.round()),
                _ => String::new(),
            }
        };
        let qual_bit = if qual.is_empty() {
            String::new()
        } else {
            format!(" {qual}")
        };
        let sock_bit = if rec.sockets > 0 {
            format!(" {}S", rec.sockets)
        } else {
            String::new()
        };
        let flag_bit = if flags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", flags.join(","))
        };
        let _ = writeln!(
            out,
            "#{} {} | {} i{}{}{}{} | P{}/S{}{} ({})",
            idx + 1,
            title,
            rec.slot_key,
            rec.ilvl,
            sock_bit,
            qual_bit,
            stat_bit,
            rec.n_prefixes,
            rec.n_suffixes,
            flag_bit,
            compact_timestamp(&rec.timestamp_utc),
        );
        if !prefixes.is_empty() {
            let _ = writeln!(out, "  P: {}", prefixes.join(" | "));
        }
        if !suffixes.is_empty() {
            let _ = writeln!(out, "  S: {}", suffixes.join(" | "));
        }
        if prefixes.is_empty() && suffixes.is_empty() && !plain_mods.is_empty() {
            let _ = writeln!(out, "  M: {}", plain_mods.join(" | "));
        }
        let act = if !rec.top_short_action.trim().is_empty() {
            rec.top_short_action.trim()
        } else if !rec.top_action.trim().is_empty() {
            rec.top_action.trim()
        } else {
            "Sell As-Is"
        };
        let tgt = {
            let clean_tgt = normalize_click_target_display(&rec.click_target);
            if !clean_tgt.is_empty() {
                format!(" -> {clean_tgt}")
            } else {
                String::new()
            }
        };
        let eng_bit = if rec.live_comps_count > 0 {
            format!(" | {} ({}c)", rec.engine, rec.live_comps_count)
        } else if !rec.engine.is_empty() {
            format!(" | {}", rec.engine)
        } else {
            String::new()
        };
        let ask_bit = if let Some(ask_d) = rec.listed_ask_div {
            let profit = rec.top_ev_div - ask_d;
            let ask_lbl = rec
                .listed_ask_label
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| fmt_div(ask_d));
            if profit >= 2.0 {
                format!(" | BUY +{profit:.1}d (Ask {ask_lbl})")
            } else if profit >= 0.0 {
                format!(" | EVEN +{profit:.1}d (Ask {ask_lbl})")
            } else {
                format!(" | PASS {profit:+.1}d (Ask {ask_lbl})")
            }
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "  #1 {act}{tgt} | Sell {:.2}d | EV {:.2}d | Net {:+.2}d | Cost {:.2}d{ask_bit}{eng_bit}",
            rec.sell_div, rec.top_ev_div, rec.top_net_div, rec.top_cost_div
        );
        if rec.alternatives.len() > 1 {
            let alts: Vec<String> = rec
                .alternatives
                .iter()
                .skip(1)
                .take(2)
                .enumerate()
                .map(|(i, a)| {
                    let nm = if !a.short_action.is_empty() {
                        a.short_action.as_str()
                    } else {
                        a.action.as_str()
                    };
                    format!("#{} {} ({:.2}d, {:+.2}d)", i + 2, nm, a.ev_div, a.net_div)
                })
                .collect();
            let _ = writeln!(out, "  Alts: {}", alts.join(" | "));
        }
        if !rec.warnings.is_empty() {
            let _ = writeln!(out, "  Warn: {}", rec.warnings.join(" | "));
        }
    }
    out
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
        "  {:>2}  {:<14}  {:<24}  {:<12}  {:>4}  {:>7}  {:<11}  {:>7}  {:<8}  {:<16}  {:>7}  {:>8}  {:<18}",
        "#", "Time (UTC)", "Item", "Slot", "iLvl", "ES/DPS", "Eng/D/Src", "Sell", "Verdict", "Top Action", "EV", "Net", "Alt #2"
    );
    let _ = writeln!(out, "  {}", "-".repeat(158));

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
        let slot_id = slot_key_to_id(&rec.slot_key);
        let es_col = if is_attack_weapon_slot(slot_id) {
            extract_weapon_dps(&rec.raw_text)
                .or_else(|| rec.projected_es.filter(|v| *v > 0.0))
                .map(|dps| format!("{:.0}dps", dps.round()))
                .unwrap_or_else(|| "-".to_string())
        } else if is_caster_weapon_slot(slot_id) {
            "-".to_string()
        } else {
            rec.projected_es
                .or(rec.observed_es)
                .filter(|v| *v > 0.0)
                .map(|v| format!("{:.0}", v.round()))
                .unwrap_or_else(|| "-".to_string())
        };
        let eng_short = match rec.engine.as_str() {
            "V3Advisor" | "V3" => "V3",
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
            "  {:>2}  {:<14}  {:<24}  {:<12}  i{:<3}  {:>7}  {:<11}  {:>7}  {:<8}  {:<16}  {:>7}  {:>8}  {:<18}",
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
            let clean_tgt = normalize_click_target_display(&rec.click_target);
            if !clean_tgt.is_empty() {
                let _ = writeln!(out, "      Target: {clean_tgt}");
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
            engine: "V3Advisor".into(),
            depth: 1,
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

        // `pcb last` ultra-compact brief output + `--json` mode
        let last_out = run_last(
            &LastArgs {
                count: 1,
                league: None,
                json: false,
            },
            "Conquerors of Wraeclast",
            Some(&tmp),
        )
        .expect("run last");
        assert!(last_out.contains("Grim Tread"));
        assert!(last_out.contains("Sell 5.50d | EV 8.20d | Net +2.70d"));
        assert!(!last_out.contains("Junk Sole"));

        let last_json = run_last(
            &LastArgs {
                count: 1,
                league: None,
                json: true,
            },
            "Conquerors of Wraeclast",
            Some(&tmp),
        )
        .expect("run last --json");
        let last_parsed: HistoryReport =
            serde_json::from_str(&last_json).expect("parse pcb last --json");
        assert_eq!(last_parsed.count, 1);
        assert_eq!(last_parsed.records[0].item_name, "Grim Tread");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn format_last_brief_and_history_never_print_es_for_attack_or_caster_weapons() {
        let xbow_raw = "\
Item Class: Crossbows
Rarity: Rare
Honour Core
Infernal Crossbow
--------
Physical Damage: 25-149 (augmented)
Elemental Damage: 127-239 (fire), 31-54 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.50
--------
Sockets: S S
--------
Item Level: 82";

        let mut xbow_rec = sample_record(
            "2026-12-21T10:00:00Z",
            "Honour Core",
            "Infernal Crossbow",
            1.50,
            2.80,
            false,
        );
        xbow_rec.slot_key = "Crossbow".into();
        xbow_rec.projected_es = Some(495.0); // legacy JSONL row that stored DPS in projected_es
        xbow_rec.raw_text = xbow_raw.into();

        let mut sword_rec = sample_record(
            "2026-12-21T10:05:00Z",
            "Honour Stinger",
            "Balanced Longsword",
            4.00,
            6.50,
            false,
        );
        sword_rec.slot_key = "Two-Hand Sword".into();
        sword_rec.projected_es = Some(495.0);
        sword_rec.raw_text = "Item Class: Two Hand Swords\nRarity: Rare\nHonour Stinger\nBalanced Longsword\nItem Level: 82".into();

        let mut wand_rec = sample_record(
            "2026-12-21T10:10:00Z",
            "Corruption Song",
            "Attuned Wand",
            2.00,
            3.00,
            false,
        );
        wand_rec.slot_key = "Wand".into();
        wand_rec.projected_es = Some(495.0);
        wand_rec.raw_text = "Item Class: Wands\nRarity: Rare\nCorruption Song\nAttuned Wand\nItem Level: 82".into();

        let brief = format_last_brief(&[xbow_rec.clone(), sword_rec.clone(), wand_rec.clone()]);
        assert!(
            !brief.contains("ES 495") && !brief.contains("| ES "),
            "weapon brief must NEVER print ES 495, got:\n{brief}"
        );
        assert!(
            brief.contains("| DPS "),
            "attack weapon brief should display DPS, got:\n{brief}"
        );

        let table = format_history_terminal(
            "Conquerors of Wraeclast",
            Path::new("craft_history.jsonl"),
            &[xbow_rec, sword_rec, wand_rec],
            false,
        );
        assert!(
            table.contains("dps") && !table.contains("ES 495"),
            "history table should label attack weapon DPS cleanly, got:\n{table}"
        );
    }

    #[test]
    fn note_buyout_parses_div_chaos_exalt_and_formats_last_brief() {
        use poe2_craft_solver::{
            Poe2Db, buyout_note_to_div, format_buyout_compact, parse_buyout_note, parse_poe2_item,
        };

        assert_eq!(
            parse_buyout_note("Note: ~b/o 5 divine"),
            Some((5.0, "divine".to_string()))
        );
        assert_eq!(
            parse_buyout_note("Note: ~price 80 chaos"),
            Some((80.0, "chaos".to_string()))
        );
        assert_eq!(
            parse_buyout_note("Note: ~b/o 200 exalted"),
            Some((200.0, "exalted".to_string()))
        );
        assert_eq!(
            parse_buyout_note("Note: ~b/o 1/2 divine"),
            Some((0.5, "divine".to_string()))
        );
        assert_eq!(buyout_note_to_div(5.0, "divine", 25.0, 250.0), Some(5.0));
        assert_eq!(buyout_note_to_div(75.0, "chaos", 25.0, 250.0), Some(3.0));
        assert_eq!(buyout_note_to_div(250.0, "exalted", 25.0, 250.0), Some(1.0));
        assert_eq!(format_buyout_compact(5.0, "divine", 5.0), "5d");
        assert_eq!(format_buyout_compact(80.0, "chaos", 3.2), "80c");
        assert_eq!(format_buyout_compact(200.0, "exalted", 0.8), "200ex");

        let raw = "Item Class: Gloves\nRarity: Rare\nGale Grip\nSirenscale Gloves\n--------\nEnergy Shield: 200 (augmented)\nSockets: S S\n--------\nItem Level: 81\n--------\n+32 to Intelligence\n--------\nNote: ~b/o 5 divine";
        let parsed = parse_poe2_item(raw, &Poe2Db::empty()).expect("parse merchant item");
        assert_eq!(parsed.note_buyout, Some((5.0, "divine".to_string())));

        let mut buy_rec = sample_record("2026-12-22T18:00:00Z", "Snipe Boot", "Sekhema Sandals", 12.0, 24.8, false);
        buy_rec.listed_ask_div = Some(5.0);
        buy_rec.listed_ask_label = Some("5d".into());

        let mut pass_rec = sample_record("2026-12-22T18:01:00Z", "Overpriced Boot", "Sekhema Sandals", 5.5, 5.5, false);
        pass_rec.listed_ask_div = Some(9.0);
        pass_rec.listed_ask_label = Some("9d".into());

        let brief = format_last_brief(&[buy_rec, pass_rec]);
        assert!(
            brief.contains("BUY +19.8d (Ask 5d)"),
            "pcb last brief must display BUY snipe profit badge, got:\n{brief}"
        );
        assert!(
            brief.contains("PASS -3.5d (Ask 9d)"),
            "pcb last brief must display PASS badge when ask exceeds EV, got:\n{brief}"
        );
    }
}
