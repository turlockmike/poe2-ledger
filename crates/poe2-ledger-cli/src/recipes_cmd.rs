//! `pcb recipes`: Declarative 10-slot PoE2 1.0 live crafting recipe catalog validator,
//! offline orb-cost calculator, clickable Trade2 buy/sell URL builder, and optional `--live`
//! Trade2 profit scanner.

use crate::item_cmd::{fmt_signed, fmt_val, truncate_chars};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::Args;
use poe2_core::market::{NinjaClient, PriceBook};
use poe2_core::state::league_state_dir;
use poe2_merchant::{
    CraftRecipeCatalog, RECIPES_SCHEMA_VERSION, RecipeEvalSheet, RecipeLiveEval,
    evaluate_recipe_live, evaluate_recipe_offline_math_for_league, load_recipe_catalog,
    validate_recipe_catalog,
};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub const CRAFT_RECIPES_FILENAME: &str = "craft_recipes.json";

/// Arguments for `pcb recipes`.
#[derive(Args, Debug, Clone)]
pub struct RecipesArgs {
    /// Filter recipes by slot, ID, or title substring (case-insensitive).
    #[arg(long)]
    pub slot: Option<String>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Fetch live Trade2 buy/sell floors and compute live profit/ROI (default: offline catalog + orb mat costs + clickable URLs).
    #[arg(long)]
    pub live: bool,
    /// Bypass the 30-minute `recipes_eval_cache.json` cache when running `--live`.
    #[arg(long)]
    pub no_cache: bool,
    /// Print full clickable Trade2 Buy URLs on indented lines below each recipe row.
    #[arg(long)]
    pub urls: bool,
    /// Emit structured JSON (`RecipeEvalSheet` or validation report) to stdout.
    #[arg(long)]
    pub json: bool,
    /// Validate every recipe in `craft_recipes.json` against PoE2 1.0 legality rules and exit non-zero on any error.
    #[arg(long)]
    pub validate: bool,
    /// Optional explicit path to a `craft_recipes.json` catalog file.
    #[arg(long)]
    pub catalog: Option<PathBuf>,
}

/// Resolve `craft_recipes.json` from explicit `--catalog`, league dir, or `data_dir`.
pub fn resolve_recipes_catalog_path(
    explicit: Option<&Path>,
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    let league_path = league_state_dir(state_dir, league).join(CRAFT_RECIPES_FILENAME);
    if league_path.is_file() {
        return league_path;
    }
    data_dir.join(CRAFT_RECIPES_FILENAME)
}

/// Build an exact `orb_name -> divine` price map from a `poe.ninja` [`PriceBook`].
pub fn orb_prices_div_from_book(book: &PriceBook) -> HashMap<String, f64> {
    let cpd = if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else {
        22.5
    };
    let epd = if book.ex_per_div.is_finite() && book.ex_per_div > 0.0 {
        book.ex_per_div
    } else {
        250.0
    };
    let mut map = HashMap::with_capacity(book.by_name.len() + 3);
    map.insert("Divine Orb".to_string(), 1.0);
    map.insert("Chaos Orb".to_string(), 1.0 / cpd);
    map.insert("Exalted Orb".to_string(), 1.0 / epd);
    for (name, p) in &book.by_name {
        let div = if p.divine.is_finite() && p.divine > 0.0 {
            p.divine
        } else if p.chaos.is_finite() && p.chaos > 0.0 {
            p.chaos / cpd
        } else if p.exalted.is_finite() && p.exalted > 0.0 {
            p.exalted / epd
        } else {
            continue;
        };
        map.insert(name.clone(), div);
    }
    map
}

fn recipe_matches_slot_filter(
    slot: &str,
    id: &str,
    title: &str,
    filter: Option<&str>,
) -> bool {
    let Some(f) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let fl = f.to_ascii_lowercase();
    slot.to_ascii_lowercase().contains(&fl)
        || id.to_ascii_lowercase().contains(&fl)
        || title.to_ascii_lowercase().contains(&fl)
}

