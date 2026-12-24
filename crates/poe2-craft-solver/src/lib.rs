//! Standalone, zero-UI, zero-OS PoE2 1.0 Crafting Expectimax + Infinite-Horizon MDP Solver
//! and Monotonic Quantile GBDT Item Value Evaluator (`poe2-craft-solver`).

#![forbid(unsafe_code)]

pub mod base_items;
pub mod gbdt;
pub mod orbs;
pub mod parser;
pub mod poe2db;
pub mod solver;
pub mod state;
pub mod train;
pub mod unveil;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

pub use base_items::{
    BaseItemSpec, BaseItemsDb, TOP_TIER_BASE_RATIO, base_items_db, base_tier_ratio_for_meta,
    extract_canonical_base, extract_canonical_base_for_class, init_base_items_from_file,
    is_top_tier_base, is_top_tier_base_name, item_class_for_meta, lookup_base, strip_base_prefixes,
};
pub use gbdt::{
    CompConfidence, FEATURE_LABELS, FEATURE_NAMES, GbdtBank, KNN_DIST_THRESHOLD, KNN_MAX_DIMS,
    KNN_MAX_SAMPLES_PER_SLOT, LocalCompDensity, MAX_SLOT_FEATURES, MAX_SLOTS, N_BASE_FEATURES,
    N_FEATURES, PriceAttr, SlotKnnIndex, base_feature_name_for_slot, feature_label_for_slot,
};
pub use parser::{
    ParsedItem, ParsedMod, RankedMove, VisualModSlot, VisualSlots, build_item_warnings,
    build_item_warnings_with_val, build_visual_plan, buyout_note_to_div, compute_belt_flask_score,
    compute_mod_minion_score, format_buyout_compact, format_target_slot_1based, parse_buyout_note,
    parse_poe2_item, resolve_slot_key, slot_id_matches_target, state_from_parsed,
};
pub use poe2db::{
    BloodmarkMod, BreachMod, DesecratedMod, EssenceMod, ModFamily, ModTier, Poe2Db, PooledTier,
    SlotFeatureSchema, SlotModDb, extract_mod_rolled_value, normalize_mod_template,
};
pub use solver::{
    Action, ActionOutcome, CAT_TAG_ATTACK, CAT_TAG_ATTR, CAT_TAG_CASTER, CAT_TAG_CHAOS,
    CAT_TAG_COLD, CAT_TAG_DEFENCES, CAT_TAG_FIRE, CAT_TAG_LIFE, CAT_TAG_LIGHTNING, CAT_TAG_MANA,
    CAT_TAG_MINION, CAT_TAG_PHYS, CAT_TAG_SPEED, CATALYST_20Q_WEIGHT_MULT, CATALYST_SPECS, DEFAULT_SOLVE_DEPTH,
    EssenceEntry, ExpectimaxOutput, IllegalMoveReason, LegalMoveInfo, LegalMovesReport, MdpSummary,
    ModPools, ParetoMove, PoolEntry, RawRankedLine, RiskRollout, SlotCapabilities, SolverPrices,
    SolverRiskConfig, UnveilPickTarget, compute_legal_moves, eval_terminal_net,
    eval_terminal_net_with_valuator, format_unveil_pick_hint, normalize_price_key,
    recommended_search_depth, run_expectimax, run_expectimax_with_valuator, run_mdp,
};
pub use state::{
    CAT_ARMOUR, CAT_JEWEL, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, CraftState, FeaturizeMode,
    FinishingCost, GREATER_IRON_RUNE_HORROR_PCT, GREATER_IRON_RUNE_PCT, GbdtValuator, ItemMeta,
    LeafValuator, ModToken, PERFECT_IRON_RUNE_HORROR_PCT, PERFECT_IRON_RUNE_PCT, RARITY_MAGIC,
    RARITY_NORMAL, RARITY_RARE, RARITY_UNIQUE, SCEPTRE_TIER_META, SCEPTRE_TIER_OFFMETA,
    SCEPTRE_TIER_RATTLING, build_feature_vec, build_feature_vec_into, build_feature_vec_with_mode,
    build_full_feature_vec, compute_finishing_cost, eval_gbdt, eval_state_quantiles,
    family_name_to_id, iron_rune_pct_per_socket, is_attack_weapon_slot, mod_dead_priority,
    mod_is_good_for_slot, projected_defences, projected_es, quality_currency_for_slot,
    sceptre_base_tier_from_name, slot_category, slot_id_to_short, slot_key_to_id, slot_key_to_short,
    slot_max_ps, slot_short_to_id,
};

pub use train::{
    HistGbdtConfig, NUM_CANONICAL_SLOTS, SlotTrainMetrics, TrainReport, TrainRow,
    slot_monotonic_cst, train_bank, train_bank_with_db, verify_bank_monotonicity,
};
pub use unveil::{
    OcrTextLine, RevealModalKind, UnveilChoiceRank, UnveilReport, detect_reveal_modal_kind,
    format_listable_price_div, format_unveil_value_div, has_unrevealed_veil,
    normalize_ocr_mod_display, parse_well_of_souls_ocr, parse_well_of_souls_ocr_positioned,
    rank_unveil_choices, rank_unveil_choices_with_valuator, strip_veiled_placeholder,
};

/// Major PoE2 1.0 Trade2 Energy Shield filter cliffs where safe over-quality (`Q21–Q22%`)
/// or `Perfect Iron Runes` unlock a higher search tier without risking `Q29 -> Q30%`.
pub const ES_CLIFFS: &[i32] = &[200, 250, 300, 350, 400, 450, 500, 1000, 1100, 1200];

/// Compute an exact `ES CLIFF TIP` warning when an uncorrupted ES armour item (`quality < 22`)
/// sits just below a major Trade2 filter cliff and bumping to `Q21–Q22%` (or `Q22% + Perfect Iron`
/// on `>= 25d` items) crosses that cliff. Never recommends pushing `Q29% -> Q30%`.
pub fn es_cliff_breakpoint_tip(
    slot_key: &str,
    root: &CraftState,
    meta: &ItemMeta,
    es_g: i32,
    sell_d: f64,
) -> Option<String> {
    if meta.corrupted || es_g <= 0 || meta.actual_quality >= 22 || meta.quality >= 22 {
        return None;
    }
    if !matches!(
        slot_key,
        "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Body Armour (INT)" | "Focus"
    ) {
        return None;
    }

    let mut meta_q21 = *meta;
    meta_q21.quality = 21;
    let es_q21_g = projected_es(root, &meta_q21, false);

    let mut meta_q22 = *meta;
    meta_q22.quality = 22;
    let es_q22_g = projected_es(root, &meta_q22, false);
    let es_q22_p = projected_es(root, &meta_q22, true);

    // 1. Safe Q21-Q22% with Greater Iron crosses a major Trade2 ES cliff
    if let Some(&cliff) = ES_CLIFFS
        .iter()
        .rev()
        .find(|&&c| es_g < c && es_q22_g >= c)
    {
        let tip = if meta.quality < 21 && es_q21_g >= cliff {
            format!(
                "ES CLIFF TIP: Quality to Q21% crosses the {cliff}+ ES Trade2 cliff ({es_g} -> {es_q21_g} ES; Q22% -> {es_q22_g} ES)."
            )
        } else {
            format!(
                "ES CLIFF TIP: Quality to Q22% crosses the {cliff}+ ES Trade2 cliff ({es_g} -> {es_q22_g} ES)."
            )
        };
        return Some(tip);
    }

    // 2. High-value item (>= 25d): Q22% + Perfect Iron crosses a major Trade2 ES cliff
    if sell_d >= 25.0
        && meta.sockets >= 1
        && es_q22_p > es_q22_g
        && let Some(&cliff) = ES_CLIFFS
            .iter()
            .rev()
            .find(|&&c| es_g < c && es_q22_p >= c)
    {
        return Some(format!(
            "ES CLIFF TIP: Quality to Q22% + {}x Perfect Iron crosses the {cliff}+ ES Trade2 cliff ({es_g} -> {es_q22_p} ES on {sell_d:.1}d item).",
            meta.sockets
        ));
    }

    None
}

