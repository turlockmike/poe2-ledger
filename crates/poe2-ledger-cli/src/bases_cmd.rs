//! `pcb bases`: Data-driven Normal Crafting Base Opportunity Scanner (`scan` / `list`).
//!
//! Evaluates uncorrupted `Rarity: Normal` crafting bases from `<league_dir>/normal_base_prices.json`
//! through our pure-rules Bellman/MDP Craft Advisor (`poe2_merchant::base_scanner`), caches merged
//! evaluations in `<league_dir>/base_craft_scan.json`, and displays ranked crafting profit, ROI,
//! calibrated confidence, and verified 1-click Trade2 buy links.

use crate::item_cmd::{
    fmt_signed, fmt_val, load_poe2db_required, solver_prices_from_book, truncate_chars,
};
use anyhow::{Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::base_items::base_items_db;
use poe2_merchant::{
    BaseCraftEvaluation, BaseCraftScanCache, BaseListFilter, BaseScanOptions, BaseSortOrder,
    DEFAULT_BASE_SCAN_LIMIT, DEFAULT_BASE_SCAN_MIN_ILVL, DEFAULT_BASE_SCAN_MIN_LISTED,
    base_craft_scan_path, filter_and_sort_base_evaluations, normal_base_prices_path,
    scan_normal_bases,
};
use std::fmt::Write as _;
use std::path::Path;

/// Sort order CLI enum for `pcb bases list --sort`.
#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BaseSortArg {
    /// Expected net crafting profit descending (`expected_net_div`).
    #[default]
    Net,
    /// Expected ROI percentage descending (`roi_pct`).
    Roi,
    /// Base clearing price ascending (`base_price_div`).
    Price,
    /// Trade2 listing depth descending (`total_listed`).
    Listed,
}

impl From<BaseSortArg> for BaseSortOrder {
    fn from(arg: BaseSortArg) -> Self {
        match arg {
            BaseSortArg::Net => Self::Net,
            BaseSortArg::Roi => Self::Roi,
            BaseSortArg::Price => Self::Price,
            BaseSortArg::Listed => Self::Listed,
        }
    }
}

