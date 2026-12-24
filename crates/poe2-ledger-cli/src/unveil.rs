//! `pcb unveil` subcommand: passive Well of Souls / Reforging Bench unveil choice ranker powered by
//! `poe2-craft-solver::rank_unveil_choices` and WinRT positioned OCR (`--ocr-image`).

use crate::craft_solve::{
    ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book,
};
use anyhow::{Context, Result};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_craft_solver::{
    CraftSolverEngine, OcrTextLine, format_unveil_value_div, parse_well_of_souls_ocr,
    parse_well_of_souls_ocr_positioned,
};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Args, Debug, Clone)]
pub struct UnveilArgs {
    /// Path to raw PoE2 item text file, or `-` to read from stdin (defaults to stdin/clipboard).
    #[arg(long)]
    pub item: Option<String>,
    /// Candidate unveiled mod line(s) from the Well of Souls (pass 2–3 times, or use `--ocr-image`).
    #[arg(long = "choice")]
    pub choices: Vec<String>,
    /// Optional screenshot image (PNG/JPG/BMP) of the Well of Souls / Reforging Bench modal to
    /// extract choices from automatically via native WinRT positioned OCR.
    #[arg(long)]
    pub ocr_image: Option<PathBuf>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured `poe2_craft_solver::UnveilReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

pub fn run_unveil(
    args: &UnveilArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let normalized_choices: Vec<String> = if let Some(ref img_path) = args.ocr_image {
        let img = poe2_cv::imread_bgr(img_path)
            .with_context(|| format!("failed to load OCR screenshot {}", img_path.display()))?;
        let ocr = poe2_win::ocr::WinRtOcr::new("en");
        let raw_lines = ocr.recognize_positioned_lines(&img)?;
        let positioned: Vec<OcrTextLine> = raw_lines
            .iter()
            .map(|l| OcrTextLine {
                text: l.text.clone(),
                x: l.x,
                y: l.y,
                w: l.w,
                h: l.h,
            })
            .collect();
        let plain: Vec<String> = raw_lines.into_iter().map(|l| l.text).collect();
        parse_well_of_souls_ocr_positioned(&positioned, img.width as f32, img.height as f32)
            .or_else(|| parse_well_of_souls_ocr(&plain))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Could not detect Well of Souls / Reforging Bench choices in {}",
                    img_path.display()
                )
            })?
    } else if !args.choices.is_empty() {
        // Allow `\n` escape sequences in CLI `--choice` arguments for 2-line hybrid mods
        args.choices
            .iter()
            .map(|c| c.replace("\\n", "\n"))
            .collect()
    } else {
        anyhow::bail!("Provide at least two `--choice` arguments or `--ocr-image <path>`");
    };

    let input = match args.item.as_deref() {
        Some("-") | Some("stdin") => ItemInputSource::Stdin,
        Some(p) => ItemInputSource::File(PathBuf::from(p)),
        None => ItemInputSource::Auto,
    };
    let item_text = read_item_text(&input)?;

    let gbdt_path = resolve_solver_artifact(state_dir, data_dir, league, "eval_trees_1_0.bin");
    let poe2db_path = resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json");

    let mut engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    if let Ok(book) = ninja.fetch_book(league, false) {
        engine.set_prices(solver_prices_from_book(&book));
    }

    let report = engine
        .rank_unveil(&item_text, &normalized_choices)
        .map_err(|e| anyhow::anyhow!("Unveil ranking failed: {e}"))?;

    if args.json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }

    let mut out = String::new();
    let title = if report.item_name.is_empty() {
        report.base_type.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };
    let modal_hdr = if report.is_forgemark_reveal {
        "REFORGING BENCH"
    } else {
        "WELL OF SOULS"
    };
    let _ = writeln!(
        out,
        "{modal_hdr} · {title} [{} i{}] ({:.2}ms)",
        report.slot_key, report.ilvl, report.elapsed_ms
    );
    if !report.verdict_banner.is_empty() {
        let _ = writeln!(out, "  VERDICT: {}", report.verdict_banner);
    }
    let cpd = report.chaos_per_div.max(1.0);
    for c in &report.choices {
        let tag = if c.is_best { "#1 TAKE" } else { "       " };
        let tier = if c.tier_label.is_empty() {
            "--"
        } else {
            c.tier_label.as_str()
        };
        let delta = if c.delta_vs_second_div >= 0.0 {
            format!("+{:.2}d", c.delta_vs_second_div)
        } else {
            format!("{:.2}d", c.delta_vs_second_div)
        };
        let sell_s = format_unveil_value_div(c.sell_div, cpd);
        let mdp_note = if c.mdp_ev_div > c.sell_div + 0.05 {
            format!(" (MDP {:.2}d)", c.mdp_ev_div)
        } else {
            String::new()
        };
        let single_line = c.mod_text.replace('\n', " / ");
        let _ = writeln!(
            out,
            "  [{tag}] Box#{box_n} [{tier:>2}] {sell_s:>6}{mdp_note} ({delta:>7}) | {single_line}",
            box_n = c.index + 1,
        );
    }
    Ok(out)
}