/// Valuator-backed finishing optimizer (`Q21/Q22` ES cliff, `Perfect Iron Runes`, and
/// `Masterwork Rune Arbitrage`): evaluates actual `ΔV_finish = eval_q50(upgraded) - eval_q50(base) - extra_cost_d`
/// using the active [`LeafValuator`] and live [`SolverPrices`] — zero fake static claims.
#[allow(clippy::too_many_arguments)]
pub fn finishing_tips_with_valuator(
    slot_key: &str,
    root: &CraftState,
    meta: &ItemMeta,
    es_g: i32,
    es_p: i32,
    prices: &SolverPrices,
    valuator: &dyn LeafValuator,
) -> Vec<String> {
    let mut tips = Vec::new();
    if meta.corrupted || root.is_unique() {
        return tips;
    }

    let cpd = prices.effective_cpd();
    let v_base = valuator.eval_state(root, meta).1;
    let is_atk_wep = is_attack_weapon_slot(meta.slot_id);
    let cat = slot_category(meta.slot_id);
    let is_iron_armour = cat == CAT_ARMOUR
        && meta.slot_id != state::SLOT_FOCUS
        && (meta.base_es > 0 || meta.base_ev > 0 || meta.base_ar > 0);
    let eff_iron_socks = meta.sockets.saturating_sub(meta.astrids_rune_sockets);

    // 1. Safe Q21/Q22% ES cliff check — gated on valuator delta (or non-negative cliff cross
    //    when Q21/Q22 quality cost is sub-1c so coarse GBDT splits stay safe).
    if es_g > 0
        && meta.actual_quality < 22
        && meta.quality < 22
        && matches!(
            slot_key,
            "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Body Armour (INT)" | "Focus"
        )
    {
        let mut meta_q21 = *meta;
        meta_q21.quality = 21;
        let es_q21_g = projected_es(root, &meta_q21, false);
        let mut meta_q22 = *meta;
        meta_q22.quality = 22;
        let es_q22_g = projected_es(root, &meta_q22, false);
        let es_q22_p = projected_es(root, &meta_q22, true);

        let q_unit_c = quality_currency_for_slot(meta.slot_id)
            .and_then(|nm| prices.price_chaos(nm))
            .unwrap_or(0.0);
        let extra_q_steps = 22u8.saturating_sub(meta.actual_quality.max(20)) as f64;
        let q_extra_d = (extra_q_steps * q_unit_c) / cpd;
        let v_q22_g = valuator.eval_state(root, &meta_q22).1;
        let dv_q22_g = v_q22_g - v_base - q_extra_d;

        if let Some(&cliff) = ES_CLIFFS
            .iter()
            .rev()
            .find(|&&c| es_g < c && es_q22_g >= c)
        {
            if dv_q22_g > 0.0 || (q_extra_d <= 0.05 && v_q22_g >= v_base - 1e-6) {
                let gain_suffix = if dv_q22_g >= 0.05 {
                    format!(" [+{dv_q22_g:.2}d net]")
                } else {
                    String::new()
                };
                let tip = if meta.quality < 21 && es_q21_g >= cliff {
                    format!(
                        "ES CLIFF TIP: Quality to Q21% crosses the {cliff}+ ES Trade2 cliff ({es_g} -> {es_q21_g} ES; Q22% -> {es_q22_g} ES{gain_suffix})."
                    )
                } else {
                    format!(
                        "ES CLIFF TIP: Quality to Q22% crosses the {cliff}+ ES Trade2 cliff ({es_g} -> {es_q22_g} ES{gain_suffix})."
                    )
                };
                tips.push(tip);
            }
        } else if eff_iron_socks >= 1
            && es_q22_p > es_q22_g
            && let Some(&cliff) = ES_CLIFFS
                .iter()
                .rev()
                .find(|&&c| es_g < c && es_q22_p >= c)
        {
            let perf_pct = iron_rune_pct_per_socket(false, root.has_horror(), true);
            let mut meta_q22_p = meta_q22;
            meta_q22_p.actual_rune_es_inc = (eff_iron_socks as i32) * perf_pct;
            let v_q22_p = valuator.eval_state(root, &meta_q22_p).1;
            let gir_c = prices.price_chaos("Greater Iron Rune").unwrap_or(0.0);
            let pir_c = prices.price_chaos("Perfect Iron Rune").unwrap_or(0.0);
            let mw_c = prices.price_chaos("Masterwork Rune").map(|m| gir_c + m);
            let unit_perf_c = match mw_c {
                Some(mc) if pir_c > 0.0 => pir_c.min(mc),
                Some(mc) => mc,
                None => pir_c,
            };
            let extra_rune_d = ((unit_perf_c - gir_c).max(0.0) * (eff_iron_socks as f64)) / cpd;
            let dv_q22_p = v_q22_p - v_base - q_extra_d - extra_rune_d;
            if dv_q22_p > 0.05 {
                tips.push(format!(
                    "ES CLIFF TIP: Quality to Q22% + {}x Perfect Iron crosses the {cliff}+ ES Trade2 cliff ({es_g} -> {es_q22_p} ES, +{dv_q22_p:.2}d net).",
                    eff_iron_socks
                ));
            }
        }
    }

    // 2. Valuator-backed Perfect Iron Rune & Masterwork Rune Arbitrage check (no hardcoded "+15-20d!").
    let perf_pct = iron_rune_pct_per_socket(false, !is_atk_wep && root.has_horror(), true);
    let already_perf_runes = if is_atk_wep {
        meta.weapon_rune_phys_inc >= (eff_iron_socks as i32) * PERFECT_IRON_RUNE_PCT
    } else {
        meta.actual_rune_es_inc >= (eff_iron_socks as i32) * perf_pct
    };
    if (is_iron_armour || is_atk_wep) && eff_iron_socks >= 1 && !already_perf_runes {
        let mut meta_perf = *meta;
        if is_atk_wep {
            meta_perf.weapon_rune_phys_inc = (eff_iron_socks as i32) * PERFECT_IRON_RUNE_PCT;
        } else {
            meta_perf.actual_rune_es_inc = (eff_iron_socks as i32) * perf_pct;
        }
        let v_perf = valuator.eval_state(root, &meta_perf).1;
        let gir_opt = prices.price_chaos("Greater Iron Rune");
        let mwr_opt = prices.price_chaos("Masterwork Rune");
        let pir_opt = prices.price_chaos("Perfect Iron Rune");
        let gir_c = gir_opt.unwrap_or(0.0);
        let mw_unit_opt = gir_opt.zip(mwr_opt).map(|(g, m)| g + m);
        let best_perf_unit_c = match (pir_opt, mw_unit_opt) {
            (Some(p), Some(m)) => p.min(m),
            (Some(p), None) => p,
            (None, Some(m)) => m,
            (None, None) => 0.0,
        };
        let extra_perf_d = ((best_perf_unit_c - gir_c).max(0.0) * (eff_iron_socks as f64)) / cpd;
        let dv_perf = v_perf - v_base - extra_perf_d;
        const MIN_RUNE_UPGRADE_NET_DIV: f64 = 0.15;

        if dv_perf > MIN_RUNE_UPGRADE_NET_DIV && es_p > es_g {
            tips.push(format!(
                "PERFECT IRON TIP: {}x Perfect Iron raises projected ES ({es_g} -> {es_p} ES) for +{dv_perf:.2}d net EV.",
                eff_iron_socks
            ));
        }

        if let (Some(mw_c), Some(perf_c)) = (mw_unit_opt, pir_opt)
            && perf_c - mw_c >= 3.0
            && (is_atk_wep || es_p > es_g)
        {
            let mw_extra_d = ((mw_c - gir_c).max(0.0) * (eff_iron_socks as f64)) / cpd;
            let dv_mw = v_perf - v_base - mw_extra_d;
            if dv_mw > MIN_RUNE_UPGRADE_NET_DIV {
                let save_d = (perf_c - mw_c) * (eff_iron_socks as f64) / cpd;
                tips.push(format!(
                    "MASTERWORK RUNE ARBITRAGE: Socket Greater Iron Rune + Masterwork Rune ({mw_c:.1}c/ea vs {perf_c:.1}c Perfect Iron) — saves ~{save_d:.2}d on {eff_iron_socks}S (+{dv_mw:.2}d net)!"
                ));
            }
        }
    }

    tips
}

/// Default Chaos threshold below which a `STOP` verdict is labeled `Vendor for Gold`.
pub const DEFAULT_VENDOR_MIN_CHAOS: f64 = 2.0;

/// Single-item dynamic feature vector and GBDT price estimate emitted by [`CraftSolverEngine::featurize_item`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FeaturizeReport {
    pub slot: String,
    pub slot_id: u8,
    pub features: Vec<f64>,
    #[serde(default)]
    pub feature_names: Vec<String>,
    pub q30_d: f64,
    pub q50_d: f64,
}

