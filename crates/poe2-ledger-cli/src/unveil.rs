//! `pcb unveil`: V3 Well of Souls 3-way unveil choice ranker powered by
//! `poe2_merchant::evaluate_well_unveil_v3` (normalized parallel `poe2price -m` batch evaluation +
//! `Omen of Abyssal Echoes` reroll advice) and optional WinRT positioned OCR (`--ocr-image`).

use crate::item_cmd::{
    ItemInputSource, fmt_val, load_poe2db_required, read_item_text, solver_prices_from_book,
};
use anyhow::{Context, Result, bail};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{
    OcrTextLine, RevealModalKind, detect_reveal_modal_kind, parse_well_of_souls_ocr,
    parse_well_of_souls_ocr_positioned,
};
use poe2_merchant::{V3UnveilContext, V3UnveilReport, evaluate_well_unveil_v3};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Args, Debug, Clone)]
pub struct UnveilArgs {
    /// Path to raw PoE2 item text file, or `-` to read from stdin (defaults to stdin/clipboard).
    #[arg(long, alias = "file", conflicts_with = "stdin")]
    pub item: Option<String>,
    /// Read raw PoE2 item text from stdin.
    #[arg(long, conflicts_with = "item")]
    pub stdin: bool,
    /// Candidate unveiled mod line(s) from the Well of Souls (pass 2–3 times, or use `--ocr-image`).
    #[arg(long = "choice")]
    pub choices: Vec<String>,
    /// Optional screenshot image (PNG/JPG/BMP) of the Well of Souls modal to extract choices via WinRT OCR.
    #[arg(long)]
    pub ocr_image: Option<PathBuf>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Bypass ephemeral `poe2price_cache.json` cache.
    #[arg(long)]
    pub no_cache: bool,
    /// Emit structured `poe2_merchant::V3UnveilReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

pub(crate) fn resolve_unveil_input(args: &UnveilArgs) -> ItemInputSource {
    if args.stdin {
        return ItemInputSource::Stdin;
    }
    match args.item.as_deref() {
        Some("-") | Some("stdin") => ItemInputSource::Stdin,
        Some(p) => ItemInputSource::File(PathBuf::from(p)),
        None => ItemInputSource::Auto,
    }
}

pub fn run_unveil(
    args: &UnveilArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let mut detected_modal = RevealModalKind::Unknown;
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
        detected_modal = detect_reveal_modal_kind(&plain);
        parse_well_of_souls_ocr_positioned(&positioned, img.width as f32, img.height as f32)
            .or_else(|| parse_well_of_souls_ocr(&plain))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Could not detect Well of Souls choices in {}",
                    img_path.display()
                )
            })?
    } else if args.choices.len() >= 2 {
        args.choices
            .iter()
            .map(|c| c.replace("\\n", "\n"))
            .collect()
    } else {
        bail!("Provide 2–3 `--choice` arguments or `--ocr-image <path>`");
    };

    let options: [String; 3] = [
        normalized_choices.first().cloned().unwrap_or_default(),
        normalized_choices.get(1).cloned().unwrap_or_default(),
        normalized_choices.get(2).cloned().unwrap_or_default(),
    ];

    let input = resolve_unveil_input(args);
    let item_text = read_item_text(&input)?;

    let pdb = load_poe2db_required(state_dir, data_dir, league)?;
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_or_refresh_exchange(league, 1800);
    let prices = solver_prices_from_book(&book);
    let league_dir = league_state_dir(state_dir, league);

    let ctx = V3UnveilContext {
        league,
        league_dir: &league_dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: args.no_cache,
        bin_override: None,
        is_reforging_bench: detected_modal == RevealModalKind::ReforgingBench,
    };
    let report = evaluate_well_unveil_v3(&item_text, &options, &ctx)?;

    if args.json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }

    Ok(format_unveil_report_text(&report, prices.effective_cpd()))
}

