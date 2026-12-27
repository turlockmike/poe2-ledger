//! `pcb brief`: Deterministic PoE2 1.0 Craft Brief builder (legal moves, cached Trade2 comps,
//! `poe2price -m` estimate, and slot memory) without any legacy solver engine dependency.

use crate::item_cmd::{
    ItemInputSource, load_poe2db_required, read_item_text, solver_prices_from_book,
};
use anyhow::{Context, Result};
use chrono::Utc;
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{
    compute_legal_moves, is_attack_weapon_slot, parse_poe2_item, projected_defences,
    state_from_parsed,
};
use poe2_merchant::{
    BriefCompListing, BriefCompSummary, BriefItemFlags, BriefItemState, BriefLegalMove,
    BriefModLine, CRAFT_BRIEF_SCHEMA_VERSION, CraftBrief, annotate_whittle_rewhittle_note,
    fetch_live_comps_auto, hash_item_text, live_comp_input_from_parsed, load_active_slot_lessons,
    load_local_factor_model_cached, load_model_overrides_cached, load_recent_slot_sales,
    load_slot_playbook_hits, normalize_ctrl_alt_c_for_poe2price,
};
use std::path::{Path, PathBuf};

#[derive(Args, Debug, Clone)]
pub struct BriefArgs {
    /// Read raw PoE2 item text (`Ctrl+C` / `Ctrl+Alt+C`) from a file.
    #[arg(long, conflicts_with_all = ["stdin", "clipboard"])]
    pub file: Option<PathBuf>,
    /// Read raw PoE2 item text from stdin.
    #[arg(long, conflicts_with = "clipboard")]
    pub stdin: bool,
    /// Read raw PoE2 item text from the OS clipboard.
    #[arg(long)]
    pub clipboard: bool,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Skip live Trade2 comp fetches (100% offline deterministic brief).
    #[arg(long)]
    pub offline: bool,
    /// Bypass the 15-minute live Trade2 comps disk cache.
    #[arg(long)]
    pub no_cache: bool,
    /// Emit structured JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

fn input_source_from_flags(file: Option<PathBuf>, stdin: bool, clipboard: bool) -> ItemInputSource {
    if let Some(p) = file {
        ItemInputSource::File(p)
    } else if stdin {
        ItemInputSource::Stdin
    } else if clipboard {
        ItemInputSource::Clipboard
    } else {
        ItemInputSource::Auto
    }
}

/// Execute `pcb brief`.
pub fn run_brief(args: &BriefArgs, league: &str, state_dir: &Path, data_dir: &Path) -> Result<String> {
    let now = Utc::now();
    let league_dir = league_state_dir(state_dir, league);
    let source = input_source_from_flags(args.file.clone(), args.stdin, args.clipboard);
    let item_text = read_item_text(&source)?;

    let pdb = load_poe2db_required(state_dir, data_dir, league)?;
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = if args.offline {
        ninja.load_cached_book(league)
    } else {
        ninja.load_or_refresh_exchange(league, 1800)
    };
    let prices = solver_prices_from_book(&book);
    let cpd = prices.effective_cpd();
    let epd = prices.effective_epd();

    let parsed = parse_poe2_item(&item_text, &pdb)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (root, meta) = state_from_parsed(&parsed);
    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let legal_report = compute_legal_moves(&parsed, &root, &meta, &prices, &pools);

    let (max_p, max_s) = meta.max_ps();
    let (proj_a, proj_b, proj_c) = projected_defences(&root, &meta, false);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (cur_es, cur_ev, cur_ar, proj_es, proj_ev, proj_ar, proj_dps) = if is_atk_weapon {
        let p_dps = if parsed.corrupted {
            parsed.total_dps.round() as i32
        } else {
            proj_a.max(parsed.total_dps.round() as i32)
        };
        (0, 0, 0, 0, 0, 0, p_dps)
    } else {
        (
            parsed.energy_shield,
            parsed.evasion,
            parsed.armour,
            proj_a,
            proj_b,
            proj_c,
            0,
        )
    };

    let fc = &legal_report.finishing_cost;
    let finishing_cost_div = (fc.total_div * 1000.0).round() / 1000.0;
    let finishing_cost_c = (fc.total_div * cpd * 10.0).round() / 10.0;
    let finishing_summary = if fc.total_div > 1e-4 {
        format!("{:.2}d ({:.0}c)", finishing_cost_div, finishing_cost_c)
    } else {
        "Finished".to_string()
    };

    let mods: Vec<BriefModLine> = parsed
        .mods
        .iter()
        .filter(|m| !m.text.trim().is_empty())
        .map(|m| BriefModLine {
            side: m.side.clone(),
            tier: m.tier,
            ilvl: m.ilvl,
            text: m.text.clone(),
            fractured: m.fractured,
            crafted: m.crafted,
            desecrated: m.desecrated,
        })
        .collect();

    let item_state = BriefItemState {
        name: parsed.name.clone(),
        base_type: parsed.base_type.clone(),
        slot_key: parsed.slot_key.clone(),
        rarity: parsed.rarity.clone(),
        ilvl: parsed.ilvl,
        quality: parsed.quality,
        sockets: parsed.sockets,
        prefixes: legal_report.prefixes,
        max_prefixes: max_p,
        suffixes: legal_report.suffixes,
        max_suffixes: max_s,
        flags: BriefItemFlags {
            crafted: legal_report.has_crafted,
            fractured: legal_report.has_fractured,
            desecrated: legal_report.has_desecrated,
            corrupted: legal_report.corrupted,
            crafted_mod_cap: meta.crafted_mod_cap.max(1),
        },
        current_es: cur_es,
        current_ev: cur_ev,
        current_ar: cur_ar,
        projected_es_q20_iron: proj_es,
        projected_ev_q20_iron: proj_ev,
        projected_ar_q20_iron: proj_ar,
        total_dps: parsed.total_dps,
        phys_dps: parsed.phys_dps,
        ele_dps: parsed.ele_dps,
        projected_dps_q20_iron: proj_dps,
        finishing_cost_div,
        finishing_cost_c,
        finishing_summary,
        implicits: parsed.implicits.clone(),
        runes: parsed.runes.clone(),
        mods,
    };

    let mut legal_moves: Vec<BriefLegalMove> = legal_report
        .legal_moves
        .iter()
        .map(|m| {
            let name = match m.kind.as_str() {
                "WHITTLE_P" | "WHITTLE_G" => annotate_whittle_rewhittle_note(&parsed.mods, &m.name),
                _ => m.name.clone(),
            };
            BriefLegalMove {
                kind: m.kind.clone(),
                name,
                omen: m.omen.clone(),
                outcome_summary: m.outcome_summary.clone(),
                step_cost_d: m.step_cost_d,
                step_cost_c: m.step_cost_c,
            }
        })
        .collect();
    legal_moves.sort_by(|a, b| {
        let a_stop = a.kind == "STOP";
        let b_stop = b.kind == "STOP";
        b_stop
            .cmp(&a_stop)
            .then_with(|| a.step_cost_d.total_cmp(&b.step_cost_d))
            .then_with(|| a.name.cmp(&b.name))
    });

    let local_model = load_local_factor_model_cached(&league_dir, league);
    let overrides = load_model_overrides_cached(&league_dir);
    let local_pred = local_model.predict_item_local(
        &overrides,
        &parsed.slot_key,
        &parsed.base_type,
        &item_text,
        &parsed,
        epd,
    );
    let item_title = if parsed.name.trim().is_empty() {
        parsed.base_type.clone()
    } else {
        format!("{}, {}", parsed.name.trim(), parsed.base_type.trim())
    };
    let poe2price = (local_pred.price_div.is_finite() && local_pred.price_div > 0.0).then(|| {
        local_pred.to_poe2price_estimate(
            league,
            &hash_item_text(&normalize_ctrl_alt_c_for_poe2price(&item_text)),
            &item_title,
            epd,
        )
    });

    let mut as_is_comps: Option<BriefCompSummary> = None;
    let mut comps_note: Option<String> = None;
    if !args.offline {
        let mut lc_input = live_comp_input_from_parsed(&parsed, league);
        if let Some(ref p2p) = poe2price {
            lc_input.mod_factors = p2p.as_factor_pairs();
        }
        let session = poe2_win::credential::read_poe_session();
        match fetch_live_comps_auto(
            &lc_input,
            &league_dir,
            cpd,
            epd,
            args.no_cache,
            session.as_deref(),
        ) {
            Ok(res) => {
                let listings = res
                    .listings
                    .iter()
                    .take(5)
                    .map(|l| BriefCompListing {
                        price_label: l.price_label.clone(),
                        price_div: l.price_div,
                        age_label: l.indexed_utc.clone(),
                        base_type: l.base_type.clone(),
                        ilvl: l.ilvl,
                        key_stats: l.key_stats.clone(),
                    })
                    .collect();
                as_is_comps = Some(BriefCompSummary {
                    label: "As-Is".to_string(),
                    move_tested: None,
                    query_summary: res.filter_summary,
                    total_matches: res.total_matches,
                    comp_count: res.comp_count,
                    floor_div: res.floor_div,
                    median_div: res.median_div,
                    from_cache: res.from_cache,
                    stale: false,
                    trade_url: res.trade_url,
                    listings,
                });
            }
            Err(err) => {
                comps_note = Some(format!("Live Trade2 comps unavailable: {err}"));
            }
        }
    } else {
        comps_note = Some("Offline mode (--offline): live Trade2 comps skipped.".to_string());
    }

    let recent_sales = load_recent_slot_sales(&league_dir, &parsed.slot_key, &parsed.base_type);
    let slot_lessons = load_active_slot_lessons(&league_dir, &parsed.slot_key, now);
    let playbook_hits = load_slot_playbook_hits(&league_dir, Some(data_dir), &parsed.slot_key);

    let brief = CraftBrief {
        schema_version: CRAFT_BRIEF_SCHEMA_VERSION,
        generated_at_utc: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        league: league.to_string(),
        item_hash: hash_item_text(&item_text),
        chaos_per_div: cpd,
        ex_per_div: epd,
        item: item_state,
        legal_moves,
        illegal_reasons: legal_report.illegal_reasons,
        poe2price,
        as_is_comps,
        outcome_comps: None,
        comps_note,
        recent_sales,
        slot_lessons,
        playbook_hits,
    };

    if args.json {
        serde_json::to_string_pretty(&brief).context("serialize CraftBrief as JSON")
    } else {
        Ok(brief.to_compact_prompt())
    }
}
