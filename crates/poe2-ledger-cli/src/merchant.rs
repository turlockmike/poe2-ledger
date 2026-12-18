//! `merchant` subcommand: 12x12 ASCII visual stash grid per tab, actionable cuts table,
//! optional `morning_craft_playbook.json` GO/TRAP summary, and structured JSON output for agents.

use anyhow::{Context, Result, bail};
use poe2_core::reprice::{RepriceItem, RepriceSheet, load_reprice_sheet, ordered_tabs, reprice_sheet_path};
use poe2_core::state::league_state_dir;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Parameters for running `merchant`.
#[derive(Debug, Clone)]
pub struct MerchantArgs {
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub tab: Option<String>,
    pub playbook: bool,
    pub json: bool,
}

/// Deserialize a field that may arrive as either a JSON string or a JSON number.
fn deserialize_string_or_num<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrNum {
        Str(String),
        Float(f64),
        Int(i64),
        Null,
    }
    match Option::<StringOrNum>::deserialize(deserializer)? {
        Some(StringOrNum::Str(s)) => Ok(s),
        Some(StringOrNum::Float(f)) => Ok(format!("{f:.1}%")),
        Some(StringOrNum::Int(i)) => Ok(format!("{i}%")),
        Some(StringOrNum::Null) | None => Ok(String::new()),
    }
}

/// One strategy entry from `morning_craft_playbook.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaybookStrategy {
    #[serde(default)]
    pub id: String,
    #[serde(default, alias = "name")]
    pub title: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub odds_label: String,
    #[serde(default)]
    pub avg_attempts: String,
    #[serde(default)]
    pub cost_per_attempt: String,
    #[serde(default)]
    pub exit_summary: String,
    #[serde(default)]
    pub nocraft_baseline: String,
    #[serde(default)]
    pub ev_div: f64,
    #[serde(default, deserialize_with = "deserialize_string_or_num")]
    pub roi_pct: String,
    #[serde(default)]
    pub bankroll_rec: String,
    #[serde(default)]
    pub decision_tree: Vec<String>,
    #[serde(default)]
    pub salvage_rules: Vec<String>,
    #[serde(default)]
    pub pitfalls: String,
    #[serde(default)]
    pub updated_utc: String,
}

/// Top-level `morning_craft_playbook.json` payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CraftPlaybook {
    #[serde(default)]
    pub updated_utc: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub strategies: Vec<PlaybookStrategy>,
}

/// Per-tab summary emitted in `merchant --json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MerchantTabReport {
    pub name: String,
    pub grid: u32,
    pub total: usize,
    pub cut: usize,
    pub raise: usize,
    pub craft: usize,
    pub hold: usize,
    pub done: usize,
    pub pending_actionable: usize,
    pub items: Vec<RepriceItem>,
}

/// Playbook summary emitted in `merchant --json --playbook`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybookReport {
    pub updated_utc: String,
    pub league: String,
    pub go_count: usize,
    pub watch_count: usize,
    pub trap_count: usize,
    pub strategies: Vec<PlaybookStrategy>,
}

/// Top-level structured JSON report for `merchant --json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MerchantReport {
    pub league: String,
    pub tab_filter: Option<String>,
    pub at_utc: Option<String>,
    pub done_ids: Vec<String>,
    pub tabs: Vec<MerchantTabReport>,
    pub actionable_items: Vec<RepriceItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playbook: Option<PlaybookReport>,
}

/// Load `morning_craft_playbook.json` from `league_state_dir(&state_dir, &league)` (fallback `data_dir`).
pub fn load_craft_playbook(state_dir: &Path, data_dir: &Path, league: &str) -> Option<CraftPlaybook> {
    let league_path = league_state_dir(state_dir, league).join("morning_craft_playbook.json");
    let path = if league_path.is_file() {
        league_path
    } else {
        let fallback = data_dir.join("morning_craft_playbook.json");
        if fallback.is_file() {
            fallback
        } else {
            return None;
        }
    };
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<CraftPlaybook>(&raw).ok()
}