/// Structured metadata describing a crafting move demoted because its net EV
/// fell below the user's `min_craft_net_div` profit threshold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MinCraftNetSkipped {
    pub min_net_div: f64,
    pub skipped_move: String,
    pub skipped_net_div: f64,
    /// Full human-readable note for GPUI / CLI, e.g.
    /// `"Best craft +0.15d < 1.0d min (2x Incurable Hide)"`.
    pub note: String,
    /// Compact HUD-safe subline (`<= 34` chars) for the Direct2D overlay, e.g.
    /// `"Best craft +0.15d < 1.0d min"`.
    pub hud_note: String,
}

/// Format a Divine threshold compactly (`1.0d`, `1.5d`, `0.25d`).
pub fn fmt_min_div_threshold(min_div: f64) -> String {
    if !min_div.is_finite() || min_div <= 0.0 {
        return "0.0d".to_string();
    }
    if ((min_div * 10.0) - (min_div * 10.0).round()).abs() < 1e-6 {
        format!("{min_div:.1}d")
    } else {
        format!("{min_div:.2}d")
    }
}

/// Format a signed net crafting EV in Divines (`+0.15d`, `+1.80d`, `+12.5d`).
pub fn fmt_craft_net_div(net_div: f64) -> String {
    if !net_div.is_finite() {
        return "+0.00d".to_string();
    }
    if net_div.abs() >= 10.0 {
        format!("{net_div:+.1}d")
    } else {
        format!("{net_div:+.2}d")
    }
}

/// Full crafting evaluation report returned by `CraftSolverEngine::solve_item`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SolveReport {
    pub engine: String,
    pub item: String,
    pub item_name: String,
    pub base_type: String,
    pub item_class: String,
    #[serde(default)]
    pub rarity: String,
    pub slot_key: String,
    pub slot_id: u8,
    pub ilvl: u8,
    pub quality: u8,
    pub sockets: u8,
    pub corrupted: bool,
    /// Exact non-craftable lock reason when `corrupted` is true:
    /// `"SANCTIFIED"`, `"CORRUPTED"`, `"MIRRORED"`, `"UNIDENTIFIED"`, `"UNIQUE"`, or `"UNMODIFIABLE"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
    pub slots: String,
    pub visual_slots: VisualSlots,
    pub chaos_per_div: f64,
    pub vendor_for_gold: bool,
    pub projected_es_greater: i32,
    pub projected_es_perfect: i32,
    pub total_dps: f64,
    pub phys_dps: f64,
    pub ele_dps: f64,
    pub current_value_d: f64,
    pub current_floor_q30_d: f64,
    pub current_median_q50_d: f64,
    #[serde(default)]
    pub comp_confidence: CompConfidence,
    #[serde(default)]
    pub local_k_comps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knn_median_div: Option<f64>,
    pub unk_poe2db_weights: usize,
    pub depth: u8,
    pub states_evaluated: usize,
    pub elapsed_ms: f64,
    pub warnings: Vec<String>,
    pub eval_attribution: Vec<PriceAttr>,
    pub ranked_lines: Vec<RankedMove>,
    pub mdp: Option<MdpSummary>,
    /// Hideout merchant buyout ask in Divines parsed from `Note: ~b/o ...` / `Note: ~price ...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ask_div: Option<f64>,
    /// Compact ask display label (e.g. `"5d"`, `"80c"`, `"200ex"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ask_label: Option<String>,
    /// Populated when a positive `min_craft_net_div` threshold demoted the #1 craft move
    /// (`gain_d < min_craft_net_div`) and promoted `Sell As-Is` to #1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_net_skipped: Option<MinCraftNetSkipped>,
}

impl SolveReport {
    /// Enforce a minimum net crafting profit threshold (in Divines).
    ///
    /// When `min_net_div > 0.0`, the #1 move is NOT `Sell As-Is` / `STOP` / `VENDOR`, and
    /// `top.gain_d < min_net_div`, this promotes `Sell As-Is` to `#1` while keeping the skipped
    /// craft move visible as `#2`, and populates `self.min_net_skipped`.
    /// Returns `true` if a craft move was demoted.
    pub fn apply_min_craft_net_threshold(&mut self, min_net_div: f64) -> bool {
        self.min_net_skipped = None;
        if !min_net_div.is_finite() || min_net_div <= 0.0 {
            return false;
        }
        if self.corrupted || self.lock_reason.is_some() {
            return false;
        }
        let Some(top) = self.ranked_lines.first() else {
            return false;
        };
        if top.kind.eq_ignore_ascii_case("stop")
            || top.action.eq_ignore_ascii_case("stop")
            || top.kind.eq_ignore_ascii_case("vendor")
        {
            return false;
        }
        if top.gain_d >= min_net_div - 1e-9 {
            return false;
        }

        let skipped_move = top.short_name.clone();
        let skipped_net_div = top.gain_d;
        let net_s = fmt_craft_net_div(skipped_net_div);
        let min_s = fmt_min_div_threshold(min_net_div);
        let note = format!("Best craft {net_s} < {min_s} min ({skipped_move})");
        let hud_note = format!("Best craft {net_s} < {min_s} min");

        let stop_move = if let Some(stop_idx) = self.ranked_lines.iter().position(|m| {
            m.kind.eq_ignore_ascii_case("stop") || m.action.eq_ignore_ascii_case("stop")
        }) {
            let mut m = self.ranked_lines.remove(stop_idx);
            if m.short_name.trim().is_empty() {
                m.short_name = "Sell As-Is".to_string();
            }
            m
        } else {
            RankedMove {
                action: "STOP".to_string(),
                kind: "STOP".to_string(),
                short_name: "Sell As-Is".to_string(),
                badge: "DONE".to_string(),
                cost_d: 0.0,
                ev_d: self.current_value_d,
                floor_ev_d: Some(self.current_floor_q30_d),
                gain_d: 0.0,
                exp_total_spend_d: Some(0.0),
                std_d: Some(0.0),
                target_slot_id: String::new(),
                target_mod_text: String::new(),
                target_mode: "none".to_string(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }
        };

        self.ranked_lines.insert(0, stop_move);
        self.min_net_skipped = Some(MinCraftNetSkipped {
            min_net_div,
            skipped_move,
            skipped_net_div,
            note,
            hud_note,
        });
        true
    }
}

/// High-level crafting solver engine holding GBDT weights, `poe2db` mod pools, and currency rates.
pub struct CraftSolverEngine {
    gbdt_path: Option<PathBuf>,
    gbdt_mtime: Option<SystemTime>,
    bank: Option<GbdtBank>,
    poe2db_path: Option<PathBuf>,
    poe2db_mtime: Option<SystemTime>,
    poe2db: Poe2Db,
    prices: SolverPrices,
    vendor_min_c: f64,
    pool_cache: HashMap<(String, u8), (ModPools, usize)>,
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

impl CraftSolverEngine {
    /// Load both `eval_trees_1_0.bin` (`POE2TR02`) and `poe2db_1_0.json` from disk.
    pub fn load(gbdt_path: &Path, poe2db_path: &Path) -> Result<Self, String> {
        let bank = GbdtBank::load_from_file(gbdt_path)?;
        let poe2db = Poe2Db::load_from_file(poe2db_path)?;
        Ok(Self {
            gbdt_mtime: file_mtime(gbdt_path),
            gbdt_path: Some(gbdt_path.to_path_buf()),
            bank: Some(bank),
            poe2db_mtime: file_mtime(poe2db_path),
            poe2db_path: Some(poe2db_path.to_path_buf()),
            poe2db,
            prices: SolverPrices::default(),
            vendor_min_c: DEFAULT_VENDOR_MIN_CHAOS,
            pool_cache: HashMap::new(),
        })
    }