/// Format a [`V3UnveilReport`] for CLI text output, including Abyssal Echoes reroll guidance.
pub(crate) fn format_unveil_report_text(report: &V3UnveilReport, cpd: f64) -> String {
    let mut out = String::new();
    let title = if report.item_name.is_empty() || report.item_name == report.base_type {
        report.base_type.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };
    let modal_hdr = if report.is_forgemark_reveal {
        "REFORGING BENCH (V3)"
    } else {
        "WELL OF SOULS (V3)"
    };
    let _ = writeln!(
        out,
        "{modal_hdr} · {title} [{}] ({}ms)",
        report.slot_key, report.elapsed_ms
    );
    if !report.verdict_banner.is_empty() {
        let _ = writeln!(out, "  VERDICT: {}", report.verdict_banner);
    }
    for opt in &report.options {
        if opt.option_text.trim().is_empty() {
            continue;
        }
        let tag = if opt.rank == 1 { "#1 TAKE" } else { "       " };
        let delta = if opt.delta_vs_second_div >= 0.0 {
            format!("+{:.2}d", opt.delta_vs_second_div)
        } else {
            format!("{:.2}d", opt.delta_vs_second_div)
        };
        let val_s = fmt_val(opt.value_div, cpd);
        let single_line = opt.option_text.replace('\n', " / ");
        let mdp_suffix = if opt.continuation_ev_div > opt.sell_div + 0.05 && opt.sell_div > 0.0 {
            match opt.continuation_move.as_deref() {
                Some(mv) => format!(" [Sell {} -> {mv} MDP {}]", fmt_val(opt.sell_div, cpd), fmt_val(opt.continuation_ev_div, cpd)),
                None => format!(" [Sell {} -> MDP {}]", fmt_val(opt.sell_div, cpd), fmt_val(opt.continuation_ev_div, cpd)),
            }
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "  [{tag}] Box#{box_n} {val_s:>7} ({delta:>7}) | {single_line}{mdp_suffix}",
            box_n = opt.index + 1,
        );
    }
    if report.is_forgemark_reveal {
        let _ = writeln!(
            out,
            "  [FORGE  ] Base: {} | Forgemark / Bloodmark locks as Fractured (Abyssal Echoes illegal)",
            fmt_val(report.base_value_div, cpd),
        );
    } else {
        let rec_tag = if report.recommend_echoes_reroll {
            "REROLL RECOMMENDED"
        } else {
            "KEEP BEST"
        };
        let reroll_s = if report.reroll_ev_div > 0.0 {
            format!(" | Reroll EV: {}", fmt_val(report.reroll_ev_div, cpd))
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "  [ECHOES ] Base: {} | Echoes Cost: {}{reroll_s} | recommend_echoes_reroll={} ({rec_tag})",
            fmt_val(report.base_value_div, cpd),
            fmt_val(report.echoes_cost_div, cpd),
            report.recommend_echoes_reroll,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::V3UnveilOption;

    fn sample_v3_report(recommend_reroll: bool) -> V3UnveilReport {
        V3UnveilReport {
            item_name: "Dread Grip".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            best_index: 0,
            best_value_div: if recommend_reroll { 8.1 } else { 14.5 },
            margin_over_second_div: if recommend_reroll { 0.3 } else { 6.0 },
            base_value_div: 8.0,
            echoes_cost_div: 2.5,
            reroll_ev_div: if recommend_reroll { 10.5 } else { 9.5 },
            is_forgemark_reveal: false,
            unveil_side: "prefix".into(),
            recommend_echoes_reroll: recommend_reroll,
            verdict_banner: if recommend_reroll {
                "REROLL w/ Abyssal Echoes (2.50d) — all 3 options weak".into()
            } else {
                "PICK #1 (14.50d, +6.00d over #2)".into()
            },
            options: vec![
                V3UnveilOption {
                    index: 0,
                    rank: 1,
                    option_text: "Adds 26 to 44 Fire damage to Attacks".into(),
                    value_div: if recommend_reroll { 8.1 } else { 14.5 },
                    sell_div: if recommend_reroll { 8.1 } else { 14.5 },
                    continuation_ev_div: if recommend_reroll { 8.1 } else { 14.5 },
                    continuation_move: None,
                    delta_vs_second_div: if recommend_reroll { 0.3 } else { 6.0 },
                    synthesized_text: String::new(),
                },
                V3UnveilOption {
                    index: 1,
                    rank: 2,
                    option_text: "+35 to maximum Mana".into(),
                    value_div: if recommend_reroll { 7.8 } else { 8.5 },
                    sell_div: if recommend_reroll { 7.8 } else { 8.5 },
                    continuation_ev_div: if recommend_reroll { 7.8 } else { 8.5 },
                    continuation_move: None,
                    delta_vs_second_div: if recommend_reroll { -0.3 } else { -6.0 },
                    synthesized_text: String::new(),
                },
                V3UnveilOption {
                    index: 2,
                    rank: 3,
                    option_text: "+12 to Accuracy Rating".into(),
                    value_div: 7.5,
                    sell_div: 7.5,
                    continuation_ev_div: 7.5,
                    continuation_move: None,
                    delta_vs_second_div: if recommend_reroll { -0.6 } else { -7.0 },
                    synthesized_text: String::new(),
                },
            ],
            elapsed_ms: 115,
        }
    }

    #[test]
    fn cli_v3_unveil_text_renders_pick_and_echoes_hint() {
        let keep = sample_v3_report(false);
        let txt_keep = format_unveil_report_text(&keep, 25.0);
        assert!(txt_keep.contains("WELL OF SOULS (V3)"), "txt={txt_keep}");
        assert!(txt_keep.contains("PICK #1 (14.50d"), "txt={txt_keep}");
        assert!(txt_keep.contains("[#1 TAKE] Box#1"), "txt={txt_keep}");
        assert!(
            txt_keep.contains("recommend_echoes_reroll=false (KEEP BEST)"),
            "txt={txt_keep}"
        );

        let reroll = sample_v3_report(true);
        let txt_reroll = format_unveil_report_text(&reroll, 25.0);
        assert!(txt_reroll.contains("REROLL w/ Abyssal Echoes"), "txt={txt_reroll}");
        assert!(
            txt_reroll.contains("recommend_echoes_reroll=true (REROLL RECOMMENDED)"),
            "txt={txt_reroll}"
        );
    }

    #[test]
    fn unveil_input_resolves_file_alias_item_and_stdin_consistently() {
        let base = UnveilArgs {
            item: None,
            stdin: false,
            choices: vec!["Mod A".into(), "Mod B".into()],
            ocr_image: None,
            league: None,
            no_cache: false,
            json: false,
        };
        assert_eq!(resolve_unveil_input(&base), ItemInputSource::Auto);

        let mut with_file = base.clone();
        with_file.item = Some("sample_item.txt".into());
        assert_eq!(
            resolve_unveil_input(&with_file),
            ItemInputSource::File(PathBuf::from("sample_item.txt"))
        );

        let mut with_stdin = base.clone();
        with_stdin.stdin = true;
        assert_eq!(resolve_unveil_input(&with_stdin), ItemInputSource::Stdin);

        let mut with_dash = base;
        with_dash.item = Some("-".into());
        assert_eq!(resolve_unveil_input(&with_dash), ItemInputSource::Stdin);
    }
}