/// Build the structured `MerchantReport` from an optional `RepriceSheet` and optional `CraftPlaybook`.
pub fn build_merchant_report(
    league: &str,
    tab_filter: Option<&str>,
    sheet: Option<&RepriceSheet>,
    playbook: Option<&CraftPlaybook>,
) -> MerchantReport {
    let mut tabs_out = Vec::new();
    let mut actionable_items = Vec::new();
    let mut done_ids = Vec::new();
    let mut at_utc = None;

    if let Some(sh) = sheet {
        at_utc = if sh.at_utc.is_empty() {
            None
        } else {
            Some(sh.at_utc.clone())
        };
        done_ids = sh.done_ids.clone();
        let done_set: HashSet<&str> = sh.done_ids.iter().map(String::as_str).collect();

        let all_tabs = ordered_tabs(sh);
        let selected_tabs: Vec<String> = match tab_filter {
            Some(filter) => {
                let exact: Vec<String> = all_tabs
                    .iter()
                    .filter(|t| t.as_str() == filter)
                    .cloned()
                    .collect();
                if !exact.is_empty() {
                    exact
                } else {
                    all_tabs
                        .into_iter()
                        .filter(|t| t.eq_ignore_ascii_case(filter))
                        .collect()
                }
            }
            None => all_tabs,
        };

        for tab_name in selected_tabs {
            let grid = sh
                .tabs
                .get(&tab_name)
                .map(|m| m.grid.max(12))
                .unwrap_or(12);
            let mut items: Vec<RepriceItem> = sh
                .items
                .iter()
                .filter(|it| it.tab == tab_name)
                .cloned()
                .collect();
            items.sort_by_key(|it| (it.y, it.x));

            let mut cut = 0usize;
            let mut raise = 0usize;
            let mut craft = 0usize;
            let mut hold = 0usize;
            let mut done = 0usize;
            let mut pending_actionable = 0usize;

            for it in &items {
                let is_done = done_set.contains(it.id.as_str());
                if is_done {
                    done += 1;
                }
                match it.action.to_ascii_uppercase().as_str() {
                    "CUT" => {
                        cut += 1;
                        if !is_done {
                            pending_actionable += 1;
                            actionable_items.push(it.clone());
                        }
                    }
                    "RAISE" => {
                        raise += 1;
                        if !is_done {
                            pending_actionable += 1;
                            actionable_items.push(it.clone());
                        }
                    }
                    "CRAFT" => {
                        craft += 1;
                        if !is_done {
                            pending_actionable += 1;
                            actionable_items.push(it.clone());
                        }
                    }
                    _ => {
                        hold += 1;
                    }
                }
            }

            tabs_out.push(MerchantTabReport {
                name: tab_name,
                grid,
                total: items.len(),
                cut,
                raise,
                craft,
                hold,
                done,
                pending_actionable,
                items,
            });
        }
    }

    let playbook_report = playbook.map(|pb| {
        let mut go_count = 0usize;
        let mut watch_count = 0usize;
        let mut trap_count = 0usize;
        for s in &pb.strategies {
            let v = s.verdict.to_ascii_uppercase();
            if v == "TRAP" || s.category.eq_ignore_ascii_case("trap") {
                trap_count += 1;
            } else if v == "GO" {
                go_count += 1;
            } else {
                watch_count += 1;
            }
        }
        PlaybookReport {
            updated_utc: pb.updated_utc.clone(),
            league: if pb.league.is_empty() {
                league.to_string()
            } else {
                pb.league.clone()
            },
            go_count,
            watch_count,
            trap_count,
            strategies: pb.strategies.clone(),
        }
    });

    MerchantReport {
        league: league.to_string(),
        tab_filter: tab_filter.map(str::to_string),
        at_utc,
        done_ids,
        tabs: tabs_out,
        actionable_items,
        playbook: playbook_report,
    }
}