    /// Load optional paths (gracefully falling back to piecewise eval / empty pools if missing).
    /// Call `reload_if_changed()` later to hot-load once files appear or update on disk.
    pub fn load_optional(gbdt_path: Option<&Path>, poe2db_path: Option<&Path>) -> Self {
        let (gbdt_pb, gbdt_mtime, bank) = match gbdt_path {
            Some(p) => match GbdtBank::load_from_file(p) {
                Ok(b) => (Some(p.to_path_buf()), file_mtime(p), Some(b)),
                Err(_) => (Some(p.to_path_buf()), None, None),
            },
            None => (None, None, None),
        };
        let (db_pb, db_mtime, poe2db) = match poe2db_path {
            Some(p) => match Poe2Db::load_from_file(p) {
                Ok(db) => (Some(p.to_path_buf()), file_mtime(p), db),
                Err(_) => (Some(p.to_path_buf()), None, Poe2Db::empty()),
            },
            None => (None, None, Poe2Db::empty()),
        };
        Self {
            gbdt_path: gbdt_pb,
            gbdt_mtime,
            bank,
            poe2db_path: db_pb,
            poe2db_mtime: db_mtime,
            poe2db,
            prices: SolverPrices::default(),
            vendor_min_c: DEFAULT_VENDOR_MIN_CHAOS,
            pool_cache: HashMap::new(),
        }
    }

    /// Construct directly from in-memory components (ideal for unit tests & synthetic fixtures).
    pub fn from_parts(bank: Option<GbdtBank>, poe2db: Poe2Db, prices: SolverPrices) -> Self {
        Self {
            gbdt_path: None,
            gbdt_mtime: None,
            bank,
            poe2db_path: None,
            poe2db_mtime: None,
            poe2db,
            prices,
            vendor_min_c: DEFAULT_VENDOR_MIN_CHAOS,
            pool_cache: HashMap::new(),
        }
    }

    pub fn prices(&self) -> &SolverPrices {
        &self.prices
    }

    pub fn set_prices(&mut self, prices: SolverPrices) {
        self.prices = prices;
    }

    pub fn set_currency_rates(&mut self, chaos_per_div: f64, ex_per_div: f64) {
        self.prices = SolverPrices::from_currency_rates(chaos_per_div, ex_per_div);
    }

    pub fn set_vendor_min_chaos(&mut self, min_c: f64) {
        self.vendor_min_c = min_c.max(0.0);
    }

    pub fn has_gbdt(&self) -> bool {
        self.bank.is_some()
    }

    pub fn has_poe2db(&self) -> bool {
        !self.poe2db.is_empty()
    }

    pub fn gbdt_bank(&self) -> Option<&GbdtBank> {
        self.bank.as_ref()
    }

    pub fn poe2db(&self) -> &Poe2Db {
        &self.poe2db
    }

    /// Hot-reload `eval_trees_1_0.bin` and/or `poe2db_1_0.json` if their mtime changed on disk.
    /// Returns `true` if either artifact was reloaded.
    pub fn reload_if_changed(&mut self) -> bool {
        let mut reloaded = false;
        if let Some(ref p) = self.gbdt_path {
            let cur_mt = file_mtime(p);
            if cur_mt.is_some()
                && cur_mt != self.gbdt_mtime
                && let Ok(new_bank) = GbdtBank::load_from_file(p)
            {
                self.bank = Some(new_bank);
                self.gbdt_mtime = cur_mt;
                reloaded = true;
            }
        }
        if let Some(ref p) = self.poe2db_path {
            let cur_mt = file_mtime(p);
            if cur_mt.is_some()
                && cur_mt != self.poe2db_mtime
                && let Ok(new_db) = Poe2Db::load_from_file(p)
            {
                self.poe2db = new_db;
                self.poe2db_mtime = cur_mt;
                self.pool_cache.clear();
                reloaded = true;
            }
        }
        reloaded
    }

    /// Parse a pasted PoE2 item using this engine's loaded `Poe2Db`.
    pub fn parse_item(&self, item_text: &str) -> Result<ParsedItem, String> {
        parse_poe2_item(item_text, &self.poe2db)
    }

    /// Rank candidate Well of Souls unveil choices against `base_item_text` in `<1ms`.
    pub fn rank_unveil(
        &self,
        base_item_text: &str,
        choices: &[String],
    ) -> Result<UnveilReport, String> {
        rank_unveil_choices(
            base_item_text,
            choices,
            self.bank.as_ref(),
            &self.poe2db,
            &self.prices,
        )
    }

    /// Parse a pasted PoE2 item into its canonical 28-feature vector and `(q30_d, q50_d)` GBDT estimate
    /// in either [`FeaturizeMode::Actual`] (exact observed stats) or [`FeaturizeMode::Projected`]
    /// (Q20 / 1S / Iron-Rune rollout projection on uncorrupted items).
    pub fn featurize_item(
        &self,
        item_text: &str,
        mode: FeaturizeMode,
    ) -> Result<FeaturizeReport, String> {
        let parsed = parse_poe2_item(item_text, &self.poe2db)?;
        let (root, meta) = state_from_parsed(&parsed);
        let features = build_feature_vec_with_mode(&root, &meta, mode);
        let (q30_d, q50_d) = match mode {
            FeaturizeMode::Actual => self
                .bank
                .as_ref()
                .and_then(|b| b.predict(meta.slot_id as usize, &features))
                .map(|(q30, q50)| ((q30 * 100.0).round() * 0.01, (q50 * 100.0).round() * 0.01))
                .unwrap_or((0.0, 0.0)),
            FeaturizeMode::Projected => eval_gbdt(&root, &meta, self.bank.as_ref()),
        };
        let feature_names = self
            .poe2db
            .slot_feature_schema(meta.slot_id)
            .map(|s| {
                let mut names = s.feature_names.clone();
                for (fi, nm) in names.iter_mut().enumerate().take(N_BASE_FEATURES) {
                    *nm = base_feature_name_for_slot(meta.slot_id, fi).to_string();
                }
                names
            })
            .unwrap_or_else(|| {
                (0..features.len())
                    .map(|fi| base_feature_name_for_slot(meta.slot_id, fi).to_string())
                    .collect()
            });
        Ok(FeaturizeReport {
            slot: slot_id_to_short(meta.slot_id).to_string(),
            slot_id: meta.slot_id,
            features,
            feature_names,
            q30_d,
            q50_d,
        })
    }

    /// Deterministically list EVERY legal crafting move (with Omen, exact `poe2db_1_0.json`
    /// outcome summary, live step cost, and 1-step EV / net gain) and all blocked move categories.
    pub fn list_legal_moves(&mut self, item_text: &str) -> Result<LegalMovesReport, String> {
        let parsed = parse_poe2_item(item_text, &self.poe2db)?;
        let (root, meta) = state_from_parsed(&parsed);
        let cache_key = (parsed.slot_key.clone(), meta.ilvl);
        if !self.pool_cache.contains_key(&cache_key) {
            let built = self.poe2db.build_mod_pools(&parsed.slot_key, meta.ilvl);
            self.pool_cache.insert(cache_key.clone(), built);
        }
        let (pools, _) = self.pool_cache.get(&cache_key).unwrap();
        Ok(compute_legal_moves(
            &parsed,
            &root,
            &meta,
            &self.prices,
            pools,
            self.bank.as_ref(),
        ))
    }

    /// Solve a pasted PoE2 item (`Ctrl+C` or `Ctrl+Alt+C`), returning ranked crafting lines,
    /// visual mod slots, leave-one-out price attribution, and optional infinite-horizon MDP risk rollouts.
    pub fn solve_item(
        &mut self,
        item_text: &str,
        depth: u8,
        include_mdp: bool,
    ) -> Result<SolveReport, String> {
        let parsed = parse_poe2_item(item_text, &self.poe2db)?;
        let (root, meta) = state_from_parsed(&parsed);

        let cache_key = (parsed.slot_key.clone(), meta.ilvl);
        if !self.pool_cache.contains_key(&cache_key) {
            let built = self.poe2db.build_mod_pools(&parsed.slot_key, meta.ilvl);
            self.pool_cache.insert(cache_key.clone(), built);
        }
        let (pools, unk_weights) = self.pool_cache.get(&cache_key).unwrap();
        self.solve_parsed_with_pools(parsed, root, meta, pools, *unk_weights, depth, include_mdp)
    }

    /// Solve a pasted PoE2 item using an immutable `&self` reference and a caller-owned
    /// thread-local pool cache. Enables lock-free parallel batch solving across `std::thread::scope`
    /// without cloning `GbdtBank` or `Poe2Db`.
    pub fn solve_item_with_pool_cache(
        &self,
        item_text: &str,
        depth: u8,
        include_mdp: bool,
        local_pool_cache: &mut HashMap<(String, u8), (ModPools, usize)>,
    ) -> Result<SolveReport, String> {
        self.solve_item_with_pool_cache_and_valuator(
            item_text,
            depth,
            include_mdp,
            local_pool_cache,
            None,
        )
    }

