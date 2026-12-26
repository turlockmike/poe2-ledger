//! `merchant` subcommand: 12x12 / 24x24 ASCII visual stash grid per tab, actionable cuts table,
//! optional `morning_craft_playbook.json` GO/TRAP summary, and structured JSON output for agents.
//!
//! Thin CLI formatter backed by `poe2-merchant` (single source of truth for reprice sheets,
//! atomic `reprice_done.json` sidecar state, craft playbooks, and league path resolution).

use anyhow::{Context, Result, bail};
use poe2_core::reprice::{MerchantScanOptions, run_merchant_reprice_scan};
use poe2_merchant::paths::{
    PLAYBOOK_FILENAME, REPRICE_DONE_FILENAME, REPRICE_SHEET_FILENAME, league_dir_under,
    resolve_app_data_root, resolve_league_dir, resolve_playbook_path,
};
use poe2_merchant::{
    CraftPlaybook, DoneState, PlaybookFilter, PlaybookStrategy, RepriceAction, RepriceItem,
    RepriceSheet, TabRepriceSummary, coord_label, item_cell_bounds, normalize_grid_dim,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Parameters for running `merchant`.
#[derive(Debug, Clone)]
pub struct MerchantArgs {
    pub league: String,
    /// Explicit `--state-dir` override. When `None`, uses `poe2_merchant::paths::resolve_league_dir`.
    pub state_dir: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub refresh: bool,
    pub force: bool,
    pub cached: bool,
    pub account: Option<String>,
    pub tab: Option<String>,
    pub playbook: bool,
    pub min_net: f64,
    pub json: bool,
}

/// Per-tab summary + sorted items emitted in `merchant --json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MerchantTabReport {
    #[serde(flatten)]
    pub summary: TabRepriceSummary,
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

fn resolve_merchant_league_dir(state_dir: Option<&Path>, league: &str) -> PathBuf {
    match state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    }
}

/// Load `reprice_sheet.json` for `league` and merge any `reprice_done.json` sidecar IDs.
pub fn load_merged_reprice_sheet(league_dir: &Path) -> Option<RepriceSheet> {
    let sheet_path = league_dir.join(REPRICE_SHEET_FILENAME);
    let mut sheet = RepriceSheet::load(&sheet_path).ok()?;
    let done_path = league_dir.join(REPRICE_DONE_FILENAME);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }
    Some(sheet)
}