/// Execute `pcb recipes`.
pub fn run_recipes(
    args: &RecipesArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let cat_path =
        resolve_recipes_catalog_path(args.catalog.as_deref(), state_dir, data_dir, league);
    let catalog: CraftRecipeCatalog = load_recipe_catalog(&cat_path)?;

    if args.validate {
        let errs = validate_recipe_catalog(&catalog);
        if args.json {
            let payload = serde_json::json!({
                "catalog": cat_path.display().to_string(),
                "recipe_count": catalog.recipes.len(),
                "valid": errs.is_empty(),
                "errors": errs,
            });
            let text = serde_json::to_string_pretty(&payload)?;
            if !errs.is_empty() {
                bail!("Recipe catalog validation failed:\n{text}");
            }
            return Ok(text);
        }
        if !errs.is_empty() {
            let mut msg = format!(
                "FAIL: {} validation error(s) in {} ({} recipes):\n",
                errs.len(),
                cat_path.display(),
                catalog.recipes.len()
            );
            for e in &errs {
                let _ = writeln!(msg, "  - {e}");
            }
            bail!("{msg}");
        }
        return Ok(format!(
            "OK: {} recipe(s) in {} passed all PoE2 1.0 legality & Trade2 checks.\n",
            catalog.recipes.len(),
            cat_path.display()
        ));
    }

    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = if args.live {
        ninja.load_or_refresh_exchange(league, 1800)
    } else {
        ninja.load_cached_book(league)
    };
    let cpd = if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else {
        22.5
    };
    let epd = if book.ex_per_div.is_finite() && book.ex_per_div > 0.0 {
        book.ex_per_div
    } else {
        250.0
    };
    let orb_prices = orb_prices_div_from_book(&book);
    let league_dir = league_state_dir(state_dir, league);
    let session = if args.live {
        poe2_win::credential::read_poe_session()
    } else {
        None
    };

    let mut available_slots: Vec<String> = catalog
        .recipes
        .iter()
        .map(|r| r.slot.clone())
        .collect();
    available_slots.sort();
    available_slots.dedup();

    let filtered: Vec<_> = catalog
        .recipes
        .iter()
        .filter(|r| recipe_matches_slot_filter(&r.slot, &r.id, &r.title, args.slot.as_deref()))
        .collect();

    let mut results: Vec<RecipeLiveEval> = Vec::with_capacity(filtered.len());
    let mut warnings: Vec<String> = Vec::new();
    for spec in filtered {
        if args.live {
            match evaluate_recipe_live(
                spec,
                league,
                &league_dir,
                &orb_prices,
                cpd,
                epd,
                session.as_deref(),
                args.no_cache,
            ) {
                Ok(ev) => results.push(ev),
                Err(e) => {
                    warnings.push(format!("{}: live fetch failed ({e})", spec.id));
                    results.push(evaluate_recipe_offline_math_for_league(
                        spec,
                        league,
                        0.0,
                        0.0,
                        &orb_prices,
                    ));
                }
            }
        } else {
            results.push(evaluate_recipe_offline_math_for_league(
                spec,
                league,
                0.0,
                0.0,
                &orb_prices,
            ));
        }
    }

    let mut sheet = RecipeEvalSheet {
        schema_version: RECIPES_SCHEMA_VERSION,
        league: league.to_string(),
        updated_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        results,
    };
    if args.live {
        sheet.sort_by_profit_desc();
    }

    if args.json {
        return serde_json::to_string_pretty(&sheet)
            .context("Failed to serialize RecipeEvalSheet to JSON");
    }

    Ok(format_recipes_table_with_options(
        &sheet,
        args.live,
        args.urls,
        args.slot.as_deref(),
        &available_slots,
        cpd,
        &warnings,
    ))
}

/// Format a [`RecipeEvalSheet`] as a crisp ranked terminal table (backwards-compatible wrapper).
#[allow(dead_code)]
pub fn format_recipes_table(
    sheet: &RecipeEvalSheet,
    live_mode: bool,
    cpd: f64,
    warnings: &[String],
) -> String {
    format_recipes_table_with_options(sheet, live_mode, false, None, &[], cpd, warnings)
}