/// Format a single item's price cell token for the ASCII stash grid:
/// - HOLD:  `=price`
/// - CUT:   `price`
/// - CRAFT: `*price`
/// - RAISE: `+price`
/// - DONE:  `ok`
fn format_grid_token(item: &RepriceItem, is_done: bool) -> String {
    if is_done {
        return "ok".to_string();
    }
    let act = item.action.to_ascii_uppercase();
    let price = match act.as_str() {
        "HOLD" => item.current_price.trim(),
        "CRAFT" => {
            if !item.new_price.trim().is_empty() {
                item.new_price.trim()
            } else {
                item.current_price.trim()
            }
        }
        _ => {
            if !item.new_price.trim().is_empty() {
                item.new_price.trim()
            } else {
                item.current_price.trim()
            }
        }
    };
    let raw = match act.as_str() {
        "HOLD" => format!("={price}"),
        "CUT" => price.to_string(),
        "CRAFT" => format!("*{price}"),
        "RAISE" => format!("+{price}"),
        _ => format!("={price}"),
    };
    raw.chars().take(6).collect()
}

/// Render a crisp 12x12 (or `grid x grid`) ASCII visual stash grid (`C01..C12` x `R01..R12`).
pub fn render_ascii_stash_grid(
    items: &[RepriceItem],
    done_ids: &HashSet<&str>,
    grid_dim: u32,
) -> String {
    let dim = grid_dim.clamp(1, 24) as usize;
    let mut cells: Vec<Vec<String>> = vec![vec![".".to_string(); dim]; dim];

    for it in items {
        let x0 = it.x as usize;
        let y0 = it.y as usize;
        if x0 >= dim || y0 >= dim {
            continue;
        }
        let w = it.w.max(1) as usize;
        let h = it.h.max(1) as usize;
        let is_done = done_ids.contains(it.id.as_str());
        let token = format_grid_token(it, is_done);

        for dy in 0..h {
            let cy = y0 + dy;
            if cy >= dim {
                break;
            }
            for dx in 0..w {
                let cx = x0 + dx;
                if cx >= dim {
                    break;
                }
                if dx == 0 && dy == 0 {
                    cells[cy][cx] = token.clone();
                } else if cells[cy][cx] == "." {
                    cells[cy][cx] = ":".to_string();
                }
            }
        }
    }

    const CELL_W: usize = 6;
    let mut out = String::new();

    // Column headers: C01..C12
    let _ = write!(out, "    |");
    for c in 1..=dim {
        let lbl = format!("C{c:02}");
        let _ = write!(out, "{lbl:^CELL_W$}|");
    }
    let _ = writeln!(out);

    // Separator
    let _ = write!(out, "----+");
    for _ in 0..dim {
        let _ = write!(out, "{:-<CELL_W$}+", "");
    }
    let _ = writeln!(out);

    // Rows: R01..R12
    for (r_idx, row) in cells.iter().enumerate() {
        let r_lbl = format!("R{:02}", r_idx + 1);
        let _ = write!(out, "{r_lbl:<4}|");
        for cell in row {
            let _ = write!(out, "{cell:^CELL_W$}|");
        }
        let _ = writeln!(out);
    }

    out
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
}