/// Load `morning_craft_playbook.json` using `poe2_merchant::paths::resolve_playbook_path`
/// (checking the resolved league directory first, then the shared `data_dir` fallback).
pub fn load_merchant_playbook(
    state_dir: Option<&Path>,
    league_dir: &Path,
    data_dir: &Path,
    league: &str,
) -> Option<CraftPlaybook> {
    let direct = league_dir.join(PLAYBOOK_FILENAME);
    if direct.is_file() {
        return CraftPlaybook::load(&direct).ok();
    }
    let root = state_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_app_data_root);
    let path = resolve_playbook_path(&root, Some(data_dir), league)?;
    CraftPlaybook::load(&path).ok()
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
        let done_set = sh.done_set();

        for tab_name in sh.matching_tabs(tab_filter) {
            let summary = sh.tab_summary(&tab_name);
            let items: Vec<RepriceItem> = sh
                .items_for_tab(&tab_name)
                .into_iter()
                .cloned()
                .collect();

            for it in &items {
                if !done_set.contains(it.id.as_str()) && it.is_actionable() {
                    actionable_items.push(it.clone());
                }
            }

            tabs_out.push(MerchantTabReport { summary, items });
        }
    }

    let playbook_report = playbook.map(|pb| {
        let counts = pb.counts();
        PlaybookReport {
            updated_utc: pb.updated_utc.clone(),
            league: if pb.league.is_empty() {
                league.to_string()
            } else {
                pb.league.clone()
            },
            go_count: counts.go,
            watch_count: counts.watch_or_other(),
            trap_count: counts.trap,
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
    let price = item.display_price(false);
    let raw = match item.parsed_action() {
        RepriceAction::Cut => price.to_string(),
        RepriceAction::Raise => format!("+{price}"),
        RepriceAction::Craft => format!("*{price}"),
        RepriceAction::Hold => format!("={price}"),
    };
    raw.chars().take(6).collect()
}

/// Render a crisp 12x12 or 24x24 ASCII visual stash grid (`C01..C12/C24` x `R01..R12/R24`).
pub fn render_ascii_stash_grid(
    items: &[RepriceItem],
    done_ids: &HashSet<&str>,
    grid_dim: u32,
) -> String {
    let norm_dim = normalize_grid_dim(grid_dim);
    let dim = norm_dim as usize;
    let mut cells: Vec<Vec<String>> = vec![vec![".".to_string(); dim]; dim];

    for it in items {
        let Some(bounds) = item_cell_bounds(it, norm_dim) else {
            continue;
        };
        let is_done = done_ids.contains(it.id.as_str());
        let token = format_grid_token(it, is_done);

        for dy in 0..(bounds.h as usize) {
            let cy = bounds.y as usize + dy;
            for dx in 0..(bounds.w as usize) {
                let cx = bounds.x as usize + dx;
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

    // Column headers: C01..C12 (or C24 for quad tabs)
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

    // Rows: R01..R12 (or R24 for quad tabs)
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

fn format_ev_opt(ev: Option<f64>) -> String {
    match ev {
        Some(v) => format!("{v:+6.2}d"),
        None => "   n/a ".to_string(),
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
        let s = &tab.summary;
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "--- Tab \"{}\" ({}x{}) | total={} | CUT={} | RAISE={} | CRAFT={} | HOLD={} | done={} ---",
            s.name, s.grid, s.grid, s.total, s.cut, s.raise, s.craft, s.hold, s.done,
        );
        out.push_str(&render_ascii_stash_grid(&tab.items, &done_set, s.grid));

        let actionable: Vec<&RepriceItem> = tab
            .items
            .iter()
            .filter(|it| !done_set.contains(it.id.as_str()) && it.is_actionable())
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
                let coord = coord_label(it);
                let act = it.parsed_action().as_str();
                let price = format!("{} -> {}", it.current_price, it.new_price);
                let label = it.display_label();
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

    if let Some(ref pb_rep) = report.playbook {
        let pb = CraftPlaybook {
            schema_version: None,
            updated_utc: pb_rep.updated_utc.clone(),
            league: pb_rep.league.clone(),
            strategies: pb_rep.strategies.clone(),
        };
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "=== Morning Craft Playbook ({}) | GO={} | WATCH={} | TRAP={} ===",
            pb_rep.league, pb_rep.go_count, pb_rep.watch_count, pb_rep.trap_count
        );

        let go_list = pb.filter(PlaybookFilter::Actionable);
        let trap_list = pb.filter(PlaybookFilter::Trap);

        if !go_list.is_empty() {
            let _ = writeln!(out, "GO / WATCH Strategies:");
            for s in go_list {
                let verdict = if s.verdict.trim().is_empty() {
                    s.parsed_verdict().as_str().to_string()
                } else {
                    s.verdict.trim().to_ascii_uppercase()
                };
                let _ = writeln!(
                    out,
                    "  [{:<5}] {} | {:<14} | {}",
                    verdict,
                    format_ev_opt(s.ev_div),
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
                let note = t.trap_note();
                let _ = writeln!(
                    out,
                    "  [TRAP ] {} | {:<14} | {}",
                    format_ev_opt(t.ev_div),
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
    let league_dir = resolve_merchant_league_dir(args.state_dir.as_deref(), &args.league);
    let sheet = if args.refresh || args.cached {
        let effective_state_dir = args
            .state_dir
            .clone()
            .or_else(|| {
                league_dir
                    .parent()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
            })
            .unwrap_or_else(resolve_app_data_root);
        let opts = MerchantScanOptions {
            league: args.league.clone(),
            state_dir: effective_state_dir,
            data_dir: args.data_dir.clone(),
            account_override: args.account.clone(),
            from_cache_only: args.cached && !args.refresh,
            force_rescan: args.force,
            min_craft_net_div: args.min_net.max(0.0),
        };
        let trade = poe2_core::market::TradeClient::with_state_dir(&opts.state_dir)
            .with_session_cookie(poe2_win::credential::read_poe_session());
        Some(run_merchant_reprice_scan(&opts, Some(&trade))?)
    } else {
        load_merged_reprice_sheet(&league_dir)
    };
    let playbook = if args.playbook {
        load_merchant_playbook(
            args.state_dir.as_deref(),
            &league_dir,
            &args.data_dir,
            &args.league,
        )
    } else {
        None
    };

    if sheet.is_none() && playbook.is_none() {
        let expected = league_dir.join(REPRICE_SHEET_FILENAME);
        bail!(
            "No {REPRICE_SHEET_FILENAME} found at {} (run `pcb merchant --refresh` or pass --state-dir / --league)",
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
    use poe2_merchant::RepriceTabMeta;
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
                craft: 1,
            },
        );
        RepriceSheet {
            schema_version: None,
            at_utc: "2026-12-18T06:00:00Z".into(),
            account: None,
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
                    inflation_bleed_pct: None,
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
                    inflation_bleed_pct: None,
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
                    inflation_bleed_pct: None,
                },
            ],
            done_ids: Vec::new(),
        }
    }

    fn sample_playbook() -> CraftPlaybook {
        CraftPlaybook {
            schema_version: None,
            updated_utc: "2026-12-18T06:16:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            strategies: vec![
                PlaybookStrategy {
                    id: "boots_2s".into(),
                    title: "2S i82 ES Boots 35% MS Horror Tree".into(),
                    category: "jackpot_tree".into(),
                    verdict: "GO".into(),
                    slot: "Boots (INT)".into(),
                    ev_div: Some(17.44),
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
                    ev_div: Some(-6.30),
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
    fn ascii_24x24_quad_grid_renders_full_dimensions_and_done_token() {
        let items = vec![
            RepriceItem {
                id: "q1".into(),
                name: "Storm Bind".into(),
                base: "Wide Belt".into(),
                tab: "Quad".into(),
                x: 22,
                y: 23,
                w: 2,
                h: 1,
                current_price: "4d".into(),
                new_price: "3d".into(),
                action: "CUT".into(),
                reason: "Stale".into(),
                age_hours: 18.0,
                inflation_bleed_pct: None,
            },
            RepriceItem {
                id: "q2".into(),
                name: "Done Ring".into(),
                base: "Gold Ring".into(),
                tab: "Quad".into(),
                x: 0,
                y: 0,
                w: 1,
                h: 1,
                current_price: "2d".into(),
                new_price: "1d".into(),
                action: "CUT".into(),
                reason: "Done".into(),
                age_hours: 5.0,
                inflation_bleed_pct: None,
            },
        ];
        let done: HashSet<&str> = ["q2"].into_iter().collect();
        let grid = render_ascii_stash_grid(&items, &done, 24);
        let lines: Vec<&str> = grid.lines().collect();
        // 1 header + 1 separator + 24 rows = 26 lines
        assert_eq!(lines.len(), 26);
        assert!(lines[0].contains("C01") && lines[0].contains("C24"));
        assert!(lines[2].contains("  ok  |"));
        assert!(lines[25].starts_with("R24"));
        assert!(lines[25].contains("  3d  |  :   |"));
    }

    #[test]
    fn merchant_terminal_includes_cuts_table_and_playbook() {
        let sheet = sample_sheet();
        let pb = sample_playbook();
        let report =
            build_merchant_report("Conquerors of Wraeclast", Some("boots"), Some(&sheet), Some(&pb));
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
        let report =
            build_merchant_report("Conquerors of Wraeclast", None, Some(&sheet), Some(&pb));
        let raw = format_merchant_json(&report).expect("serialize MerchantReport");
        let parsed: MerchantReport = serde_json::from_str(&raw).expect("deserialize MerchantReport");
        assert_eq!(parsed.tabs.len(), 1);
        assert_eq!(parsed.tabs[0].summary.cut, 1);
        assert_eq!(parsed.tabs[0].summary.craft, 1);
        assert_eq!(parsed.tabs[0].summary.hold, 1);
        assert_eq!(parsed.actionable_items.len(), 2);
        let p = parsed.playbook.expect("playbook present");
        assert_eq!(p.go_count, 1);
        assert_eq!(p.trap_count, 1);
    }

    #[test]
    fn load_merged_reprice_sheet_applies_sidecar_done_state() {
        let dir = std::env::temp_dir().join(format!(
            "pcb-merchant-sidecar-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let sheet = sample_sheet();
        std::fs::write(
            dir.join(REPRICE_SHEET_FILENAME),
            serde_json::to_string_pretty(&sheet).unwrap(),
        )
        .unwrap();
        let done = DoneState {
            done_ids: vec!["i1".into()],
        };
        done.save_atomic(&dir.join(REPRICE_DONE_FILENAME)).unwrap();

        let loaded = load_merged_reprice_sheet(&dir).expect("load merged sheet");
        assert!(loaded.done_set().contains("i1"));
        let report = build_merchant_report("Test", None, Some(&loaded), None);
        assert_eq!(report.tabs[0].summary.done, 1);
        assert_eq!(report.actionable_items.len(), 1);
        assert_eq!(report.actionable_items[0].id, "i3");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_merchant_cached_mode_rebuilds_sheet_offline_and_emits_json() {
        use poe2_core::market::TradeMerchantEntry;
        use poe2_merchant::{CraftStashConfig, craft_stash_config_path};
        use std::collections::HashMap;

        let dir = std::env::temp_dir().join(format!(
            "pcb-merchant-cached-cli-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Test League";
        let lg_dir = league_dir_under(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let cfg = CraftStashConfig {
            account: "TestExile#1234".into(),
            ..Default::default()
        };
        cfg.save_atomic(&craft_stash_config_path(&dir, league))
            .unwrap();

        let mut cache = HashMap::new();
        cache.insert(
            "m1".to_string(),
            TradeMerchantEntry {
                id: "m1".into(),
                tab: "2+d".into(),
                x: 0,
                y: 0,
                w: 2,
                h: 2,
                price_amount: 10.0,
                price_currency: "divine".into(),
                price_tag: "10 divine".into(),
                indexed_utc: "2026-01-01T00:00:00Z".into(),
                name: "Storm Stride".into(),
                base_type: "Sekhema Sandals".into(),
                rarity: "Rare".into(),
                ilvl: 82,
                item_text: "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals\n--------\nItem Level: 82".into(),
            },
        );
        std::fs::write(
            lg_dir.join("merchant_item_cache.json"),
            serde_json::to_string_pretty(&cache).unwrap(),
        )
        .unwrap();

        let out = run_merchant(&MerchantArgs {
            league: league.into(),
            state_dir: Some(dir.clone()),
            data_dir: dir.join("empty_data"),
            refresh: false,
            force: false,
            cached: true,
            account: None,
            tab: None,
            playbook: false,
            min_net: 0.0,
            json: true,
        })
        .expect("run_merchant --cached --json");

        let parsed: MerchantReport = serde_json::from_str(&out).expect("parse MerchantReport");
        assert_eq!(parsed.tabs.len(), 1);
        assert_eq!(parsed.tabs[0].summary.name, "2+d");
        assert_eq!(parsed.tabs[0].summary.total, 1);
        // P0 #8: Offline item with zero price evidence MUST HOLD (never blind age-cut)
        assert_eq!(parsed.tabs[0].summary.cut, 0);
        assert_eq!(parsed.tabs[0].summary.hold, 1);
        assert!(parsed.actionable_items.is_empty());
        assert!(lg_dir.join(REPRICE_SHEET_FILENAME).is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