/// Format a [`RecipeEvalSheet`] as a crisp ranked terminal table with optional indented Trade2 URLs
/// and helpful slot listing when `--slot <X>` matches 0 recipes.
pub fn format_recipes_table_with_options(
    sheet: &RecipeEvalSheet,
    live_mode: bool,
    show_urls: bool,
    slot_filter: Option<&str>,
    available_slots: &[String],
    cpd: f64,
    warnings: &[String],
) -> String {
    let mut out = String::new();
    let mode_lbl = if live_mode {
        "LIVE Trade2"
    } else {
        "OFFLINE Catalog + Orb Mat Costs"
    };
    let _ = writeln!(
        out,
        "=== PoE2 1.0 Crafting Recipes ({}) [{} | {} recipe(s)] ===",
        sheet.league,
        mode_lbl,
        sheet.results.len()
    );

    if sheet.results.is_empty() {
        if let Some(f) = slot_filter.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "No recipes matched --slot \"{f}\".");
            if !available_slots.is_empty() {
                let _ = writeln!(out, "Available slots: {}", available_slots.join(", "));
            }
        } else {
            let _ = writeln!(out, "No recipes found in catalog.");
        }
        return out;
    }

    if !live_mode && !show_urls {
        let _ = writeln!(
            out,
            "Tip: pass `--live` for live Trade2 buy/sell floors & ROI, or `--urls` to print full Trade2 Buy URLs."
        );
    } else if !live_mode {
        let _ = writeln!(
            out,
            "Tip: pass `--live` to fetch live Trade2 buy/sell floors & rank by Expected Profit / ROI."
        );
    } else if !show_urls {
        let _ = writeln!(
            out,
            "Tip: pass `--urls` (or `--json`) to print full clickable Trade2 Buy URLs."
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(
        out,
        "  {:<16} {:<34} {:>8} {:>9} {:>9} {:>10} {:>7} {:>7}",
        "Slot", "Recipe", "Mat Cost", "Buy Floor", "Sell Med", "Exp Profit", "ROI%", "Stock"
    );
    let _ = writeln!(out, "  {}", "-".repeat(107));

    for r in &sheet.results {
        let buy_s = r
            .buy_floor_div
            .map(|v| fmt_val(v, cpd))
            .unwrap_or_else(|| "—".to_string());
        let sell_s = r
            .sell_median_div
            .map(|v| fmt_val(v, cpd))
            .unwrap_or_else(|| "—".to_string());
        let (profit_s, roi_s, stock_s) = if r.buy_floor_div.is_some() || r.sell_median_div.is_some()
        {
            (
                fmt_signed(r.expected_profit_div, cpd),
                format!("{:+.0}%", r.roi_pct),
                format!("{}/{}", r.buy_stock, r.sell_stock),
            )
        } else {
            ("—".to_string(), "—".to_string(), "—".to_string())
        };
        let _ = writeln!(
            out,
            "  {:<16} {:<34} {:>8} {:>9} {:>9} {:>10} {:>7} {:>7}",
            truncate_chars(&r.slot, 16),
            truncate_chars(&r.title, 34),
            fmt_val(r.mat_cost_div, cpd),
            buy_s,
            sell_s,
            profit_s,
            roi_s,
            stock_s,
        );
        if show_urls && !r.buy_url.is_empty() {
            let _ = writeln!(out, "      Buy URL: {}", r.buy_url);
        }
        if !r.missing_mat_names.is_empty() {
            let _ = writeln!(
                out,
                "      (unpriced mats in local ninja cache: {})",
                r.missing_mat_names.join(", ")
            );
        }
    }

    if !warnings.is_empty() {
        let _ = writeln!(out);
        for w in warnings {
            let _ = writeln!(out, "WARN: {w}");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_data_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
    }

    #[test]
    fn recipes_validate_passes_on_workspace_catalog() {
        let tmp = std::env::temp_dir().join(format!("pcb-recipes-val-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let args = RecipesArgs {
            slot: None,
            league: None,
            live: false,
            no_cache: false,
            urls: false,
            json: false,
            validate: true,
            catalog: None,
        };
        let out = run_recipes(&args, "Conquerors of Wraeclast", &tmp, &workspace_data_dir())
            .expect("workspace craft_recipes.json must validate cleanly");
        assert!(out.starts_with("OK:"), "out={out}");
        assert!(out.contains("passed all PoE2 1.0 legality"), "out={out}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn recipes_offline_table_stays_concise_by_default_and_prints_urls_with_flag() {
        let tmp = std::env::temp_dir().join(format!("pcb-recipes-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let args = RecipesArgs {
            slot: Some("boots".into()),
            league: None,
            live: false,
            no_cache: false,
            urls: false,
            json: false,
            validate: false,
            catalog: None,
        };
        let out = run_recipes(&args, "Conquerors of Wraeclast", &tmp, &workspace_data_dir())
            .expect("offline recipes table");
        assert!(out.contains("Boots (INT)"), "out={out}");
        assert!(out.contains("Slot"), "out={out}");
        assert!(
            !out.contains("https://www.pathofexile.com/trade2/search/poe2/"),
            "default table must not inline 1,100-char Trade2 URLs:\n{out}"
        );

        let mut with_urls = args;
        with_urls.urls = true;
        let out_urls = run_recipes(&with_urls, "Conquerors of Wraeclast", &tmp, &workspace_data_dir())
            .expect("recipes table with --urls");
        assert!(
            out_urls.contains("      Buy URL: https://www.pathofexile.com/trade2/search/poe2/"),
            "expected indented Buy URL line with --urls:\n{out_urls}"
        );

        // Unmatched --slot filter lists valid slots clearly
        let empty_args = RecipesArgs {
            slot: Some("NonexistentSlotXYZ".into()),
            league: None,
            live: false,
            no_cache: false,
            urls: false,
            json: false,
            validate: false,
            catalog: None,
        };
        let empty_out = run_recipes(
            &empty_args,
            "Conquerors of Wraeclast",
            &tmp,
            &workspace_data_dir(),
        )
        .expect("unmatched slot filter should succeed with helpful note");
        assert!(
            empty_out.contains("No recipes matched --slot \"NonexistentSlotXYZ\""),
            "empty_out={empty_out}"
        );
        assert!(
            empty_out.contains("Available slots:") && empty_out.contains("Boots (INT)"),
            "empty_out={empty_out}"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
