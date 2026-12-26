//! `pcb session`: Ultra-compact (~15ms, ~110 tokens, zero network) session cockpit summarizing:
//! - Bankroll (`state.json`: Total Stash / Orbs / Ritual / Essence / Abyss)
//! - Ange Sales (`ange_sales.json`: Today rev & count, 24h rev & count, Top 3 recent sales)
//! - Craft Lab Telemetry (`craft_history.jsonl`: today's solves, p50/p95/max ms latency health, top item)
//! - Live Surface Health (all 16 configured slots: age, listing count, `[STALE]` if > 6h or missing)

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use clap::Args;
use poe2_core::state::PlayerState;
use poe2_merchant::live_surface::{
    LIVE_SURFACE_STALE_WARN_SECS, SUPPORTED_SURFACE_SLOTS, load_live_surface,
};
use poe2_merchant::{
    CraftHistoryRecord, ange_sales_path, craft_history_path, league_dir_under,
    live_surface_path, load_ange_sales_cache, resolve_league_dir,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

/// Surface staleness threshold for `pcb session` `[STALE]` badge (6 hours).
pub const SESSION_SURFACE_STALE_SECS: u64 = LIVE_SURFACE_STALE_WARN_SECS;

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
    pub healthy_under_100ms: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_item: Option<String>,
    pub top_item_sell_div: f64,
    pub top_item_ev_div: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurfaceHealthEntry {
    pub slot_key: String,
    pub short_label: String,
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_mins: Option<u64>,
    pub listings: usize,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionReport {
    pub league: String,
    pub league_dir: String,
    pub generated_at_utc: String,
    pub bankroll: BankrollSnapshot,
    pub ange: AngeSessionSnapshot,
    pub craft_lab: CraftTelemetrySnapshot,
    pub surfaces: Vec<SurfaceHealthEntry>,
}

fn short_surface_label(slot_key: &str) -> &'static str {
    match slot_key {
        "Boots (INT)" => "Boots",
        "Boots (DEX/INT)" => "Boots-DI",
        "Gloves (INT)" => "Gloves",
        "Gloves (STR)" => "Gloves-STR",
        "Gloves (STR/DEX)" => "Gloves-SD",
        "Gloves (STR/INT)" => "Gloves-SI",
        "Gloves (DEX/INT)" => "Gloves-DI",
        "Helmet (INT)" => "Helmet",
        "Focus" => "Focus",
        "Tower Shield" => "Tower-Sh",
        "Crest Shield" => "Crest-Sh",
        "Body Armour (INT)" => "Body",
        "Amulet" => "Amulet",
        "Two-Hand Sword" => "2H-Sword",
        "Crossbow" => "Crossbow",
        "Sceptre" => "Sceptre",
        "Ring" => "Ring",
        "Belt" => "Belt",
        "Wand" => "Wand",
        "Quarterstaff" => "QStaff",
        "Bow" => "Bow",
        "Quiver" => "Quiver",
        "Sapphire Jewel" => "Sapphire",
        "Ruby Jewel" => "Ruby",
        "Emerald Jewel" => "Emerald",
        _ => "Slot",
    }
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
        return CraftTelemetrySnapshot {
            healthy_under_100ms: true,
            ..Default::default()
        };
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
    let healthy_under_100ms = latencies.is_empty() || p95_ms < 100.0;

    CraftTelemetrySnapshot {
        today_solves,
        p50_ms: (p50_ms * 10.0).round() * 0.1,
        p95_ms: (p95_ms * 10.0).round() * 0.1,
        max_ms: (max_ms * 10.0).round() * 0.1,
        healthy_under_100ms,
        top_item,
        top_item_sell_div: (top_sell * 100.0).round() * 0.01,
        top_item_ev_div: (top_ev * 100.0).round() * 0.01,
    }
}

fn read_surface_health(league_dir: &Path, now_epoch_s: u64) -> Vec<SurfaceHealthEntry> {
    SUPPORTED_SURFACE_SLOTS
        .iter()
        .map(|&slot_key| {
            let path = live_surface_path(league_dir, slot_key);
            match load_live_surface(&path) {
                Some(surf) => {
                    let age_secs = now_epoch_s.saturating_sub(surf.fetched_at_epoch_s);
                    let age_mins = age_secs / 60;
                    let stale = age_secs > SESSION_SURFACE_STALE_SECS;
                    SurfaceHealthEntry {
                        slot_key: slot_key.to_string(),
                        short_label: short_surface_label(slot_key).to_string(),
                        present: true,
                        age_mins: Some(age_mins),
                        listings: surf.listings.len(),
                        stale,
                    }
                }
                None => SurfaceHealthEntry {
                    slot_key: slot_key.to_string(),
                    short_label: short_surface_label(slot_key).to_string(),
                    present: false,
                    age_mins: None,
                    listings: 0,
                    stale: true,
                },
            }
        })
        .collect()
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
        surfaces: read_surface_health(league_dir, now_epoch_s),
    }
}