    /// Solve a pasted PoE2 item using an immutable `&self` reference, a caller-owned thread-local
    /// pool cache, and an optional custom [`LeafValuator`] (wrapped in [`SurfaceWithGbdtFallback`],
    /// matching [`Self::solve_item_with_valuator`] bit-for-bit).
    pub fn solve_item_with_pool_cache_and_valuator(
        &self,
        item_text: &str,
        depth: u8,
        include_mdp: bool,
        local_pool_cache: &mut HashMap<(String, u8), (ModPools, usize)>,
        valuator: Option<&dyn LeafValuator>,
    ) -> Result<SolveReport, String> {
        let parsed = parse_poe2_item(item_text, &self.poe2db)?;
        let (root, meta) = state_from_parsed(&parsed);

        let cache_key = (parsed.slot_key.clone(), meta.ilvl);
        if let Some((pools, unk_weights)) = self.pool_cache.get(&cache_key) {
            return self.solve_parsed_with_pools_and_valuator(
                parsed,
                root,
                meta,
                pools,
                *unk_weights,
                depth,
                include_mdp,
                valuator,
            );
        }
        let (pools, unk_weights) = local_pool_cache
            .entry(cache_key)
            .or_insert_with(|| self.poe2db.build_mod_pools(&parsed.slot_key, meta.ilvl));
        self.solve_parsed_with_pools_and_valuator(
            parsed,
            root,
            meta,
            pools,
            *unk_weights,
            depth,
            include_mdp,
            valuator,
        )
    }

    /// Solve a pasted PoE2 item using a custom pluggable [`LeafValuator`] (e.g. a warm Live Trade2
    /// Slot Surface) instead of the offline GBDT bank.
    pub fn solve_item_with_valuator(
        &mut self,
        item_text: &str,
        depth: u8,
        valuator: &dyn LeafValuator,
    ) -> Result<SolveReport, String> {
        self.solve_item_with_valuator_and_mdp(item_text, depth, valuator, false)
    }

    /// Solve a pre-parsed PoE2 item using an optional custom [`LeafValuator`], avoiding redundant
    /// `parse_poe2_item` calls on interactive `Ctrl+C` paths.
    pub fn solve_parsed_with_valuator(
        &mut self,
        parsed: ParsedItem,
        depth: u8,
        include_mdp: bool,
        valuator: Option<&dyn LeafValuator>,
    ) -> Result<SolveReport, String> {
        let (root, meta) = state_from_parsed(&parsed);

        let cache_key = (parsed.slot_key.clone(), meta.ilvl);
        if !self.pool_cache.contains_key(&cache_key) {
            let built = self.poe2db.build_mod_pools(&parsed.slot_key, meta.ilvl);
            self.pool_cache.insert(cache_key.clone(), built);
        }
        let (pools, unk_weights) = self.pool_cache.get(&cache_key).unwrap();
        self.solve_parsed_with_pools_and_valuator(
            parsed,
            root,
            meta,
            pools,
            *unk_weights,
            depth,
            include_mdp,
            valuator,
        )
    }