/// Render the full terminal view for `merchant`.
pub fn format_merchant_terminal(report: &MerchantReport) -> String {
    let mut out = String::new();
    let done_set: HashSet<&str> = report.done_ids.iter().map(String::as_str).collect();

    let updated = report.at_utc.as_deref().unwrap_or("n/a");
    let _ = writeln!(
        out,
        "=== Merchant Desk ({}) | Updated: {} ===",
        report.league, updated
    );
    let _ = writeln!(
        out,
        "Legend: price = CUT | =price = HOLD | *price = CRAFT | +price = RAISE | ok = DONE | : = multi-cell"
    );

    if report.tabs.is_empty() {
        let _ = writeln!(out);
        if let Some(ref filter) = report.tab_filter {
            let _ = writeln!(out, "No merchant tab matched --tab \"{filter}\".");
        } else {
            let _ = writeln!(out, "No reprice_sheet.json tabs loaded.");
        }
    }

    for tab in &report.tabs {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "--- Tab \"{}\" ({}x{}) | total={} | CUT={} | RAISE={} | CRAFT={} | HOLD={} | done={} ---",
            tab.name,
            tab.grid,
            tab.grid,
            tab.total,
            tab.cut,
            tab.raise,
            tab.craft,
            tab.hold,
            tab.done,
        );
        out.push_str(&render_ascii_stash_grid(&tab.items, &done_set, tab.grid));

        let actionable: Vec<&RepriceItem> = tab
            .items
            .iter()
            .filter(|it| {
                !done_set.contains(it.id.as_str())
                    && matches!(
                        it.action.to_ascii_uppercase().as_str(),
                        "CUT" | "RAISE" | "CRAFT"
                    )
            })
            .collect();

        if actionable.is_empty() {
            let _ = writeln!(out, "Actionable items: none (all HOLD or DONE).");
        } else {
            let _ = writeln!(out, "Actionable ({}):", actionable.len());
            let _ = writeln!(
                out,
                "  {:<13} {:<6} {:<15} {:<30} {:>6}  Reason",
                "Coord", "Act", "Price", "Item", "Age"
            );
            let _ = writeln!(out, "  {}", "-".repeat(92));
            for it in actionable {
                let coord = format!(
                    "C{:02},R{:02} ({}x{})",
                    it.x + 1,
                    it.y + 1,
                    it.w.max(1),
                    it.h.max(1)
                );
                let act = it.action.to_ascii_uppercase();
                let price = format!("{} -> {}", it.current_price, it.new_price);
                let label = if it.base.is_empty() || it.name.contains(&it.base) {
                    it.name.clone()
                } else {
                    format!("{} ({})", it.name, it.base)
                };
                let age = if it.age_hours > 0.0 {
                    format!("{:.1}h", it.age_hours)
                } else {
                    "-".to_string()
                };
                let _ = writeln!(
                    out,
                    "  {:<13} {:<6} {:<15} {:<30} {:>6}  {}",
                    coord,
                    act,
                    truncate_str(&price, 15),
                    truncate_str(&label, 30),
                    age,
                    truncate_str(&it.reason, 28)
                );
            }
        }
    }

    if let Some(ref pb) = report.playbook {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "=== Morning Craft Playbook ({}) | GO={} | WATCH={} | TRAP={} ===",
            pb.league, pb.go_count, pb.watch_count, pb.trap_count
        );

        let go_list: Vec<&PlaybookStrategy> = pb
            .strategies
            .iter()
            .filter(|s| !s.verdict.eq_ignore_ascii_case("TRAP") && !s.category.eq_ignore_ascii_case("trap"))
            .collect();
        let trap_list: Vec<&PlaybookStrategy> = pb
            .strategies
            .iter()
            .filter(|s| s.verdict.eq_ignore_ascii_case("TRAP") || s.category.eq_ignore_ascii_case("trap"))
            .collect();

        if !go_list.is_empty() {
            let _ = writeln!(out, "GO / WATCH Strategies:");
            for s in go_list {
                let verdict = if s.verdict.is_empty() {
                    "GO".to_string()
                } else {
                    s.verdict.to_ascii_uppercase()
                };
                let _ = writeln!(
                    out,
                    "  [{:<5}] {:+6.2}d | {:<14} | {}",
                    verdict,
                    s.ev_div,
                    truncate_str(&s.slot, 14),
                    truncate_str(&s.title, 76)
                );
                if !s.cost_per_attempt.is_empty() || !s.roi_pct.is_empty() {
                    let _ = writeln!(
                        out,
                        "          Cost: {} | ROI: {}",
                        if s.cost_per_attempt.is_empty() {
                            "-"
                        } else {
                            &s.cost_per_attempt
                        },
                        if s.roi_pct.is_empty() { "-" } else { &s.roi_pct }
                    );
                }
            }
        }

        if !trap_list.is_empty() {
            let _ = writeln!(out, "TRAP Strategies (DO NOT RUN):");
            for t in trap_list {
                let note = if !t.pitfalls.is_empty() {
                    &t.pitfalls
                } else {
                    &t.nocraft_baseline
                };
                let _ = writeln!(
                    out,
                    "  [TRAP ] {:+6.2}d | {:<14} | {}",
                    t.ev_div,
                    truncate_str(&t.slot, 14),
                    truncate_str(&t.title, 76)
                );
                if !note.is_empty() {
                    let _ = writeln!(out, "          Why: {}", truncate_str(note, 90));
                }
            }
        }
    }

    out
}

