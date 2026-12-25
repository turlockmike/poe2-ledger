//! `pcb unveil` subcommand: passive Well of Souls / Reforging Bench unveil choice ranker powered by
//! `poe2-craft-solver::rank_unveil_choices` and WinRT positioned OCR (`--ocr-image`).

use crate::craft_solve::{
    ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book,
};
use anyhow::{Context, Result};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{
    CraftSolverEngine, LeafValuator, OcrTextLine, UnveilReport, format_unveil_value_div,
    parse_well_of_souls_ocr, parse_well_of_souls_ocr_positioned, rank_unveil_choices_with_valuator,
    state_from_parsed,
};
use poe2_merchant::live_surface::{LiveSurfaceValuator, load_live_surface};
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

    let surface_valuator = load_cached_unveil_valuator(state_dir, league, &engine, &item_text);
    let report = rank_unveil_choices_with_valuator(
        &item_text,
        &normalized_choices,
        engine.gbdt_bank(),
        surface_valuator
            .as_ref()
            .map(|v| v as &dyn LeafValuator),
        engine.poe2db(),
        engine.prices(),
    )
    .map_err(|e| anyhow::anyhow!("Unveil ranking failed: {e}"))?;

    if args.json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }

    Ok(format_unveil_report_text(&report))
}

/// Load the cached Live Trade2 Surface valuator for the item's slot from the active league directory
/// (matching `hud_cards.rs` and `pcb craft-solve`), returning `None` if absent or uncovered.
pub(crate) fn load_cached_unveil_valuator(
    state_dir: &Path,
    league: &str,
    engine: &CraftSolverEngine,
    item_text: &str,
) -> Option<LiveSurfaceValuator> {
    let parsed = engine.parse_item(item_text).ok()?;
    let (_, meta) = state_from_parsed(&parsed);
    let league_dir = league_state_dir(state_dir, league);
    let surf_path = poe2_merchant::live_surface_path(&league_dir, &parsed.slot_key);
    let surf = load_live_surface(&surf_path)?;
    let val = LiveSurfaceValuator::from_surface(surf);
    val.covers_item(&meta).then_some(val)
}

/// Format an [`UnveilReport`] for CLI text output, including `reroll_ev_div` and `recommend_reroll`
/// whenever Abyssal Echoes rerolling applies (`!is_forgemark_reveal && reroll_ev_div > 0.0`).
pub(crate) fn format_unveil_report_text(report: &UnveilReport) -> String {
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
    if !report.is_forgemark_reveal && report.reroll_ev_div.is_finite() && report.reroll_ev_div > 0.0
    {
        let best_ev = report
            .choices
            .iter()
            .map(|c| c.ev_div)
            .fold(0.0_f64, f64::max);
        let delta = report.reroll_ev_div - best_ev;
        let delta_s = if delta >= 0.0 {
            format!("+{delta:.2}d")
        } else {
            format!("{delta:.2}d")
        };
        let reroll_s = format_unveil_value_div(report.reroll_ev_div, cpd);
        let rec_tag = if report.recommend_reroll {
            "REROLL RECOMMENDED"
        } else {
            "KEEP BEST"
        };
        let _ = writeln!(
            out,
            "  [ECHOES ] Reroll EV: {reroll_s} ({delta_s} vs best) | recommend_reroll={} ({rec_tag})",
            report.recommend_reroll
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::UnveilChoiceRank;

    fn sample_report(is_forgemark: bool, reroll_ev: f64, recommend_reroll: bool) -> UnveilReport {
        UnveilReport {
            item_name: "Dread Grip".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            ilvl: 82,
            chaos_per_div: 25.0,
            is_forgemark_reveal: is_forgemark,
            reroll_ev_div: reroll_ev,
            recommend_reroll,
            verdict_banner: if recommend_reroll {
                "REROLL w/ ECHOES (Avg 14.2d) — Best here #1 only 1.8d!".into()
            } else {
                "PICK #1 · T1 Fire Dmg (10.0d) — Beats Reroll (~2.40d)".into()
            },
            choices: vec![
                UnveilChoiceRank {
                    index: 0,
                    rank: 1,
                    is_best: true,
                    tier: 1,
                    tier_label: "T1".into(),
                    is_desecrated_exclusive: false,
                    mod_side: "P".into(),
                    mod_text: "Adds 26 to 44 Fire damage to Attacks".into(),
                    sell_div: if recommend_reroll { 1.8 } else { 10.0 },
                    mdp_ev_div: if recommend_reroll { 1.8 } else { 10.0 },
                    ev_div: if recommend_reroll { 1.8 } else { 10.0 },
                    floor_q30_div: if recommend_reroll { 1.4 } else { 8.5 },
                    median_q50_div: if recommend_reroll { 1.8 } else { 10.0 },
                    list_price: if recommend_reroll { "2d".into() } else { "10d".into() },
                    delta_vs_second_div: 1.0,
                    projected_es: 0,
                    total_dps: 0.0,
                },
                UnveilChoiceRank {
                    index: 1,
                    rank: 2,
                    is_best: false,
                    tier: 4,
                    tier_label: "T4".into(),
                    is_desecrated_exclusive: false,
                    mod_side: "P".into(),
                    mod_text: "+35 to maximum Mana".into(),
                    sell_div: 0.8,
                    mdp_ev_div: 0.8,
                    ev_div: 0.8,
                    floor_q30_div: 0.6,
                    median_q50_div: 0.8,
                    list_price: "20c".into(),
                    delta_vs_second_div: -1.0,
                    projected_es: 0,
                    total_dps: 0.0,
                },
            ],
            elapsed_ms: 4.2,
        }
    }

    #[test]
    fn cli_unveil_text_output_prints_reroll_ev_and_recommend_reroll() {
        let rep_reroll = sample_report(false, 14.2, true);
        let txt_reroll = format_unveil_report_text(&rep_reroll);
        assert!(txt_reroll.contains("WELL OF SOULS"), "txt={txt_reroll}");
        assert!(txt_reroll.contains("Reroll EV: 14.2d"), "txt={txt_reroll}");
        assert!(
            txt_reroll.contains("recommend_reroll=true"),
            "txt={txt_reroll}"
        );
        assert!(txt_reroll.contains("+12.40d vs best"), "txt={txt_reroll}");

        let rep_keep = sample_report(false, 2.4, false);
        let txt_keep = format_unveil_report_text(&rep_keep);
        assert!(txt_keep.contains("Reroll EV: 2.40d"), "txt={txt_keep}");
        assert!(txt_keep.contains("recommend_reroll=false"), "txt={txt_keep}");
        assert!(txt_keep.contains("-7.60d vs best"), "txt={txt_keep}");

        // Reforging Bench must not emit Echoes reroll row
        let rep_fm = sample_report(true, 0.0, false);
        let txt_fm = format_unveil_report_text(&rep_fm);
        assert!(txt_fm.contains("REFORGING BENCH"), "txt={txt_fm}");
        assert!(!txt_fm.contains("[ECHOES ]"), "txt={txt_fm}");
    }

    #[test]
    fn cli_unveil_valuator_returns_none_when_surface_missing() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2-ledger-cli-unveil-nosurf-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let engine = CraftSolverEngine::load_optional(None, None);
        let item = "Item Class: Boots\nRarity: Rare\nTest Boots\nSekhema Sandals\n--------\nItem Level: 82\n--------\nDesecrated Prefix";
        assert!(
            load_cached_unveil_valuator(&tmp, "Conquerors of Wraeclast", &engine, item).is_none()
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
