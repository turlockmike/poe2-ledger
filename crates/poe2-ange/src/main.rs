//! `poe2-ange`: Strictly isolated, READ-ONLY Ange merchant sales checker & `state.json` updater.
//!
//! HARD SAFETY RULES (enforced by construction):
//! 1. NEVER linked into `poe2-hud`.
//! 2. Read-only only: never collects, reprices, lists, buys, or removes items.
//! 3. Human-like input only when driving UI; no fast mode.
//! 4. Can also ingest/import a `last_run.json` snapshot into the shared `state.json`.

use anyhow::Result;
use chrono::Utc;
use clap::Parser;
use poe2_core::state::{AngeSummary, PlayerState};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "poe2-ange",
    version,
    about = "Isolated read-only Ange sales report & state.json sync"
)]
struct Args {
    /// Import an Ange JSON report (e.g. `last_run.json`) into `state.json`.
    #[arg(long)]
    import_json: Option<PathBuf>,
    /// Directory containing `state.json`.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Print current Ange summary from `state.json`.
    #[arg(long)]
    status: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LegacyAngeRun {
    #[serde(default)]
    uncollected_div: f64,
    #[serde(default)]
    sales: Vec<serde_json::Value>,
    #[serde(default)]
    total_div: f64,
}

fn default_state_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("poe2-hud")
}

fn main() -> Result<()> {
    let args = Args::parse();
    let state_dir = args.state_dir.unwrap_or_else(default_state_dir);
    let state_path = state_dir.join("state.json");

    if let Some(import_path) = args.import_json {
        let raw = std::fs::read_to_string(&import_path)?;
        let run: LegacyAngeRun = serde_json::from_str(&raw)?;
        let mut st = PlayerState::load_or_default(&state_path);
        st.ange = Some(AngeSummary {
            checked_at: Utc::now(),
            uncollected_div: run.uncollected_div,
            recent_sales_count: run.sales.len(),
            recent_sales_div: run.total_div,
        });
        st.updated_at = Utc::now();
        st.save_atomic(&state_path)?;
        println!(
            "Synced Ange summary into {:?}: {} sales ({:.2} div), uncollected {:.2} div",
            state_path,
            run.sales.len(),
            run.total_div,
            run.uncollected_div
        );
        return Ok(());
    }

    if args.status {
        let st = PlayerState::load_or_default(&state_path);
        match st.ange {
            Some(a) => println!(
                "Last Ange check: {} | Uncollected: {:.2} div | Recent: {} sales ({:.2} div)",
                a.checked_at, a.uncollected_div, a.recent_sales_count, a.recent_sales_div
            ),
            None => println!("No Ange summary recorded in {:?}", state_path),
        }
        return Ok(());
    }

    println!("poe2-ange (isolated read-only CLI). Use --status or --import-json <last_run.json>.");
    Ok(())
}
