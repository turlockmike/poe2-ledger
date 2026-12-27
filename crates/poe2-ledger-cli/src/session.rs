//! `pcb session`: Ultra-compact (~15ms, zero network) V3 session cockpit summarizing:
//! - Bankroll (`state.json`: Total Stash / Orbs / Ritual / Essence / Abyss)
//! - Ange Sales (`ange_sales.json`: Today rev & count, 24h rev & count, 3 most recent sales)
//! - Craft Lab Telemetry (`craft_history.jsonl`: today's solves, p50/p95/max ms latency, top item)
//! - V3 Engine & Cache Health (`poe2price` binary, `poe2price_cache.json`, `live_comps_cache.json`, `recipes_eval_cache.json`)

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use clap::Args;
use poe2_core::state::PlayerState;
use poe2_merchant::{
    CraftHistoryRecord, ange_sales_path, craft_history_path, league_dir_under,
    live_comps_cache_path, load_ange_sales_cache, load_local_factor_model, load_model_overrides,
    local_factor_model_path, recipes_eval_cache_path, resolve_league_dir,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Arguments for `pcb session`.
#[derive(Args, Debug, Clone)]
pub struct SessionArgs {
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON to stdout for scripts and AI agents.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BankrollSnapshot {
    pub present: bool,
    pub total_stash_div: f64,
    pub orbs_div: f64,
    pub ritual_div: f64,
    pub essence_div: f64,
    pub abyss_div: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecentSaleBrief {
    pub title: String,
    pub price_label: String,
    pub price_div: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AngeSessionSnapshot {
    pub present: bool,
    pub today_div: f64,
    pub today_count: usize,
    pub h24_div: f64,
    pub h24_count: usize,
    pub recent: Vec<RecentSaleBrief>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CraftTelemetrySnapshot {
    pub today_solves: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_item: Option<String>,
    pub top_item_sell_div: f64,
    pub top_item_ev_div: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheHealthEntry {
    pub name: String,
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_mins: Option<u64>,
    pub entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct V3EngineHealth {
    pub local_model_slots: usize,
    pub local_model_curves: usize,
    pub manual_overrides: usize,
    pub caches: Vec<CacheHealthEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionReport {
    pub league: String,
    pub league_dir: String,
    pub generated_at_utc: String,
    pub bankroll: BankrollSnapshot,
    pub ange: AngeSessionSnapshot,
    pub craft_lab: CraftTelemetrySnapshot,
    pub v3_health: V3EngineHealth,
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (((sorted.len() - 1) as f64) * p.clamp(0.0, 1.0)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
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

fn read_bankroll(league_dir: &Path, state_dir: &Path) -> BankrollSnapshot {
    let league_state = league_dir.join("state.json");
    let path = if league_state.is_file() {
        league_state
    } else {
        let root_state = state_dir.join("state.json");
        if root_state.is_file() {
            root_state
        } else {
            return BankrollSnapshot::default();
        }
    };
    let st = PlayerState::load_or_default(&path);
    let mut orbs_div = 0.0;
    let mut ritual_div = 0.0;
    let mut essence_div = 0.0;
    let mut abyss_div = 0.0;
    for (k, tab) in &st.stash {
        let kl = format!("{} {}", k, tab.kind).to_ascii_lowercase();
        if kl.contains("currency") || kl.contains("orb") {
            orbs_div += tab.total_div;
        } else if kl.contains("ritual") {
            ritual_div += tab.total_div;
        } else if kl.contains("essence") {
            essence_div += tab.total_div;
        } else if kl.contains("abyss") {
            abyss_div += tab.total_div;
        }
    }
    BankrollSnapshot {
        present: true,
        total_stash_div: st.stash_total_div,
        orbs_div,
        ritual_div,
        essence_div,
        abyss_div,
    }
}

fn read_ange_snapshot(league_dir: &Path, now_utc: DateTime<Utc>) -> AngeSessionSnapshot {
    let path = ange_sales_path(league_dir);
    let Some(snap) = load_ange_sales_cache(&path) else {
        return AngeSessionSnapshot::default();
    };
    let summary = snap.summarize(now_utc);
    let recent: Vec<RecentSaleBrief> = snap
        .sales
        .iter()
        .take(3)
        .map(|s| {
            let title = if !s.item_name.trim().is_empty() {
                s.item_name.trim().to_string()
            } else {
                s.display_title()
            };
            RecentSaleBrief {
                title,
                price_label: s.price_label.clone(),
                price_div: s.price_div,
            }
        })
        .collect();
    AngeSessionSnapshot {
        present: true,
        today_div: summary.today_div,
        today_count: summary.today_count,
        h24_div: summary.h24_div,
        h24_count: summary.h24_count,
        recent,
    }
}

fn read_craft_telemetry(league_dir: &Path, now_utc: DateTime<Utc>) -> CraftTelemetrySnapshot {
    let path = craft_history_path(league_dir);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return CraftTelemetrySnapshot::default();
    };
    let today_date = now_utc.date_naive();
    let mut today_solves = 0usize;
    let mut latencies: Vec<f64> = Vec::new();
    let mut top_item: Option<String> = None;
    let mut top_score = -1.0f64;
    let mut top_sell = 0.0f64;
    let mut top_ev = 0.0f64;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(rec.timestamp_utc.trim()) else {
            continue;
        };
        if dt.with_timezone(&Utc).date_naive() != today_date {
            continue;
        }
        today_solves += 1;
        if rec.elapsed_ms.is_finite() && rec.elapsed_ms > 0.0 {
            latencies.push(rec.elapsed_ms);
        }
        let score = rec.sell_div.max(rec.top_ev_div);
        if score > top_score {
            top_score = score;
            top_sell = rec.sell_div;
            top_ev = rec.top_ev_div;
            let title = rec.display_title();
            top_item = Some(if title.is_empty() {
                rec.slot_key.clone()
            } else {
                title
            });
        }
    }

    latencies.sort_by(|a, b| a.total_cmp(b));
    let p50_ms = percentile_sorted(&latencies, 0.50);
    let p95_ms = percentile_sorted(&latencies, 0.95);
    let max_ms = latencies.last().copied().unwrap_or(0.0);

    CraftTelemetrySnapshot {
        today_solves,
        p50_ms: (p50_ms * 10.0).round() * 0.1,
        p95_ms: (p95_ms * 10.0).round() * 0.1,
        max_ms: (max_ms * 10.0).round() * 0.1,
        top_item,
        top_item_sell_div: (top_sell * 100.0).round() * 0.01,
        top_item_ev_div: (top_ev * 100.0).round() * 0.01,
    }
}

fn inspect_json_cache(name: &str, path: &Path, now_epoch_s: u64) -> CacheHealthEntry {
    let Ok(meta) = std::fs::metadata(path) else {
        return CacheHealthEntry {
            name: name.to_string(),
            present: false,
            age_mins: None,
            entries: 0,
        };
    };
    let age_mins = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| now_epoch_s.saturating_sub(d.as_secs()) / 60);
    let entries = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| {
            v.get("entries")
                .and_then(|e| e.as_object().map(|m| m.len()))
                .or_else(|| v.as_object().map(|m| m.len()))
        })
        .unwrap_or(0);
    CacheHealthEntry {
        name: name.to_string(),
        present: true,
        age_mins,
        entries,
    }
}

fn read_v3_health(league_dir: &Path, league: &str, now_epoch_s: u64) -> V3EngineHealth {
    let model = load_local_factor_model(league_dir, league);
    let overrides = load_model_overrides(league_dir);
    let caches = vec![
        inspect_json_cache(
            "local_model",
            &local_factor_model_path(league_dir),
            now_epoch_s,
        ),
        inspect_json_cache("live_comps", &live_comps_cache_path(league_dir), now_epoch_s),
        inspect_json_cache("recipes", &recipes_eval_cache_path(league_dir), now_epoch_s),
    ];
    V3EngineHealth {
        local_model_slots: model.slots.len(),
        local_model_curves: model.total_mod_curves(),
        manual_overrides: overrides.total_overrides(),
        caches,
    }
}

/// Build a zero-network [`SessionReport`] at an explicit UTC timestamp (pure & unit-testable).
pub fn build_session_report(
    league: &str,
    league_dir: &Path,
    state_dir: &Path,
    now_utc: DateTime<Utc>,
) -> SessionReport {
    let now_epoch_s = now_utc.timestamp().max(0) as u64;
    SessionReport {
        league: league.to_string(),
        league_dir: league_dir.display().to_string(),
        generated_at_utc: now_utc.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        bankroll: read_bankroll(league_dir, state_dir),
        ange: read_ange_snapshot(league_dir, now_utc),
        craft_lab: read_craft_telemetry(league_dir, now_utc),
        v3_health: read_v3_health(league_dir, league, now_epoch_s),
    }
}

/// Format a [`SessionReport`] into an ultra-compact terminal cockpit.
pub fn format_session_cockpit(rep: &SessionReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== Session Cockpit ({}) ===", rep.league);

    if rep.bankroll.present {
        let b = &rep.bankroll;
        let _ = writeln!(
            out,
            "Bankroll: {:.1}d total | Orbs {:.1}d · Ritual {:.1}d · Essence {:.1}d · Abyss {:.1}d",
            b.total_stash_div, b.orbs_div, b.ritual_div, b.essence_div, b.abyss_div
        );
    } else {
        let _ = writeln!(out, "Bankroll: no state.json");
    }

    if rep.ange.present {
        let a = &rep.ange;
        let recent_str = if a.recent.is_empty() {
            "none".to_string()
        } else {
            a.recent
                .iter()
                .map(|r| format!("{} ({})", truncate_chars(&r.title, 20), r.price_label))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = writeln!(
            out,
            "Ange: Today {:.1}d ({}) | 24h {:.1}d ({}) | Recent3: {recent_str}",
            a.today_div, a.today_count, a.h24_div, a.h24_count
        );
    } else {
        let _ = writeln!(out, "Ange: no ange_sales.json");
    }

    let c = &rep.craft_lab;
    if c.today_solves > 0 {
        let top_bit = match &c.top_item {
            Some(nm) => format!(
                " | Top: {} ({:.1}d / EV {:.1}d)",
                truncate_chars(nm, 22),
                c.top_item_sell_div,
                c.top_item_ev_div
            ),
            None => String::new(),
        };
        let _ = writeln!(
            out,
            "Craft Lab: {} solves today | p50 {:.0}ms / p95 {:.0}ms / max {:.0}ms{top_bit}",
            c.today_solves, c.p50_ms, c.p95_ms, c.max_ms
        );
    } else {
        let _ = writeln!(out, "Craft Lab: 0 solves today");
    }

    let ml_tag = format!(
        "Native ML ({} slots / {} curves / {} ov)",
        rep.v3_health.local_model_slots,
        rep.v3_health.local_model_curves,
        rep.v3_health.manual_overrides
    );
    let cache_bits: Vec<String> = rep
        .v3_health
        .caches
        .iter()
        .map(|ch| {
            if ch.present {
                let age = ch
                    .age_mins
                    .map(|m| format!("{m}m"))
                    .unwrap_or_else(|| "?".to_string());
                format!("{} {} ({})", ch.name, ch.entries, age)
            } else {
                format!("{} --", ch.name)
            }
        })
        .collect();
    let _ = writeln!(out, "V3 Engine: {ml_tag} | {}", cache_bits.join(" · "));

    out
}

/// Execute `pcb session` (zero network, local league disk read only).
pub fn run_session(
    args: &SessionArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
) -> Result<String> {
    let league_dir = match explicit_state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    };
    let report = build_session_report(league, &league_dir, state_dir, Utc::now());
    if args.json {
        serde_json::to_string_pretty(&report).context("serialize SessionReport to JSON")
    } else {
        Ok(format_session_cockpit(&report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use poe2_core::state::{PricedItemCount, StashTabState};
    use poe2_merchant::{
        append_history_record, parse_ange_history_json, save_ange_sales_cache_atomic,
    };
    use std::collections::HashMap;

    #[test]
    fn session_cockpit_aggregates_bankroll_ange_telemetry_and_v3_caches() {
        let dir = std::env::temp_dir().join(format!("pcb-session-v3-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_dir_under(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let now = Utc.with_ymd_and_hms(2026, 12, 26, 16, 0, 0).unwrap();

        // 1. state.json
        let mut stash = HashMap::new();
        for (kind, total) in [
            ("Currency", 95.5),
            ("Ritual", 18.0),
            ("Essence", 11.2),
            ("Abyss", 7.3),
        ] {
            stash.insert(
                kind.to_string(),
                StashTabState {
                    kind: kind.to_string(),
                    seen_at: now,
                    total_div: total,
                    items: vec![PricedItemCount {
                        name: format!("{kind} Item"),
                        count: 1,
                        unit_div: total,
                        total_div: total,
                    }],
                },
            );
        }
        let st = PlayerState {
            league: league.into(),
            stash_total_div: 132.0,
            stash,
            ..PlayerState::default()
        };
        std::fs::write(lg_dir.join("state.json"), serde_json::to_string(&st).unwrap()).unwrap();

        // 2. ange_sales.json
        let ange_raw = serde_json::json!({
            "result": [
                {
                    "item_id": "a1",
                    "time": "2026-12-26T15:00:00Z",
                    "price": { "amount": 40, "currency": "divine" },
                    "item": { "name": "Miracle Grip", "baseType": "Sirenscale Gloves", "ilvl": 82, "extended": { "category": "armour", "subcategories": ["gloves"] } }
                },
                {
                    "item_id": "a2",
                    "time": "2026-12-26T11:30:00Z",
                    "price": { "amount": 12, "currency": "divine" },
                    "item": { "name": "Ghoul Road", "baseType": "Sekhema Sandals", "ilvl": 82, "extended": { "category": "armour", "subcategories": ["boots"] } }
                }
            ]
        });
        let snap = parse_ange_history_json(&ange_raw, league, 250.0, 22.5, now);
        save_ange_sales_cache_atomic(&ange_sales_path(&lg_dir), &snap).unwrap();

        // 3. craft_history.jsonl
        let hist_path = craft_history_path(&lg_dir);
        for (idx, (ts, name, sell, ev, ms)) in [
            ("2026-12-26T12:00:00Z", "Brimstone Knuckle", 14.0, 18.0, 120.0),
            ("2026-12-26T14:00:00Z", "Miracle Grip", 38.5, 44.0, 140.0),
        ]
        .into_iter()
        .enumerate()
        {
            append_history_record(
                &hist_path,
                &CraftHistoryRecord {
                    schema_version: 2,
                    timestamp_utc: ts.into(),
                    league: league.into(),
                    hash: format!("hash{idx}"),
                    item_name: name.into(),
                    base_type: "Base".into(),
                    slot_key: "Gloves (INT)".into(),
                    sell_div: sell,
                    top_ev_div: ev,
                    elapsed_ms: ms,
                    engine: "V3Advisor".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // 4. Write a sample recipes_eval_cache.json
        std::fs::write(
            recipes_eval_cache_path(&lg_dir),
            r#"{"schema_version":1,"entries":{"k1":{},"k2":{}}}"#,
        )
        .unwrap();

        let rep = build_session_report(league, &lg_dir, &dir, now);
        assert!(rep.bankroll.present);
        assert!((rep.bankroll.total_stash_div - 132.0).abs() < 1e-6);
        assert!(rep.ange.present);
        assert_eq!(rep.ange.today_count, 2);
        assert_eq!(rep.craft_lab.today_solves, 2);
        assert_eq!(rep.v3_health.caches.len(), 3);
        let rec_cache = rep
            .v3_health
            .caches
            .iter()
            .find(|c| c.name == "recipes")
            .unwrap();
        assert!(rec_cache.present);
        assert_eq!(rec_cache.entries, 2);

        let txt = format_session_cockpit(&rep);
        assert!(txt.contains("Bankroll: 132.0d total"));
        assert!(txt.contains("Ange: Today 52.0d (2)"));
        assert!(txt.contains("Recent3: Miracle Grip (40d), Ghoul Road (12d)"), "txt={txt}");
        assert!(!txt.contains("Top3:"), "must use Recent3 instead of Top3: {txt}");
        assert!(txt.contains("Craft Lab: 2 solves today"));
        assert!(txt.contains("V3 Engine:"));
        assert!(txt.contains("recipes 2"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