    /// Solve a pasted PoE2 item using a custom pluggable [`LeafValuator`] with optional MDP rollout.
    pub fn solve_item_with_valuator_and_mdp(
        &mut self,
        item_text: &str,
        depth: u8,
        valuator: &dyn LeafValuator,
        include_mdp: bool,
    ) -> Result<SolveReport, String> {
        let parsed = parse_poe2_item(item_text, &self.poe2db)?;
        self.solve_parsed_with_valuator(parsed, depth, include_mdp, Some(valuator))
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_parsed_with_pools(
        &self,
        parsed: ParsedItem,
        root: CraftState,
        meta: ItemMeta,
        pools: &ModPools,
        unk_weights: usize,
        depth: u8,
        include_mdp: bool,
    ) -> Result<SolveReport, String> {
        self.solve_parsed_with_pools_and_valuator(
            parsed,
            root,
            meta,
            pools,
            unk_weights,
            depth,
            include_mdp,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_parsed_with_pools_and_valuator(
        &self,
        parsed: ParsedItem,
        root: CraftState,
        meta: ItemMeta,
        pools: &ModPools,
        unk_weights: usize,
        depth: u8,
        include_mdp: bool,
        custom_valuator: Option<&dyn LeafValuator>,
    ) -> Result<SolveReport, String> {
        // Unified depth policy (shared by UI & CLI): caps Normal at 2, auto-bumps 3 -> 4 on full 3P/3S Rare items.
        let eff_depth = recommended_search_depth(&root, &meta, depth);
        let exp = match custom_valuator {
            Some(val) => {
                let wrapped = SurfaceWithGbdtFallback::new(val, self.bank.as_ref(), &root, &meta);
                run_expectimax_with_valuator(root, meta, &self.prices, pools, &wrapped, eff_depth)
            }
            None => run_expectimax(root, meta, &self.prices, pools, self.bank.as_ref(), eff_depth),
        };

        let mut mdp = if include_mdp {
            Some(run_mdp(
                root,
                meta,
                &self.prices,
                pools,
                self.bank.as_ref(),
                8000,
                25,
                3000,
            ))
        } else {
            None
        };
        let mut x_buf = [0.0f64; gbdt::MAX_SLOT_FEATURES];
        let x_len = build_feature_vec_into(&root, &meta, FeaturizeMode::Projected, &mut x_buf);
        let x = &x_buf[..x_len];
        let eval_attribution = self
            .bank
            .as_ref()
            .map(|b| b.explain_one(meta.slot_id as usize, x, 6))
            .unwrap_or_default();
        let comp_density = self
            .bank
            .as_ref()
            .map(|b| b.local_comp_density(meta.slot_id as usize, x))
            .unwrap_or_default();
        let live_k_comps = custom_valuator.and_then(|v| v.local_comp_count(&root, &meta));
        let eff_local_k = live_k_comps
            .map(|lk| lk.max(comp_density.local_k_comps))
            .unwrap_or(comp_density.local_k_comps);
        let eff_confidence = if let Some(lk) = live_k_comps {
            if lk >= 5 {
                CompConfidence::High
            } else if lk >= 2 {
                CompConfidence::Medium
            } else {
                comp_density.confidence
            }
        } else {
            comp_density.confidence
        };
        let suppress_vendor_ood = should_suppress_vendor_for_ood(
            &parsed,
            &root,
            &meta,
            exp.current_value_d,
            eff_local_k,
        );

        let eff_cpd = self.prices.cpd.max(1.0);
        if let Some(ref mut mdp_s) = mdp {
            for m in &mut mdp_s.ranked_lines {
                if m.kind == "STOP" && m.ev_d * eff_cpd < self.vendor_min_c {
                    if suppress_vendor_ood {
                        m.action =
                            "STOP — Check Trade2 (unmodeled T1/T2 mods; do NOT vendor blindly)"
                                .to_string();
                    } else {
                        m.action = "Vendor for Gold (<2c — no Q20/Runes)".to_string();
                    }
                }
            }
            // If even the best possible crafting move still has EV < vendor_min_c (<2c),
            // promote STOP (Vendor for Gold) to #1 — never advise burning Exalts/Omens for 0.2c!
            if mdp_s
                .ranked_lines
                .first()
                .is_some_and(|m| m.kind != "STOP" && m.ev_d * eff_cpd < self.vendor_min_c)
                && let Some(stop_pos) = mdp_s.ranked_lines.iter().position(|m| m.kind == "STOP")
            {
                let stop_m = mdp_s.ranked_lines.remove(stop_pos);
                mdp_s.ranked_lines.insert(0, stop_m);
            }
        }

        let (visual_slots, mut ranked_lines) = build_visual_plan(
            &parsed,
            &meta,
            &exp.ranked_lines,
            self.prices.cpd,
            self.vendor_min_c,
        );
        if suppress_vendor_ood {
            for m in &mut ranked_lines {
                if m.kind == "STOP" && m.target_mode == "vendor" {
                    m.short_name = "Check Trade2".to_string();
                    m.badge = "OOD".to_string();
                    m.target_mode = "none".to_string();
                    m.action =
                        "STOP — Check Trade2 (unmodeled T1/T2 mods; do NOT vendor blindly)"
                            .to_string();
                    m.target_mod_text =
                        "Unmodeled T1/T2 mods — Check Trade2 before vendoring".to_string();
                }
            }
        }
        if ranked_lines
            .first()
            .is_some_and(|m| m.kind != "STOP" && m.ev_d * eff_cpd < self.vendor_min_c)
            && let Some(stop_pos) = ranked_lines.iter().position(|m| m.kind == "STOP")
        {
            let stop_m = ranked_lines.remove(stop_pos);
            ranked_lines.insert(0, stop_m);
        }
        let vendor_for_gold = !suppress_vendor_ood
            && ranked_lines
                .first()
                .is_some_and(|m| m.target_mode == "vendor");

        let (es_g, es_p) = if is_attack_weapon_slot(meta.slot_id) {
            (0, 0)
        } else {
            (
                projected_es(&root, &meta, false),
                projected_es(&root, &meta, true),
            )
        };
        let mut warnings = parsed.warnings.clone();
        if suppress_vendor_ood {
            warnings.push("Unmodeled T1/T2 mods — Check Trade2 before vendoring".to_string());
        }
        warnings.extend(build_item_warnings_with_val(
            &parsed.slot_key,
            &root,
            &meta,
            es_g,
            es_p,
            &self.prices,
            unk_weights,
            0.0,
        ));
        match custom_valuator {
            Some(val) => {
                let fv = SurfaceWithGbdtFallback::new(val, self.bank.as_ref(), &root, &meta);
                warnings.extend(finishing_tips_with_valuator(
                    &parsed.slot_key,
                    &root,
                    &meta,
                    es_g,
                    es_p,
                    &self.prices,
                    &fv,
                ));
            }
            None => {
                let gv = GbdtValuator(self.bank.as_ref());
                warnings.extend(finishing_tips_with_valuator(
                    &parsed.slot_key,
                    &root,
                    &meta,
                    es_g,
                    es_p,
                    &self.prices,
                    &gv,
                ));
            }
        }

        let (p_cnt, s_cnt) = root.count_ps();
        let (open_p, open_s) = root.open_ps_for(&meta);
        let (max_p, max_s) = meta.max_ps();
        let item_title = if parsed.name.is_empty() {
            format!(
                "{} (i{} | Q{}% | S={})",
                parsed.base_type, parsed.ilvl, meta.quality, meta.sockets
            )
        } else {
            format!(
                "{} ({} i{} | Q{}% | S={})",
                parsed.name, parsed.base_type, parsed.ilvl, meta.quality, meta.sockets
            )
        };

        let (listed_ask_div, listed_ask_label) = match parsed.note_buyout.as_ref() {
            Some((amt, cur)) => {
                if let Some(ask_d) =
                    buyout_note_to_div(*amt, cur, self.prices.cpd, self.prices.ex_per_div)
                {
                    (Some(ask_d), Some(format_buyout_compact(*amt, cur, ask_d)))
                } else {
                    (None, None)
                }
            }
            None => (None, None),
        };

        Ok(SolveReport {
            engine: exp.engine,
            item: item_title,
            item_name: parsed.name,
            base_type: parsed.base_type,
            item_class: parsed.item_class,
            rarity: parsed.rarity,
            slot_key: parsed.slot_key,
            slot_id: meta.slot_id,
            ilvl: meta.ilvl,
            quality: meta.actual_quality,
            sockets: meta.sockets,
            corrupted: meta.corrupted,
            lock_reason: parsed.lock_reason,
            slots: format!("P={p_cnt}/{max_p} (open={open_p}) | S={s_cnt}/{max_s} (open={open_s})"),
            visual_slots,
            chaos_per_div: (self.prices.cpd * 100.0).round() * 0.01,
            vendor_for_gold,
            projected_es_greater: es_g,
            projected_es_perfect: es_p,
            total_dps: parsed.total_dps,
            phys_dps: parsed.phys_dps,
            ele_dps: parsed.ele_dps,
            current_value_d: exp.current_value_d,
            current_floor_q30_d: exp.current_floor_q30_d,
            current_median_q50_d: exp.current_median_q50_d,
            comp_confidence: eff_confidence,
            local_k_comps: eff_local_k,
            knn_median_div: comp_density.knn_median_div,
            unk_poe2db_weights: unk_weights,
            depth: eff_depth,
            states_evaluated: exp.states_evaluated,
            elapsed_ms: exp.elapsed_ms,
            warnings,
            eval_attribution,
            ranked_lines,
            mdp,
            listed_ask_div,
            listed_ask_label,
            min_net_skipped: None,
        })
    }
}

/// True if a mod text is a universally-dead junk roll that should never trigger the OOD vendor guard
/// even when it rolls Tier 1–2 (e.g. T1 Light Radius, T1 Thorns, T1 Reduced Attribute Requirements).
fn is_universally_dead_junk_mod(low: &str) -> bool {
    const DEAD_NEEDLES: &[&str] = &[
        "light radius",
        "attribute requirements",
        "thorns",
        "life regeneration",
        "stun threshold",
        "stun recovery",
        "life per enemy killed",
        "mana per enemy killed",
        "life per enemy hit",
        "mana per enemy hit",
        "accuracy rating",
        "reduced chill duration",
        "reduced shock duration",
        "reduced ignite duration",
        "reduced freeze duration",
        "ailment duration",
        "reduced slowing potency",
    ];
    DEAD_NEEDLES.iter().any(|n| low.contains(n))
}

/// Detect when a Rare item carries multiple high-tier (`T1–T2`) non-junk modifiers that are
/// unrepresented in the current valuation surface / GBDT neighborhood (OOD), so the engine
/// NEVER blindly recommends `"Vendor for Gold — 0.0c"`.
fn should_suppress_vendor_for_ood(
    parsed: &ParsedItem,
    root: &CraftState,
    meta: &ItemMeta,
    current_value_d: f64,
    local_k_comps: u32,
) -> bool {
    if !root.is_rare() || current_value_d >= 0.15 {
        return false;
    }
    let mut extra_fams: HashMap<String, u8> = HashMap::new();
    let mut total_nonjunk_t12 = 0usize;
    let mut unmodeled_t12 = 0usize;
    let mut unmodeled_t1 = 0usize;

    for m in parsed.mods.iter().take(6) {
        let is_high_tier = m.tier == 1 || m.tier == 2 || m.crafted || m.desecrated;
        if !is_high_tier {
            continue;
        }
        let low = m.text.to_ascii_lowercase();
        if is_universally_dead_junk_mod(&low) {
            continue;
        }
        total_nonjunk_t12 += 1;
        let tok = parser::parsed_mod_to_token(m, &parsed.slot_key, &mut extra_fams);
        let unmodeled_fam = matches!(tok.fam, state::FAM_DEAD_P | state::FAM_DEAD_S)
            || tok.fam >= 61
            || !tok.is_good_for_slot(meta.slot_id);
        if unmodeled_fam {
            unmodeled_t12 += 1;
            if m.tier == 1 || m.crafted || m.desecrated {
                unmodeled_t1 += 1;
            }
        }
    }

    unmodeled_t12 >= 2
        || (unmodeled_t1 >= 1 && total_nonjunk_t12 >= 3)
        || (local_k_comps == 0 && total_nonjunk_t12 >= 3)
}

#[inline]
fn has_submax_skill_mod(st: &CraftState, meta: &ItemMeta) -> bool {
    let mut max_m = 0u8;
    let mut max_sp = 0u8;
    let mut max_me = 0u8;
    let mut max_pr = 0u8;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let v = state::mod_val(m) as u8;
        match state::mod_fam(m) {
            state::FAM_MINION => max_m = max_m.max(v),
            state::FAM_SPELL_LVL => max_sp = max_sp.max(v),
            state::FAM_MELEE_LVL => max_me = max_me.max(v),
            state::FAM_PROJ_LVL => max_pr = max_pr.max(v),
            _ => {}
        }
    }
    match meta.slot_id {
        state::SLOT_HELMET => max_m == 1,
        state::SLOT_AMULET => matches!(max_m.max(max_sp).max(max_me).max(max_pr), 1 | 2),
        state::SLOT_CROSSBOW | state::SLOT_BOW => matches!(max_pr, 1..=4),
        state::SLOT_SWORD | state::SLOT_MACE | state::SLOT_QUARTERSTAFF => {
            matches!(max_me, 1..=3)
        }
        state::SLOT_SCEPTRE => matches!(max_m, 1..=2),
        state::SLOT_WAND => matches!(max_sp, 1..=3),
        _ => false,
    }
}

/// Wraps a primary [`LeafValuator`] (e.g. a Live Trade2 Slot Surface) with a continuous fallback
/// to the offline GBDT bank so stepping across an observed surface boundary never produces a
/// discontinuous phantom jump to an uncalibrated raw GBDT price (in EITHER direction!).
pub(crate) struct SurfaceWithGbdtFallback<'a> {
    primary: &'a dyn LeafValuator,
    fallback: Option<&'a GbdtBank>,
    root_scale: f64,
    apply_to_all_fallbacks: bool,
    lock_to_fallback: bool,
}

impl<'a> SurfaceWithGbdtFallback<'a> {
    pub(crate) fn new(
        primary: &'a dyn LeafValuator,
        fallback: Option<&'a GbdtBank>,
        root: &CraftState,
        meta: &ItemMeta,
    ) -> Self {
        let mut root_scale = 1.0f64;
        let mut apply_to_all_fallbacks = false;
        let mut lock_to_fallback = false;
        if !root.is_normal() && !root.is_magic() {
            // Bidirectional cross-engine consistency:
            // - When root IS inside the Live Surface (`Some((_, s0_fair))`), anchor ALL OOD rollout
            //   leaves continuously onto Live Surface's price scale with bounded bidirectional ratio
            //   `(s0_fair / g0_fair).clamp(0.005, 3.0)` (preventing both upward AND downward cliffs!).
            // - When root itself is OOD (`None`), stay locked to consistent GBDT across ALL rollouts
            //   (`lock_to_fallback = true`) so child states never jump discontinuously into `primary`.
            if let Some((_, s0_fair)) = primary.eval_state_checked(root, meta) {
                let (_, g0_fair) = eval_gbdt(root, meta, fallback);
                if g0_fair > 0.05 {
                    root_scale = (s0_fair.max(0.01) / g0_fair).clamp(0.005, 3.0);
                    apply_to_all_fallbacks = true;
                }
            } else if fallback.is_some() {
                lock_to_fallback = true;
                if has_submax_skill_mod(root, meta) {
                    let mut kept = [0u64; 12];
                    let mut n_kept = 0usize;
                    for i in 0..(root.len as usize) {
                        let m = root.mods[i];
                        if !matches!(
                            state::mod_fam(m),
                            state::FAM_MINION
                                | state::FAM_SPELL_LVL
                                | state::FAM_MELEE_LVL
                                | state::FAM_PROJ_LVL
                        ) {
                            kept[n_kept] = m;
                            n_kept += 1;
                        }
                    }
                    let st0 = CraftState::from_slice(&kept[..n_kept]).with_rarity(root.rarity);
                    if let Some((_, s0_fair)) = primary.eval_state_checked(&st0, meta) {
                        let (_, g0_fair) = eval_gbdt(&st0, meta, fallback);
                        if g0_fair > 0.05 && s0_fair < g0_fair {
                            root_scale = (s0_fair.max(0.01) / g0_fair).clamp(0.05, 1.0);
                        }
                    }
                }
            }
        }
        Self {
            primary,
            fallback,
            root_scale,
            apply_to_all_fallbacks,
            lock_to_fallback,
        }
    }