/// Arguments for `pcb bases`.
#[derive(Args, Debug, Clone)]
pub struct BasesArgs {
    #[command(subcommand)]
    pub action: BasesSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum BasesSubcommand {
    /// Batch-evaluate craftable Normal bases from `normal_base_prices.json` via the Bellman/MDP advisor and save to `base_craft_scan.json`.
    Scan {
        /// Filter bases by slot or base-type substring (case-insensitive).
        #[arg(long)]
        slot: Option<String>,
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Minimum Trade2 listings required for a base to be scanned.
        #[arg(long = "min-listed", default_value_t = DEFAULT_BASE_SCAN_MIN_LISTED)]
        min_listed: u32,
        /// Minimum item level to include in the scan.
        #[arg(long = "min-ilvl", default_value_t = DEFAULT_BASE_SCAN_MIN_ILVL)]
        min_ilvl: u32,
        /// Maximum number of bases to evaluate in this pass.
        #[arg(long, default_value_t = DEFAULT_BASE_SCAN_LIMIT)]
        limit: usize,
        /// Scan only Exceptional (`+1S` socket or `>20%` quality) bases.
        #[arg(long = "exceptional-only")]
        exceptional_only: bool,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Browse cached base crafting evaluations from `base_craft_scan.json` with filtering, sorting, and 1-click Trade2 buy links.
    List {
        /// Filter cached bases by slot or base-type substring (case-insensitive).
        #[arg(long)]
        slot: Option<String>,
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Minimum item level to display.
        #[arg(long = "min-ilvl", default_value_t = DEFAULT_BASE_SCAN_MIN_ILVL)]
        min_ilvl: u32,
        /// Show only Exceptional (`+1S` socket or `>20%` quality) bases.
        #[arg(long = "exceptional-only")]
        exceptional_only: bool,
        /// Show only profitable (`expected_net_div > 0` and confidence-passing) bases.
        #[arg(long = "profitable-only")]
        profitable_only: bool,
        /// Sort order: `net` (desc), `roi` (desc), `price` (asc), `listed` (desc).
        #[arg(long, value_enum, default_value_t = BaseSortArg::Net)]
        sort: BaseSortArg,
        /// Maximum number of rows to display.
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
}

/// Execute `pcb bases scan` or `pcb bases list`.
pub fn run_bases(
    args: &BasesArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let league_dir = league_state_dir(state_dir, league);
    match &args.action {
        BasesSubcommand::Scan {
            slot,
            min_listed,
            min_ilvl,
            limit,
            exceptional_only,
            json,
            ..
        } => {
            let pdb = load_poe2db_required(state_dir, data_dir, league)?;
            let ninja = NinjaClient::new(state_dir.join("ninja"));
            let book = ninja.load_cached_book(league);
            let prices = solver_prices_from_book(&book);
            let cpd = prices.effective_cpd();
            let base_db = base_items_db();

            let opts = BaseScanOptions {
                slot_filter: slot.clone(),
                min_listed: *min_listed,
                min_ilvl: *min_ilvl,
                exceptional_filter: (*exceptional_only).then_some(true),
                limit: *limit,
            };
            let run = scan_normal_bases(&opts, league, &league_dir, &pdb, base_db, &prices)?;

            if *json {
                return serde_json::to_string_pretty(&run)
                    .context("Failed to serialize BaseScanRunResult to JSON");
            }

            let refs: Vec<&BaseCraftEvaluation> = run.evaluated.iter().collect();
            let header = format!(
                "=== PoE2 1.0 Base Craft Scanner ({league}) [evaluated {}/{} matched | {} total cached | {}ms] ===",
                run.evaluated.len(),
                run.candidates_matched,
                run.cache.entries.len(),
                run.elapsed_ms,
            );
            let empty_hint = if run.total_table_entries == 0 {
                format!(
                    "No Normal base prices found at {}. Run a normal_base_prices refresh first.",
                    normal_base_prices_path(&league_dir).display()
                )
            } else {
                "No bases matched the active scan filters (try lowering --min-listed or --min-ilvl).".to_string()
            };
            Ok(format_bases_table(&header, &refs, cpd, &empty_hint))
        }
        BasesSubcommand::List {
            slot,
            min_ilvl,
            exceptional_only,
            profitable_only,
            sort,
            limit,
            json,
            ..
        } => {
            let scan_path = base_craft_scan_path(&league_dir);
            let cache = BaseCraftScanCache::load_optional(&scan_path);
            let cpd = if cache.chaos_per_div.is_finite() && cache.chaos_per_div > 0.0 {
                cache.chaos_per_div
            } else {
                let ninja = NinjaClient::new(state_dir.join("ninja"));
                let book = ninja.load_cached_book(league);
                if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
                    book.chaos_per_div
                } else {
                    22.5
                }
            };

            let filter = BaseListFilter {
                slot_filter: slot.clone(),
                min_ilvl: *min_ilvl,
                exceptional_only: *exceptional_only,
                profitable_only: *profitable_only,
                sort: (*sort).into(),
                limit: *limit,
            };
            let rows = filter_and_sort_base_evaluations(&cache.entries, &filter);

            if *json {
                let payload = serde_json::json!({
                    "schema_version": cache.schema_version,
                    "league": if cache.league.is_empty() { league } else { cache.league.as_str() },
                    "generated_at_utc": cache.generated_at_utc,
                    "chaos_per_div": cpd,
                    "total_cached": cache.entries.len(),
                    "returned": rows.len(),
                    "entries": rows,
                });
                return serde_json::to_string_pretty(&payload)
                    .context("Failed to serialize base craft list to JSON");
            }

            let updated_part = if cache.generated_at_utc.is_empty() {
                String::new()
            } else {
                format!(" | updated {}", cache.generated_at_utc)
            };
            let header = format!(
                "=== PoE2 1.0 Base Craft Opportunities ({league}) [showing {}/{} cached{updated_part}] ===",
                rows.len(),
                cache.entries.len(),
            );
            let empty_hint = if cache.entries.is_empty() {
                format!(
                    "No cached base scan found at {}. Run `pcb bases scan` first.",
                    scan_path.display()
                )
            } else {
                "No cached bases matched the active filters.".to_string()
            };
            Ok(format_bases_table(&header, &rows, cpd, &empty_hint))
        }
    }
}

/// Format evaluated bases into a crisp aligned terminal table.
pub fn format_bases_table(
    header: &str,
    rows: &[&BaseCraftEvaluation],
    cpd: f64,
    empty_hint: &str,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{header}");
    if rows.is_empty() {
        let _ = writeln!(out, "{empty_hint}");
        return out;
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "{:<24} | {:<16} | {:>4} | {:<8} | {:>10} | {:>9} | {:<20} | {:>8} | {:>9} | {:>7} | {:>4} | {:>6} | Buy URL",
        "Base",
        "Slot",
        "iLvl",
        "Type",
        "Base Price",
        "Spend",
        "Best Craft",
        "EV",
        "Net",
        "ROI",
        "Conf",
        "Listed",
    );
    let _ = writeln!(out, "{}", "-".repeat(168));

    for e in rows {
        let craft_lbl = if e.confidence_gated {
            format!("[LOW] {}", e.best_action)
        } else {
            e.best_action.clone()
        };
        let conf_str = format!("{}%", e.confidence);
        let roi_str = format!("{:+.0}%", e.roi_pct);
        let spend_div = e.total_expected_cost_div.max(e.craft_cost_div);
        let _ = writeln!(
            out,
            "{:<24} | {:<16} | {:>4} | {:<8} | {:>10} | {:>9} | {:<20} | {:>8} | {:>9} | {:>7} | {:>4} | {:>6} | {}",
            truncate_chars(&e.base_type, 24),
            truncate_chars(&e.slot_key, 16),
            format!("i{}", e.ilvl_min),
            truncate_chars(&e.variant_label(), 8),
            fmt_val(e.base_price_div, cpd),
            fmt_val(spend_div, cpd),
            truncate_chars(&craft_lbl, 20),
            fmt_val(e.expected_value_div, cpd),
            fmt_signed(e.expected_net_div, cpd),
            roi_str,
            conf_str,
            e.total_listed,
            e.trade_url,
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::{
        LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel, NormalBasePriceEntry, NormalBasePriceTable,
        SlotFactorModel, save_local_factor_model_atomic,
    };
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static CLI_BASE_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn workspace_data_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
    }

    #[test]
    fn bases_scan_and_list_cli_end_to_end_text_and_json() {
        let seq = CLI_BASE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!(
            "pcb-bases-cli-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_state_dir(&tmp, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let inline_poe2db = r#"{
          "Helmet (INT)": {
            "prefix": [
              {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
                {"ilvl":75,"weight":600,"str":"+(60—75) to maximum Energy Shield","name":"Blazing"}
              ]},
              {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
                {"ilvl":75,"weight":600,"str":"(80—100)% increased Energy Shield","name":"Unfaltering"}
              ]}
            ],
            "suffix": [
              {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
                {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
              ]},
              {"family":"Intelligence","tags":["attribute"],"tiers":[
                {"ilvl":66,"weight":1000,"str":"+(28—33) to Intelligence","name":"of the Genius"}
              ]}
            ]
          }
        }"#;
        std::fs::write(lg_dir.join(crate::item_cmd::POE2DB_FILENAME), inline_poe2db).unwrap();

        let now_rfc3339 = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.league = league.to_string();
        model.updated_at_utc = now_rfc3339.clone();
        let mut helm = SlotFactorModel::default();
        helm.base_ex_by_type.insert(
            poe2_merchant::DEFAULT_BASE_TYPE_KEY.to_string(),
            poe2_merchant::DecayedStat {
                value: 120.0,
                weight: 40.0,
                samples: 40,
                last_seen_epoch_s: chrono::Utc::now().timestamp().max(0) as u64,
            },
        );
        model.slots.insert("Helmet (INT)".to_string(), helm);
        save_local_factor_model_atomic(&lg_dir, &model).unwrap();

        let table = NormalBasePriceTable {
            schema_version: 1,
            league: league.to_string(),
            generated_at_utc: now_rfc3339.clone(),
            chaos_per_div: 20.0,
            slot_breakpoints: HashMap::new(),
            entries: vec![NormalBasePriceEntry {
                base_type: "Sorcerous Tiara".to_string(),
                slot_key: "Helmet (INT)".to_string(),
                ilvl_min: 82,
                exceptional: true,
                normal_max_sockets: 1,
                sockets: 2,
                max_quality: 20,
                total_listed: 250,
                sample_count: 10,
                p10_div: Some(0.25),
                p25_div: Some(0.30),
                median_div: Some(0.35),
                source: "poe2way".to_string(),
                fetched_at_utc: now_rfc3339,
                ..Default::default()
            }],
        };
        std::fs::write(
            normal_base_prices_path(&lg_dir),
            serde_json::to_string_pretty(&table).unwrap(),
        )
        .unwrap();

        // 1. `pcb bases scan` text output
        let scan_args = BasesArgs {
            action: BasesSubcommand::Scan {
                slot: Some("helmet".into()),
                league: None,
                min_listed: 15,
                min_ilvl: 75,
                limit: 20,
                exceptional_only: true,
                json: false,
            },
        };
        let scan_txt = run_bases(&scan_args, league, &tmp, &workspace_data_dir())
            .expect("pcb bases scan text");
        assert!(scan_txt.contains("Sorcerous Tiara"), "scan_txt={scan_txt}");
        assert!(scan_txt.contains("Buy URL"), "scan_txt={scan_txt}");
        assert!(
            scan_txt.contains("https://www.pathofexile.com/trade2/search/poe2/"),
            "scan_txt={scan_txt}"
        );

        // 2. `pcb bases list --json`
        let list_args = BasesArgs {
            action: BasesSubcommand::List {
                slot: None,
                league: None,
                min_ilvl: 75,
                exceptional_only: false,
                profitable_only: false,
                sort: BaseSortArg::Net,
                limit: 30,
                json: true,
            },
        };
        let list_json = run_bases(&list_args, league, &tmp, &workspace_data_dir())
            .expect("pcb bases list json");
        let parsed: serde_json::Value = serde_json::from_str(&list_json).expect("valid json");
        assert_eq!(parsed["total_cached"], 1);
        assert_eq!(parsed["returned"], 1);
        assert_eq!(parsed["entries"][0]["base_type"], "Sorcerous Tiara");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