/// Format a [`SessionReport`] into an ultra-compact (~110-token) terminal cockpit.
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
            "Ange: Today {:.1}d ({}) | 24h {:.1}d ({}) | Top3: {recent_str}",
            a.today_div, a.today_count, a.h24_div, a.h24_count
        );
    } else {
        let _ = writeln!(out, "Ange: no ange_sales.json");
    }

    let c = &rep.craft_lab;
    let health_badge = if c.healthy_under_100ms {
        "[OK <100ms]"
    } else {
        "[SLOW >=100ms]"
    };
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
            "Craft Lab: {} solves today | p50 {:.0}ms / p95 {:.0}ms / max {:.0}ms {health_badge}{top_bit}",
            c.today_solves, c.p50_ms, c.p95_ms, c.max_ms
        );
    } else {
        let _ = writeln!(out, "Craft Lab: 0 solves today {health_badge}");
    }

    let fmt_surf = |e: &SurfaceHealthEntry| -> String {
        if e.present {
            let mins = e.age_mins.unwrap_or(0);
            if e.stale {
                format!("{} {}m/{} [STALE]", e.short_label, mins, e.listings)
            } else {
                format!("{} {}m/{}", e.short_label, mins, e.listings)
            }
        } else {
            format!("{} -- [STALE]", e.short_label)
        }
    };
    let chunks: Vec<&[SurfaceHealthEntry]> = rep.surfaces.chunks(4).collect();
    let total_rows = chunks.len().max(1);
    for (idx, chunk) in chunks.into_iter().enumerate() {
        let row: Vec<String> = chunk.iter().map(fmt_surf).collect();
        let _ = writeln!(
            out,
            "Surfaces ({}/{}): {}",
            idx + 1,
            total_rows,
            row.join(" | ")
        );
    }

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
    use poe2_merchant::live_surface::{
        LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, SurfaceListing, save_live_surface_atomic,
    };
    use poe2_merchant::{
        append_history_record, parse_ange_history_json, save_ange_sales_cache_atomic,
    };
    use std::collections::HashMap;

    fn dummy_listing(id: &str) -> SurfaceListing {
        SurfaceListing {
            id: id.into(),
            name: "Item".into(),
            base_type: "Base".into(),
            ilvl: 82,
            sockets: 2,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: 200.0,
            proj_es: 200.0,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: 0.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: 10.0,
            price_currency: "divine".into(),
            price_div: 10.0,
            price_label: "10d".into(),
            indexed_utc: String::new(),
            key_stats: String::new(),
            source_query: "test".into(),
            ..Default::default()
        }
    }

    #[test]
    fn session_cockpit_aggregates_bankroll_ange_telemetry_and_8_surfaces() {
        let dir = std::env::temp_dir().join(format!("pcb-session-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_dir_under(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let now = Utc.with_ymd_and_hms(2026, 12, 21, 16, 0, 0).unwrap();
        let now_s = now.timestamp() as u64;

        // 1. Write state.json with Currency/Orbs, Ritual, Essence, Abyss tabs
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

        // 2. Write ange_sales.json (2 today, 1 older within 24h)
        let ange_raw = serde_json::json!({
            "result": [
                {
                    "item_id": "a1",
                    "time": "2026-12-21T15:00:00Z",
                    "price": { "amount": 40, "currency": "divine" },
                    "item": { "name": "Miracle Grip", "baseType": "Sirenscale Gloves", "ilvl": 82, "extended": { "category": "armour", "subcategories": ["gloves"] } }
                },
                {
                    "item_id": "a2",
                    "time": "2026-12-21T11:30:00Z",
                    "price": { "amount": 12, "currency": "divine" },
                    "item": { "name": "Ghoul Road", "baseType": "Sekhema Sandals", "ilvl": 82, "extended": { "category": "armour", "subcategories": ["boots"] } }
                },
                {
                    "item_id": "a3",
                    "time": "2026-12-20T22:00:00Z",
                    "price": { "amount": 8, "currency": "divine" },
                    "item": { "name": "Bramble Song", "baseType": "Sacred Focus", "ilvl": 82, "extended": { "category": "armour", "subcategories": ["focus"] } }
                }
            ]
        });
        let snap = parse_ange_history_json(&ange_raw, league, 250.0, 22.5, now);
        save_ange_sales_cache_atomic(&ange_sales_path(&lg_dir), &snap).unwrap();

        // 3. Write craft_history.jsonl (3 solves today with <100ms latencies + 1 yesterday ignored)
        let hist_path = craft_history_path(&lg_dir);
        for (idx, (ts, name, sell, ev, ms)) in [
            ("2026-12-20T23:55:00Z", "Old Boot", 99.0, 99.0, 250.0),
            ("2026-12-21T12:00:00Z", "Brimstone Knuckle", 14.0, 18.0, 12.0),
            ("2026-12-21T14:00:00Z", "Miracle Grip", 38.5, 44.0, 28.0),
            ("2026-12-21T15:30:00Z", "Honour Core", 19.0, 29.0, 74.0),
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
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // 4. Write 1 fresh surface (Boots, 15m old) and 1 stale surface (Crossbow, 390m > 6h old); remaining 14 missing -> [STALE]
        for (slot, age_s, count) in [("Boots (INT)", 900u64, 3usize), ("Crossbow", 23_400u64, 2usize)]
        {
            let surf = LiveSlotSurface {
                schema_version: LIVE_SURFACE_SCHEMA_VERSION,
                league: league.into(),
                slot_key: slot.into(),
                slot_id: poe2_craft_solver::slot_key_to_id(slot),
                fetched_at_utc: String::new(),
                fetched_at_epoch_s: now_s - age_s,
                chaos_per_div: 22.5,
                ex_per_div: 250.0,
                queries: Vec::new(),
                listings: (0..count).map(|i| dummy_listing(&format!("{slot}_{i}"))).collect(),
                clean_base_floor_by_base: Default::default(),
                ..Default::default()
            };
            save_live_surface_atomic(&live_surface_path(&lg_dir, slot), &surf).unwrap();
        }

        let rep = build_session_report(league, &lg_dir, &dir, now);
        assert!(rep.bankroll.present);
        assert!((rep.bankroll.total_stash_div - 132.0).abs() < 1e-6);
        assert!((rep.bankroll.orbs_div - 95.5).abs() < 1e-6);
        assert!((rep.bankroll.ritual_div - 18.0).abs() < 1e-6);
        assert!((rep.bankroll.essence_div - 11.2).abs() < 1e-6);
        assert!((rep.bankroll.abyss_div - 7.3).abs() < 1e-6);

        assert!(rep.ange.present);
        assert_eq!(rep.ange.today_count, 2);
        assert!((rep.ange.today_div - 52.0).abs() < 1e-6);
        assert_eq!(rep.ange.h24_count, 3);
        assert!((rep.ange.h24_div - 60.0).abs() < 1e-6);
        assert_eq!(rep.ange.recent.len(), 3);

        assert_eq!(rep.craft_lab.today_solves, 3);
        assert!(rep.craft_lab.healthy_under_100ms);
        assert_eq!(rep.craft_lab.p50_ms, 28.0);
        assert_eq!(rep.craft_lab.max_ms, 74.0);
        assert_eq!(rep.craft_lab.top_item.as_deref(), Some("Miracle Grip (Base)"));

        assert_eq!(rep.surfaces.len(), SUPPORTED_SURFACE_SLOTS.len());
        assert_eq!(rep.surfaces.len(), 25);
        let boots = rep.surfaces.iter().find(|s| s.slot_key == "Boots (INT)").unwrap();
        assert!(!boots.stale && boots.listings == 3 && boots.age_mins == Some(15));
        let xbow = rep.surfaces.iter().find(|s| s.slot_key == "Crossbow").unwrap();
        assert!(xbow.stale && xbow.listings == 2 && xbow.age_mins == Some(390));
        let sword = rep.surfaces.iter().find(|s| s.slot_key == "Two-Hand Sword").unwrap();
        assert!(sword.stale && !sword.present);

        let txt = format_session_cockpit(&rep);
        assert!(txt.contains("Bankroll: 132.0d total"));
        assert!(txt.contains("Orbs 95.5d"));
        assert!(txt.contains("Ange: Today 52.0d (2) | 24h 60.0d (3)"));
        assert!(txt.contains("Miracle Grip (40d)"));
        assert!(txt.contains("Craft Lab: 3 solves today"));
        assert!(txt.contains("[OK <100ms]"));
        assert!(txt.contains("Boots 15m/3"));
        assert!(txt.contains("Crossbow 390m/2 [STALE]"));
        assert!(txt.contains("2H-Sword -- [STALE]"));
        assert!(txt.contains("Gloves-STR -- [STALE]"));
        assert!(txt.contains("Tower-Sh -- [STALE]"));
        assert!(txt.contains("Crest-Sh -- [STALE]"));
        assert!(!txt.contains("Slot "));
        assert!(txt.contains("Surfaces (1/7):"));
        assert!(txt.contains("Surfaces (7/7):"));
        for &slot in SUPPORTED_SURFACE_SLOTS {
            assert_ne!(
                short_surface_label(slot),
                "Slot",
                "short_surface_label missing explicit mapping for '{slot}'"
            );
        }
        assert_eq!(short_surface_label("Gloves (STR)"), "Gloves-STR");
        assert_eq!(short_surface_label("Tower Shield"), "Tower-Sh");
        assert_eq!(short_surface_label("Crest Shield"), "Crest-Sh");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