    #[inline]
    fn scale_fallback(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        g30: f64,
        g50: f64,
    ) -> (f64, f64) {
        if (self.root_scale - 1.0).abs() > 1e-6
            && !st.is_normal()
            && !st.is_magic()
            && (self.apply_to_all_fallbacks || has_submax_skill_mod(st, meta))
        {
            let s = self.root_scale;
            (
                ((g30 * s) * 100.0).round() * 0.01,
                ((g50 * s) * 100.0).round() * 0.01,
            )
        } else {
            (g30, g50)
        }
    }
}

impl LeafValuator for SurfaceWithGbdtFallback<'_> {
    #[inline]
    fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        if self.lock_to_fallback {
            let (g30, g50) = eval_gbdt(st, meta, self.fallback);
            return self.scale_fallback(st, meta, g30, g50);
        }
        self.primary.eval_state_checked(st, meta).unwrap_or_else(|| {
            let (g30, g50) = eval_gbdt(st, meta, self.fallback);
            self.scale_fallback(st, meta, g30, g50)
        })
    }

    #[inline]
    fn eval_state_with_features(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        x: &[f64; gbdt::MAX_SLOT_FEATURES],
        len: usize,
    ) -> (f64, f64) {
        if self.lock_to_fallback {
            let (g30, g50) = state::GbdtValuator(self.fallback)
                .eval_state_with_features(st, meta, x, len);
            return self.scale_fallback(st, meta, g30, g50);
        }
        self.primary.eval_state_checked(st, meta).unwrap_or_else(|| {
            let (g30, g50) = state::GbdtValuator(self.fallback)
                .eval_state_with_features(st, meta, x, len);
            self.scale_fallback(st, meta, g30, g50)
        })
    }

    #[inline]
    fn eval_q50_with_features(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        x: &[f64; gbdt::MAX_SLOT_FEATURES],
        len: usize,
    ) -> f64 {
        if self.lock_to_fallback {
            let g50 = state::GbdtValuator(self.fallback)
                .eval_q50_with_features(st, meta, x, len);
            return self.scale_fallback(st, meta, g50, g50).1;
        }
        self.primary
            .eval_state_checked(st, meta)
            .map(|(_, q50)| q50)
            .unwrap_or_else(|| {
                let g50 = state::GbdtValuator(self.fallback)
                    .eval_q50_with_features(st, meta, x, len);
                self.scale_fallback(st, meta, g50, g50).1
            })
    }

    #[inline]
    fn eval_state_checked(&self, st: &CraftState, meta: &ItemMeta) -> Option<(f64, f64)> {
        Some(self.eval_state(st, meta))
    }

    #[inline]
    fn base_floor_d(&self, st: &CraftState, meta: &ItemMeta) -> f64 {
        self.primary.base_floor_d(st, meta)
    }

    #[inline]
    fn uses_flags_in_eval(&self) -> bool {
        self.primary.uses_flags_in_eval()
    }

    fn label(&self) -> &str {
        self.primary.label()
    }
}

#[cfg(test)]
mod fallback_handoff_tests {
    use super::*;

    struct BoundaryRingSurface {
        in_surface_val: (f64, f64),
        max_mods_in_surface: u8,
    }

    impl LeafValuator for BoundaryRingSurface {
        fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
            self.eval_state_checked(st, meta).unwrap_or((0.0, 0.0))
        }

        fn eval_state_checked(&self, st: &CraftState, _meta: &ItemMeta) -> Option<(f64, f64)> {
            if st.len <= self.max_mods_in_surface {
                Some(self.in_surface_val)
            } else {
                None
            }
        }
    }