/// Serialize `MerchantReport` to pretty JSON for agents.
pub fn format_merchant_json(report: &MerchantReport) -> Result<String> {
    serde_json::to_string_pretty(report).context("Failed to serialize MerchantReport to JSON")
}

/// Execute `merchant` and return the formatted stdout string (JSON or ASCII terminal view).
pub fn run_merchant(args: &MerchantArgs) -> Result<String> {
    let sheet = load_reprice_sheet(&args.state_dir, &args.league);
    let playbook = if args.playbook {
        load_craft_playbook(&args.state_dir, &args.data_dir, &args.league)
    } else {
        None
    };

    if sheet.is_none() && playbook.is_none() {
        let expected = reprice_sheet_path(&args.state_dir, &args.league);
        bail!(
            "No reprice_sheet.json found at {} (pass --state-dir / --league or generate a reprice sheet first)",
            expected.display()
        );
    }

    let report = build_merchant_report(
        &args.league,
        args.tab.as_deref(),
        sheet.as_ref(),
        playbook.as_ref(),
    );

    if args.json {
        format_merchant_json(&report)
    } else {
        Ok(format_merchant_terminal(&report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_core::reprice::RepriceTabMeta;
    use std::collections::HashMap;

    fn sample_sheet() -> RepriceSheet {
        let mut tabs = HashMap::new();
        tabs.insert(
            "Boots".into(),
            RepriceTabMeta {
                name: "Boots".into(),
                grid: 12,
                total: 3,
                cut: 1,
                hold: 1,
                raise: 0,
            },
        );
        RepriceSheet {
            at_utc: "2026-12-18T06:00:00Z".into(),
            grid_rect: None,
            tabs,
            items: vec![
                RepriceItem {
                    id: "i1".into(),
                    name: "Ghoul Road".into(),
                    base: "Sekhema Sandals".into(),
                    tab: "Boots".into(),
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                    current_price: "12d".into(),
                    new_price: "11d".into(),
                    action: "CUT".into(),
                    reason: "Slow 10h".into(),
                    age_hours: 10.0,
                },
                RepriceItem {
                    id: "i2".into(),
                    name: "Hold Boot".into(),
                    base: "Bound Sandals".into(),
                    tab: "Boots".into(),
                    x: 2,
                    y: 0,
                    w: 2,
                    h: 2,
                    current_price: "5d".into(),
                    new_price: "5d".into(),
                    action: "HOLD".into(),
                    reason: "Fresh".into(),
                    age_hours: 1.0,
                },
                RepriceItem {
                    id: "i3".into(),
                    name: "Craft Base".into(),
                    base: "Sandsworn Sandals".into(),
                    tab: "Boots".into(),
                    x: 10,
                    y: 10,
                    w: 2,
                    h: 2,
                    current_price: "4d".into(),
                    new_price: "4d".into(),
                    action: "CRAFT".into(),
                    reason: "Open P3 +5d EV".into(),
                    age_hours: 0.5,
                },
            ],
            done_ids: Vec::new(),
        }
    }

    fn sample_playbook() -> CraftPlaybook {
        CraftPlaybook {
            updated_utc: "2026-12-18T06:16:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            strategies: vec![
                PlaybookStrategy {
                    id: "boots_2s".into(),
                    title: "2S i82 ES Boots 35% MS Horror Tree".into(),
                    category: "jackpot_tree".into(),
                    verdict: "GO".into(),
                    slot: "Boots (INT)".into(),
                    ev_div: 17.44,
                    cost_per_attempt: "5.88d avg".into(),
                    roi_pct: "+297% ROI".into(),
                    ..Default::default()
                },
                PlaybookStrategy {
                    id: "helm_rare_trap".into(),
                    title: "Rare Chaos-Loop Tiara".into(),
                    category: "trap".into(),
                    verdict: "TRAP".into(),
                    slot: "Helmet (INT)".into(),
                    ev_div: -6.30,
                    pitfalls: "White funnel strictly dominates Rare Chaos loop.".into(),
                    ..Default::default()
                },
            ],
        }
    }

    #[test]
    fn ascii_12x12_grid_renders_headers_rows_and_action_tokens() {
        let sheet = sample_sheet();
        let done = HashSet::new();
        let grid = render_ascii_stash_grid(&sheet.items, &done, 12);
        let lines: Vec<&str> = grid.lines().collect();
        // 1 header + 1 separator + 12 rows = 14 lines
        assert_eq!(lines.len(), 14);
        assert!(lines[0].contains("C01") && lines[0].contains("C12"));
        assert!(lines[2].starts_with("R01"));
        assert!(lines[13].starts_with("R12"));
        // R01 has CUT "11d" at C01, ":" at C02, HOLD "=5d" at C03, ":" at C04
        assert!(lines[2].contains(" 11d  |  :   | =5d  |  :   |"));
        // R11 has CRAFT "*4d" at C11, ":" at C12
        assert!(lines[12].contains(" *4d  |  :   |"));
    }

    #[test]
    fn merchant_terminal_includes_cuts_table_and_playbook() {
        let sheet = sample_sheet();
        let pb = sample_playbook();
        let report = build_merchant_report("Conquerors of Wraeclast", Some("boots"), Some(&sheet), Some(&pb));
        let text = format_merchant_terminal(&report);
        assert!(text.contains("Tab \"Boots\" (12x12)"));
        assert!(text.contains("C01,R01 (2x2)"));
        assert!(text.contains("12d -> 11d"));
        assert!(text.contains("Morning Craft Playbook"));
        assert!(text.contains("[GO   ] +17.44d"));
        assert!(text.contains("[TRAP ]  -6.30d"));
    }

    #[test]
    fn merchant_json_serializes_cleanly_for_agents() {
        let sheet = sample_sheet();
        let pb = sample_playbook();
        let report = build_merchant_report("Conquerors of Wraeclast", None, Some(&sheet), Some(&pb));
        let raw = format_merchant_json(&report).expect("serialize MerchantReport");
        let parsed: MerchantReport = serde_json::from_str(&raw).expect("deserialize MerchantReport");
        assert_eq!(parsed.tabs.len(), 1);
        assert_eq!(parsed.tabs[0].cut, 1);
        assert_eq!(parsed.tabs[0].craft, 1);
        assert_eq!(parsed.tabs[0].hold, 1);
        assert_eq!(parsed.actionable_items.len(), 2);
        let p = parsed.playbook.expect("playbook present");
        assert_eq!(p.go_count, 1);
        assert_eq!(p.trap_count, 1);
    }

    #[test]
    fn playbook_deserializes_numeric_or_string_roi_pct() {
        let json = r#"{
            "updated_utc": "2026-12-18T00:00:00Z",
            "league": "Conquerors of Wraeclast",
            "strategies": [
                {"id": "a", "name": "Numeric ROI", "verdict": "GO", "slot": "Ring", "ev_div": 3.5, "roi_pct": 145.5},
                {"id": "b", "title": "String ROI", "verdict": "TRAP", "slot": "Belt", "ev_div": -2.0, "roi_pct": "-40%"}
            ]
        }"#;
        let pb: CraftPlaybook = serde_json::from_str(json).expect("parse playbook");
        assert_eq!(pb.strategies.len(), 2);
        assert_eq!(pb.strategies[0].title, "Numeric ROI");
        assert_eq!(pb.strategies[0].roi_pct, "145.5%");
        assert_eq!(pb.strategies[1].roi_pct, "-40%");
    }
}