    #[test]
    fn continuous_surface_handoff_eliminates_trash_cliff_and_preserves_endgame_scaling() {
        let meta = ItemMeta {
            slot_id: state::SLOT_RING,
            ilvl: 82,
            ..ItemMeta::default()
        };
        // Craft a Rare Ring with 3 good mods (root) and a 4-mod child that steps outside surface
        let root_mods = [
            state::pack_mod(0, state::FAM_GOOD_LIFE, 1, 82, 70, 0),
            state::pack_mod(1, state::FAM_GOOD_RES_T1, 1, 82, 45, 0),
            state::pack_mod(1, state::FAM_GOOD_CHAOS_RES, 1, 82, 25, 0),
        ];
        let child_mods = [
            root_mods[0],
            root_mods[1],
            root_mods[2],
            state::pack_mod(1, state::FAM_GOOD_RES_T1, 1, 82, 45, 0),
        ];
        let root = CraftState::from_slice(&root_mods).with_rarity(RARITY_RARE);
        let child = CraftState::from_slice(&child_mods).with_rarity(RARITY_RARE);

        // Build a synthetic Ring GBDT that predicts ~6.60d on root and ~7.10d on 4-mod child
        let x_root = build_feature_vec(&root, &meta);
        let x_child = build_feature_vec(&child, &meta);
        let split_feat = (0..x_root.len())
            .find(|&i| (x_child[i] - x_root[i]).abs() > 1e-6)
            .expect("root and child features must differ");
        let thr = 0.5 * (x_root[split_feat] + x_child[split_feat]);
        let nodes = vec![
            gbdt::TreeNode {
                val_or_thr: thr,
                left: 1,
                right: 2,
                is_leaf: 0,
                feat: split_feat as u16,
            },
            gbdt::TreeNode {
                val_or_thr: 0.0,
                left: 0,
                right: 0,
                is_leaf: 1,
                feat: 0,
            },
            gbdt::TreeNode {
                val_or_thr: 0.08,
                left: 0,
                right: 0,
                is_leaf: 1,
                feat: 0,
            },
        ];
        let single = gbdt::SingleGbdt {
            baseline: 2.02, // exp(2.02) - 1 ≈ 6.54d
            tree_offsets: vec![0],
            compact_nodes: gbdt::SingleGbdt::build_compact_nodes(&nodes),
            nodes,
        };
        let mut slots = vec![None; MAX_SLOTS];
        slots[state::SLOT_RING as usize] = Some(gbdt::SlotGbdt {
            n_features: N_BASE_FEATURES,
            feature_names: Vec::new(),
            q25: single.clone(),
            q50: single,
            knn: None,
        });
        let bank = GbdtBank {
            slots,
            n_features: N_BASE_FEATURES,
        };

        let (_, g_root) = eval_gbdt(&root, &meta, Some(&bank));
        let (_, g_child) = eval_gbdt(&child, &meta, Some(&bank));
        assert!(g_root > 5.0, "synthetic GBDT root should be > 5.0d, got {g_root}");
        assert!(g_child > g_root, "child GBDT ({g_child}) should exceed root ({g_root})");

        // Case 1: Trash Ring on-surface (0.00d) stepping 1 mod outside surface must NOT jump to raw 6.60d GBDT
        let trash_surface = BoundaryRingSurface {
            in_surface_val: (0.0, 0.0),
            max_mods_in_surface: 3,
        };
        let wrapped_trash = SurfaceWithGbdtFallback::new(&trash_surface, Some(&bank), &root, &meta);
        assert!(wrapped_trash.apply_to_all_fallbacks);
        assert!((wrapped_trash.root_scale - 0.005).abs() < 1e-6);
        let (_, v_root_trash) = wrapped_trash.eval_state(&root, &meta);
        let (_, v_child_trash) = wrapped_trash.eval_state(&child, &meta);
        assert_eq!(v_root_trash, 0.0);
        assert!(
            v_child_trash < 0.10,
            "crossing surface boundary from 0.00d root must stay continuous (<0.10d), got {v_child_trash} vs raw {g_child}"
        );

        // Case 2: On-surface Ring priced close to GBDT (`s0 ≈ g0`) preserves genuine endgame scaling
        let fair_surface = BoundaryRingSurface {
            in_surface_val: (g_root * 0.85, g_root * 0.90),
            max_mods_in_surface: 3,
        };
        let wrapped_fair = SurfaceWithGbdtFallback::new(&fair_surface, Some(&bank), &root, &meta);
        let (_, v_child_fair) = wrapped_fair.eval_state(&child, &meta);
        assert!(
            v_child_fair >= g_child * 0.80,
            "when s0 ≈ g0, endgame fallback scaling must be preserved: got {v_child_fair} vs raw {g_child}"
        );

        // Case 3: Bidirectional upward anchor (`s0 > g0`, e.g. 2.5x GBDT) scales OOD child up smoothly (clamped <= 3.0)
        let rich_surface = BoundaryRingSurface {
            in_surface_val: (g_root * 2.2, g_root * 2.5),
            max_mods_in_surface: 3,
        };
        let wrapped_rich = SurfaceWithGbdtFallback::new(&rich_surface, Some(&bank), &root, &meta);
        assert!((wrapped_rich.root_scale - 2.5).abs() < 0.05);
        let (_, v_child_rich) = wrapped_rich.eval_state(&child, &meta);
        assert!(
            v_child_rich > g_child * 2.0,
            "rich on-surface root stepping OOD must anchor upward instead of cliffing to raw GBDT: got {v_child_rich} vs raw {g_child}"
        );

        // Case 4: Root already OOD (`None` at root) locks ALL rollouts to consistent GBDT (`lock_to_fallback = true`)
        let ood_surface = BoundaryRingSurface {
            in_surface_val: (99.0, 99.0),
            max_mods_in_surface: 1,
        };
        let wrapped_ood = SurfaceWithGbdtFallback::new(&ood_surface, Some(&bank), &root, &meta);
        assert_eq!(wrapped_ood.root_scale, 1.0);
        assert!(wrapped_ood.lock_to_fallback);
        assert_eq!(wrapped_ood.eval_state(&child, &meta).1, g_child);
        // Even stepping INTO a 1-mod state that `ood_surface` would cover at 99.0d stays locked to GBDT!
        let one_mod = CraftState::from_slice(&[state::pack_mod(1, state::FAM_GOOD_RES_T1, 1, 80, 42, 0)]);
        let (_, g_one) = eval_gbdt(&one_mod, &meta, Some(&bank));
        assert_eq!(
            wrapped_ood.eval_state(&one_mod, &meta).1,
            g_one,
            "OOD root must never jump discontinuously into primary surface on a child state"
        );
    }

    #[test]
    fn min_craft_net_threshold_demotes_low_ev_and_preserves_high_ev() {
        let mk_report = |gain_d: f64, move_name: &str| SolveReport {
            engine: "Live Trade2 Surface".into(),
            item: "Dread Stride (i66)".into(),
            item_name: "Dread Stride".into(),
            base_type: "Sekhema Sandals".into(),
            item_class: "Boots".into(),
            rarity: "Rare".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: state::SLOT_BOOTS,
            ilvl: 66,
            quality: 20,
            sockets: 2,
            corrupted: false,
            lock_reason: None,
            slots: "P=3/3 | S=2/3".into(),
            visual_slots: VisualSlots {
                prefixes: Vec::new(),
                suffixes: Vec::new(),
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 22.5,
            vendor_for_gold: false,
            projected_es_greater: 180,
            projected_es_perfect: 190,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 2.0,
            current_floor_q30_d: 1.6,
            current_median_q50_d: 2.0,
            comp_confidence: CompConfidence::High,
            local_k_comps: 10,
            knn_median_div: Some(2.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 50,
            elapsed_ms: 5.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![
                RankedMove {
                    action: format!("{move_name} (P2 + P3)"),
                    kind: "HIDE_2X_P".into(),
                    short_name: move_name.into(),
                    badge: "VEIL".into(),
                    cost_d: 0.70,
                    ev_d: 2.0 + gain_d,
                    floor_ev_d: Some(1.7),
                    gain_d,
                    exp_total_spend_d: Some(0.70),
                    std_d: Some(0.5),
                    target_slot_id: "P1+P2".into(),
                    target_mod_text: "Low mod".into(),
                    target_mode: "remove".into(),
                    next_step_short: "Reveal".into(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
                RankedMove {
                    action: "STOP".into(),
                    kind: "STOP".into(),
                    short_name: "Sell As-Is".into(),
                    badge: "DONE".into(),
                    cost_d: 0.0,
                    ev_d: 2.0,
                    floor_ev_d: Some(1.6),
                    gain_d: 0.0,
                    exp_total_spend_d: Some(0.0),
                    std_d: Some(0.0),
                    target_slot_id: String::new(),
                    target_mod_text: String::new(),
                    target_mode: "none".into(),
                    next_step_short: String::new(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
            ],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };

        // 1. min = 0.0 -> +0.15d stays #1
        let mut r_off = mk_report(0.15, "2x Incurable Hide");
        assert!(!r_off.apply_min_craft_net_threshold(0.0));
        assert_eq!(r_off.ranked_lines[0].short_name, "2x Incurable Hide");
        assert!(r_off.min_net_skipped.is_none());

        // 2. min = 1.0 -> +0.15d demoted to #2, Sell As-Is promoted to #1 with crisp note
        let mut r_low = mk_report(0.15, "2x Incurable Hide");
        assert!(r_low.apply_min_craft_net_threshold(1.0));
        assert_eq!(r_low.ranked_lines[0].kind, "STOP");
        assert_eq!(r_low.ranked_lines[0].short_name, "Sell As-Is");
        assert_eq!(r_low.ranked_lines[1].short_name, "2x Incurable Hide");
        assert!((r_low.ranked_lines[1].gain_d - 0.15).abs() < 1e-9);
        let skip = r_low.min_net_skipped.as_ref().expect("skip metadata");
        assert_eq!(skip.note, "Best craft +0.15d < 1.0d min (2x Incurable Hide)");
        assert_eq!(skip.hud_note, "Best craft +0.15d < 1.0d min");

        // 3. min = 1.0 -> +5.0d stays #1 untouched
        let mut r_hi = mk_report(5.0, "2x Incurable Hide");
        assert!(!r_hi.apply_min_craft_net_threshold(1.0));
        assert_eq!(r_hi.ranked_lines[0].short_name, "2x Incurable Hide");
        assert!(r_hi.min_net_skipped.is_none());
    }
}
