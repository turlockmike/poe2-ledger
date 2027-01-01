//! `poe2-merchant`: Shared, UI-agnostic Merchant Reprice Sheet, Craft Playbook,
//! atomic `done_ids` persistence, grid geometry, and league data path resolution.
//!
//! Designed so the GPUI desktop app, CLI, and Direct2D in-game HUD overlay all share
//! a single source of truth with zero UI/OS/CV dependencies.

#![forbid(unsafe_code)]

pub mod ange;
pub mod base_scanner;
pub mod brief;
pub mod craft_advisor;
pub mod craft_stash;
pub mod gbdt;
pub mod history;
pub mod live_comps;
pub mod local_model;
pub mod normal_bases;
pub mod outcomes;
pub mod paths;
pub mod playbook;
pub mod poe2price;
pub mod rate_limit;
pub mod recipes;
pub mod sheet;
pub mod trades;
pub mod unique_rolls;
pub mod v3_pricer;

pub use ange::{
    ANGE_SALES_CACHE_TTL_SECS, ANGE_SALES_SCHEMA_VERSION, AngeError, AngeSale, AngeSalesCache,
    AngeSalesSnapshot, AngeSalesSummary, DEFAULT_ANGE_POLL_COOLDOWN,
    ange_history_cooldown_remaining_secs, fetch_ange_sales,
    fetch_ange_sales_with_options, infer_slot_label, is_ange_cache_fresh, load_ange_sales_cache,
    merge_ange_sales_cache, parse_ange_history_json, save_ange_sales_cache_atomic,
    summarize_ange_sales, verify_and_cache_ange_session,
};
pub use base_scanner::{
    BASE_CRAFT_SCAN_SCHEMA_VERSION, BaseCraftEvaluation, BaseCraftScanCache, BaseListFilter,
    BaseOutcomePreview, BaseScanKey, BaseScanOptions, BaseScanRunResult, BaseSortOrder,
    DEFAULT_BASE_SCAN_LIMIT, DEFAULT_BASE_SCAN_MIN_ILVL, DEFAULT_BASE_SCAN_MIN_LISTED,
    base_entry_key, build_normal_base_trade2_query, build_normal_base_trade2_url,
    evaluate_single_normal_base, filter_and_sort_base_evaluations,
    load_base_craft_scan_cached_arc, scan_normal_bases, synthesize_normal_base_text,
};
pub use brief::{
    BriefCompListing, BriefCompSummary, BriefItemFlags, BriefItemState, BriefLegalMove,
    BriefModLine, BriefPlaybookHit, BriefRecentSale, CRAFT_BRIEF_SCHEMA_VERSION, CraftBrief,
    CraftBriefOptions, CraftLesson, annotate_whittle_rewhittle_note, build_craft_brief,
    live_comp_input_from_parsed, load_active_slot_lessons, load_recent_slot_sales,
    load_slot_playbook_hits, slot_matches,
};

pub use craft_advisor::{
    AdvisorMove, BREACH_MAX_QUALITY_MOD_TEXT, BellmanContext, BranchContinuation, CandidateMove,
    CandidateOutcome, CollectedOutcomes, CraftAdvisorReport, CraftAdvisorRequest,
    DEFAULT_BELLMAN_DEPTH, DEFAULT_MIN_CONFIDENCE, HORROR_MOD_TEXT,
    LowConfidenceResolutionRequest, MAX_ADVISOR_UNIQUE_OUTCOMES, MoveGenMode, OutcomeAlgebra,
    OutcomeDetail, V3UnveilContext, V3UnveilOption, V3UnveilReport,
    add_horror_and_project_runes, advise_item_v3, advise_item_v3_with_evaluator,
    advise_item_v3_with_evaluator_depth, advise_item_v3_with_preview, collect_unique_outcome_texts,
    compute_branch_continuations, enqueue_low_confidence_resolution, evaluate_candidates,
    evaluate_candidates_with_evaluator, evaluate_well_unveil_v3,
    evaluate_well_unveil_v3_with_evaluator, generate_candidate_moves,
    generate_candidate_moves_with_mode, lookup_mod_factor, remove_mod_and_add,
    replace_ele_res_with_chaos_res, score_candidates_with_batch_prices,
    score_candidates_with_continuation_and_policy, set_catalyst_quality,
};

pub use craft_stash::{
    CRAFT_STASH_SCHEMA_VERSION, CraftStashCache, CraftStashConfig, CraftStashItem,
    CraftStashLoadStatus, CraftStashSheet, CraftStashSweepFilter, CraftStashTabMeta,
    CraftTabSummary, CraftVerdict, DEFAULT_CRAFT_STASH_CPD, OrbBucket, is_corrupted_item_text,
    is_corrupted_item_text_with_db, mark_craft_stash_batch_done_atomic, short_tag_for_move,
    toggle_craft_stash_done_atomic,
};

pub use history::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftHistoryAlt, CraftHistoryRecord, append_history_record,
    hash_item_text, is_craftable_clipboard_item, non_craftable_reason, read_history_tail,
};
pub use recipes::{
    CraftRecipeCatalog, CraftRecipeMat, CraftRecipeSpec, RECIPES_EVAL_CACHE_FILENAME,
    RECIPES_EVAL_CACHE_TTL_SECS, RECIPES_SCHEMA_VERSION, RecipeEvalSheet, RecipeLiveEval,
    build_trade2_search_url, evaluate_recipe_live, evaluate_recipe_offline_math,
    evaluate_recipe_offline_math_for_league, load_recipe_catalog, recipes_eval_cache_path,
    validate_recipe_catalog,
};
pub use live_comps::{
    BuiltLiveCompQuery, CHASE_IMPLICIT_BASES, IngestedLiveCompRecord, LIVE_COMPS_CACHE_TTL_SECS,
    LIVE_COMPS_SCHEMA_VERSION, LiveCompListing, LiveCompQueryInput, LiveCompSummary,
    LiveCompsCacheFile, LiveCompsResult, MAX_UNAUTH_STAT_FILTERS, PriceReliability,
    Trade2RateLimitState, Trade2StatCatalog, Trade2StatCategory, VALID_TRADE2_CATEGORIES,
    append_ingested_live_comps, build_live_comp_query_with_model, build_live_comp_search_query,
    build_magic_base_search_query, build_relaxed_live_comp_search_query,
    build_unique_high_roll_query, compute_price_reliability, extract_listing_key_stats,
    extract_listing_parsed_fields, fetch_live_comps, fetch_live_comps_auto,
    fetch_live_comps_auto_with_model, fetch_unique_high_roll_comps, is_chase_implicit_base,
    load_trade2_rate_limit, lookup_cached_live_comps, lookup_cached_unique_high_roll_comps,
    lookup_stale_cached_live_comps, normalize_trade2_stat_text, prune_conflicting_stat_filters,
    query_hash_hex, resolve_trade2_stat_id, resolve_trade2_stat_id_with_catalog,
    save_cached_live_comps_atomic, save_trade2_rate_limit, slot_key_to_trade2_category,
    split_mod_clauses, strip_poe2_markup, trade2_stat_catalog, unique_high_roll_query_hash,
};
pub use rate_limit::{
    FETCH_MIN_PACE_MS, GLOBAL_PENALTY_CAP_SECS, GLOBAL_PENALTY_TRIGGER_SECS,
    INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS, LONG_COOLDOWN_THRESHOLD_SECS, MAX_RETRYABLE_429_SECS,
    ObservedRateLimitTier, RATE_LIMIT_LOCK_STALE_SECS, RETRY_AFTER_SAFETY_MARGIN_SECS,
    SEARCH_LONG_MAX_HITS, SEARCH_LONG_WINDOW_MS, SEARCH_MID_MAX_HITS, SEARCH_MID_WINDOW_MS,
    SEARCH_MIN_PACE_MS, SEARCH_SHORT_MAX_HITS, SEARCH_SHORT_WINDOW_MS, Trade2RateLimitLock,
    WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS, format_cooldown_duration, global_penalty_path,
    parse_observed_rate_limit_tiers, parse_rate_limit_header_pairs, parse_rate_limit_headers,
    plan_search_slot_at, rate_limit_lock_path, record_pace, record_response_headers,
    remaining_cooldown_secs, wait_for_fetch_rate_limit_with_max,
    wait_for_fetch_rate_limit_with_options, wait_for_rate_limit, wait_for_rate_limit_with_max,
    wait_for_rate_limit_with_options, wait_for_search_rate_limit_with_max,
    wait_for_search_rate_limit_with_options,
};
pub use outcomes::{
    MoveOutcomeSummary, OutcomeBranch, build_outcome_branches, summarize_move_outcomes,
    summarize_move_outcomes_for_slot,
};
pub use paths::{
    ANGE_HISTORY_RATE_LIMIT_FILENAME, ANGE_SALES_FILENAME, BASE_CRAFT_SCAN_FILENAME,
    CRAFT_HISTORY_FILENAME,
    CRAFT_LESSONS_FILENAME, CRAFT_STASH_CONFIG_FILENAME, CRAFT_STASH_DONE_FILENAME,
    CRAFT_STASH_SHEET_FILENAME, ENV_LEGACY_DATA_DIR, ENV_PRIMARY_DATA_DIR, LEGACY_APP_DIR_NAME,
    LIVE_COMPS_CACHE_FILENAME, LIVE_COMPS_INGESTED_FILENAME, LOCAL_FACTOR_MODEL_FILENAME,
    LOW_CONFIDENCE_QUEUE_FILENAME, MERCHANT_SALES_FILENAME, MODEL_OBSERVATIONS_FILENAME,
    MODEL_OVERRIDES_FILENAME, NORMAL_BASE_PRICES_FILENAME, PLAYBOOK_FAVORITES_FILENAME,
    PLAYBOOK_FILENAME,
    POE2PRICE_CACHE_FILENAME, PRIMARY_APP_DIR_NAME, RATE_HISTORY_FILENAME,
    REPRICE_DONE_FILENAME, REPRICE_SHEET_FILENAME, TRADE2_GLOBAL_PENALTY_FILENAME,
    TRADE2_RATE_LIMIT_FILENAME, TRADES_EXPORT_CSV_FILENAME, TRADES_FILENAME,
    ange_history_rate_limit_path, ange_sales_path, ange_sales_path_under, base_craft_scan_path,
    craft_history_path,
    craft_lessons_path, craft_stash_config_path, craft_stash_done_path, craft_stash_sheet_path,
    league_dir_under, league_slug, live_comps_cache_path, live_comps_ingested_path,
    local_factor_model_path, low_confidence_queue_path, merchant_sales_path,
    model_observations_path, model_overrides_path, normal_base_prices_path,
    playbook_path, poe2price_cache_path, rate_history_path, reprice_done_path,
    reprice_sheet_path, resolve_app_data_root, resolve_app_data_root_with, resolve_league_dir,
    resolve_league_dir_with, resolve_playbook_path, trade2_rate_limit_path, trades_export_csv_path,
    trades_path, trades_path_in_league_dir,
};
pub use gbdt::{
    GBDT_AFFIX_COUNT_FEAT, GBDT_BASE_PRIOR_FEAT, GBDT_BASE_TIER_FEAT, GBDT_ILVL_FEAT,
    GBDT_MIN_SAMPLES, GbdtConfig, GbdtNode, GbdtTree, SlotGbdtModel, is_gbdt_structural_feature,
};
pub use local_model::{
    AngeCvResidual, CompBracketConfig, CompBracketSummary, CompPrototype, CompRecencyMode,
    CvVariantScoreboard, DEFAULT_BASE_TYPE_KEY, DecayedStat, HIGH_VALUE_HEADLINE_MIN_DIV,
    HighValueScoreboard, HistoricalRateSnapshot, HistoricalRateTable,
    LOCAL_MODEL_COMP_BRACKET_DENSITY_CLAMP, LOCAL_MODEL_COMP_BRACKET_K,
    LOCAL_MODEL_COMP_BRACKET_LAMBDA, LOCAL_MODEL_COMP_BRACKET_TANH_SCALE,
    LOCAL_MODEL_COMP_BRACKET_WEIGHT, LOCAL_MODEL_FAST_CAP_DIV, LOCAL_MODEL_GBDT_ALPHA_MAX,
    LOCAL_MODEL_HALF_LIFE_SECS, LOCAL_MODEL_HIGH_CONF_THRESHOLD,
    LOCAL_MODEL_OUTCOME_CONF_THRESHOLD, LOCAL_MODEL_SCHEMA_VERSION, LearnedCraftArchetype,
    LocalFactorModel, LocalModelCvReport, LocalModelPrediction, LocalModelSeedSummary,
    ModFactorCurve, ModRollKnot, ModelObservationRecord, ModelOverridesFile, ModelVariantMetrics,
    SlotCvMetrics, SlotFactorModel, SlotTrainingExample, SynergyOverride, append_model_observation,
    discover_slot_archetypes, discover_slot_archetypes_with_slot_model,
    estimate_within_query_staleness_slope, evaluate_local_model_cv,
    evaluate_local_model_cv_with_comp_config, evaluate_local_model_cv_with_config,
    evaluate_local_model_cv_with_full_config, extract_model_features, load_local_factor_model,
    load_local_factor_model_cached, load_local_factor_model_strict, load_model_overrides,
    load_model_overrides_cached, load_model_overrides_strict, normalize_mod_key_and_roll,
    quantize_roll, read_model_observations, save_local_factor_model_atomic,
    save_model_overrides_atomic, seed_local_model_from_caches, stale_ask_clearing_factor,
    update_local_factor_model_locked,
};
pub use normal_bases::{
    NORMAL_BASE_PRICES_SCHEMA_VERSION, NORMAL_BASE_STALE_HOURS, NormalBasePriceEntry,
    NormalBasePriceLookup, NormalBasePriceTable, load_normal_base_prices_cached_arc,
};
pub use playbook::{
    CraftPlaybook, DEFAULT_PLAYBOOK_POLL_COOLDOWN, PlaybookCache, PlaybookCounts, PlaybookFilter,
    PlaybookSort, PlaybookStrategy, SUPPORTED_PLAYBOOK_SCHEMA_VERSION, StrategyVerdict,
    load_playbook_favorites, order_strategies_with_favorites, resolve_playbook_favorites_path,
    save_playbook_favorites, sort_strategies,
};
pub use poe2price::{
    POE2PRICE_SCHEMA_VERSION, Poe2PriceEstimate, Poe2PriceModFactor, compact_poe2price_mod_label,
    normalize_ctrl_alt_c_for_poe2price, project_unfinished_defences_for_poe2price,
};
pub use sheet::{
    CellBounds, DEFAULT_GRID_DIM, DEFAULT_GRID_H, DEFAULT_GRID_W, DEFAULT_GRID_X, DEFAULT_GRID_Y,
    DEFAULT_POLL_COOLDOWN, DoneState, GridRect, INFLATION_BLEED_ALERT_PCT, LiveTabRefreshResult,
    LiveTradeListing, MerchantCache, MerchantLoadStatus, PixelRect, QUAD_GRID_DIM, RateHistory,
    RateSnapshot, RepriceAction, RepriceFilter, RepriceItem, RepriceSheet, RepriceTabMeta,
    SUPPORTED_SHEET_SCHEMA_VERSION, TabRepriceSummary, build_live_refreshed_sheet, coord_compact,
    coord_label, format_listable_price, is_quad_grid, item_cell_bounds, item_in_bounds,
    normalize_grid_dim, ordered_tabs, parse_live_trade_listing, refresh_merchant_tabs_from_trade2,
    resolve_merchant_account, tile_rect_in_canvas, tile_rect_in_grid, toggle_sheet_done_atomic,
};
pub use trades::{
    DEFAULT_TRADES_POLL_COOLDOWN, TRADES_SCHEMA_VERSION, TradeDayGroup, TradeDisplayUnit,
    TradeRecord, TradeSide, TradeSource, TradeSummary, TradeTimeWindow, TradesCache,
    append_trade_records_dedup, export_trades_csv, format_trades_csv, read_trades,
    summarize_trades,
};
pub use unique_rolls::{
    ROLL_SENSITIVE_UNIQUES, UniqueModRoll, UniqueRollReport, analyze_unique_rolls,
    divine_rerolls_mod_identity_sources, is_roll_sensitive_unique_name, parse_mod_roll_ranges,
    roll_percentile,
};
pub use v3_pricer::{
    LiveCompDominanceSummary, StageAPriceResult, V3PriceRequest, V3PriceSource, V3PriceVerdict,
    compute_live_comps_dominance, compute_live_comps_liquidity, finish_stage_b_live_comps,
    price_item_v3, reconcile_v3_price, should_auto_fetch_live_comps, stage_a_price_item_v3,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "poe2-merchant-test-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test tempdir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn make_env(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: HashMap<String, OsString> = entries
            .iter()
            .map(|(k, v)| ((*k).to_string(), OsString::from(*v)))
            .collect();
        move |k: &str| map.get(k).cloned()
    }

    const SAMPLE_REPRICE_JSON: &str = r#"{
        "at_utc": "2026-12-18T06:00:00Z",
        "extra_meta": 42,
        "tabs": {
            "Boots": { "name": "Boots", "grid": 12, "total": 3, "cut": 1, "hold": 1, "raise": 0, "craft": 1 },
            "QuadDump": { "name": "QuadDump", "grid": 24, "total": 2, "cut": 1, "hold": 0, "raise": 1 }
        },
        "items": [
            {
                "id": "b1",
                "name": "Ghoul Road",
                "base": "Sekhema Sandals",
                "tab": "Boots",
                "x": 0, "y": 0, "w": 2, "h": 2,
                "current_price": "12d",
                "new_price": "11d",
                "action": "CUT",
                "reason": "Slow 10h",
                "age_hours": 10.0
            },
            {
                "id": "b2",
                "name": "Hold Boot",
                "base": "Bound Sandals",
                "tab": "Boots",
                "x": 2, "y": 0, "w": 2, "h": 2,
                "current_price": "5d",
                "new_price": "5d",
                "action": "HOLD",
                "reason": "Fresh",
                "age_hours": 1.0
            },
            {
                "id": "b3",
                "name": "Craft Base",
                "base": "Sandsworn Sandals",
                "tab": "Boots",
                "x": 10, "y": 10, "w": 2, "h": 2,
                "current_price": "4d",
                "new_price": "4d",
                "action": "CRAFT",
                "reason": "Open P3 +5d EV",
                "age_hours": 0.5
            },
            {
                "id": "q1",
                "name": "Storm Bind",
                "base": "Wide Belt",
                "tab": "QuadDump",
                "x": 14, "y": 18, "w": 2, "h": 1,
                "current_price": "4d",
                "new_price": "3d",
                "action": "CUT",
                "reason": "Stale 18h",
                "age_hours": 18.0
            },
            {
                "id": "q2",
                "name": "Victory Call",
                "base": "Tasalian Focus",
                "tab": "QuadDump",
                "x": 22, "y": 22, "w": 2, "h": 2,
                "current_price": "20d",
                "new_price": "25d",
                "action": "RAISE",
                "reason": "Underpriced",
                "age_hours": 2.0
            }
        ],
        "done_ids": []
    }"#;

    const SAMPLE_PLAYBOOK_JSON: &str = r#"{
        "updated_utc": "2026-12-18T06:16:00Z",
        "league": "Conquerors of Wraeclast",
        "strategies": [
            {
                "id": "boots_2s",
                "title": "2S i82 ES Boots 35% MS Horror Tree",
                "category": "jackpot_tree",
                "verdict": "GO",
                "slot": "Boots (INT)",
                "odds_label": "1 in 4.2",
                "avg_attempts": "4.2",
                "cost_per_attempt": "5.88d avg",
                "exit_summary": "Sell 35% MS + T1 ES for 35d+",
                "nocraft_baseline": "Base sells 2d",
                "ev_div": 17.44,
                "roi_pct": "+297% ROI",
                "bankroll_rec": "30d+",
                "source": "craft-sim",
                "decision_tree": ["Essence Horror", "Desecrate suffix"],
                "salvage_rules": ["Keep T2 ES + 30% MS -> 8d"]
            },
            {
                "id": "ring_watch",
                "name": "Breach Ring Mid Roll",
                "category": "value",
                "verdict": "WATCH",
                "slot": "Ring",
                "base_cost": "1.2d",
                "ev_div": 2.15,
                "roi_pct": 145.5,
                "steps": ["Roll chaos", "Exalt open prefix"]
            },
            {
                "id": "helm_trap",
                "name": "Rare Chaos-Loop Tiara",
                "category": "trap",
                "verdict": "TRAP",
                "slot": "Helmet (INT)",
                "ev_div": -6.30,
                "roi_pct": -30,
                "notes": "White funnel strictly dominates Rare Chaos loop."
            },
            {
                "id": "experimental_note",
                "title": "Unrated Experiment",
                "verdict": "EXPERIMENTAL",
                "slot": "Amulet"
            }
        ]
    }"#;

    #[test]
    fn league_slug_normalizes_consistently() {
        assert_eq!(league_slug("Conquerors of Wraeclast"), "conquerors_of_wraeclast");
        assert_eq!(league_slug("  SSF-Hardcore_1.0!  "), "ssf-hardcore_1_0");
        assert_eq!(league_slug(""), "standard");
        assert_eq!(league_slug("   ---   "), "standard");
    }

    #[test]
    fn app_data_root_and_league_dir_fallback_behavior() {
        let tmp = TempDir::new("paths-fallback");
        let local_app = tmp.path.join("LocalAppData");
        std::fs::create_dir_all(&local_app).unwrap();
        let local_str = local_app.to_string_lossy().into_owned();

        // 1) Neither directory exists -> fresh install uses poe2-crafting-bench
        let env_only_local = make_env(&[("LOCALAPPDATA", &local_str)]);
        let root_fresh = resolve_app_data_root_with(&env_only_local, &tmp.path);
        assert_eq!(root_fresh, local_app.join(PRIMARY_APP_DIR_NAME));

        // 2) Legacy poe2-ledger exists, poe2-crafting-bench does not -> seamless fallback
        let legacy_root = local_app.join(LEGACY_APP_DIR_NAME);
        let legacy_lg = league_dir_under(&legacy_root, "Conquerors of Wraeclast");
        std::fs::create_dir_all(&legacy_lg).unwrap();

        let root_fallback = resolve_app_data_root_with(&env_only_local, &tmp.path);
        assert_eq!(root_fallback, legacy_root);
        let lg_fallback =
            resolve_league_dir_with("Conquerors of Wraeclast", &env_only_local, &tmp.path);
        assert_eq!(lg_fallback, legacy_lg);

        // 3) poe2-crafting-bench root created without the league yet -> root prefers primary,
        //    league dir still finds existing legacy league until migrated.
        let primary_root = local_app.join(PRIMARY_APP_DIR_NAME);
        std::fs::create_dir_all(&primary_root).unwrap();
        let root_primary = resolve_app_data_root_with(&env_only_local, &tmp.path);
        assert_eq!(root_primary, primary_root);
        let lg_still_legacy =
            resolve_league_dir_with("Conquerors of Wraeclast", &env_only_local, &tmp.path);
        assert_eq!(lg_still_legacy, legacy_lg);

        // 4) Once primary league dir exists -> primary wins everywhere
        let primary_lg = league_dir_under(&primary_root, "Conquerors of Wraeclast");
        std::fs::create_dir_all(&primary_lg).unwrap();
        let lg_primary =
            resolve_league_dir_with("Conquerors of Wraeclast", &env_only_local, &tmp.path);
        assert_eq!(lg_primary, primary_lg);

        // 5) Env overrides win over %LOCALAPPDATA% (PRIMARY > LEGACY)
        let custom_legacy = tmp.path.join("override-legacy");
        let custom_primary = tmp.path.join("override-primary");
        let custom_legacy_str = custom_legacy.to_string_lossy().into_owned();
        let custom_primary_str = custom_primary.to_string_lossy().into_owned();
        let env_legacy = make_env(&[
            ("LOCALAPPDATA", &local_str),
            (ENV_LEGACY_DATA_DIR, &custom_legacy_str),
        ]);
        assert_eq!(
            resolve_app_data_root_with(&env_legacy, &tmp.path),
            custom_legacy
        );

        let env_both = make_env(&[
            ("LOCALAPPDATA", &local_str),
            (ENV_LEGACY_DATA_DIR, &custom_legacy_str),
            (ENV_PRIMARY_DATA_DIR, &custom_primary_str),
        ]);
        assert_eq!(
            resolve_app_data_root_with(&env_both, &tmp.path),
            custom_primary
        );
        assert_eq!(
            resolve_league_dir_with("Test League", &env_both, &tmp.path),
            custom_primary.join("leagues").join("test_league")
        );
    }

    #[test]
    fn reprice_sheet_deserialization_summaries_and_filters() {
        let sheet = RepriceSheet::parse_json(SAMPLE_REPRICE_JSON).expect("parse sample sheet");
        assert_eq!(sheet.items.len(), 5);
        assert_eq!(sheet.pending_price_changes(), 3); // b1 CUT, q1 CUT, q2 RAISE

        // QuadDump has 2 price changes (CUT + RAISE), Boots has 1 (CUT)
        assert_eq!(sheet.ordered_tabs(), vec!["QuadDump", "Boots"]);
        assert_eq!(sheet.grid_dim_for_tab("Boots"), 12);
        assert_eq!(sheet.grid_dim_for_tab("QuadDump"), 24);
        assert!(is_quad_grid(sheet.grid_dim_for_tab("QuadDump")));
        assert!(!is_quad_grid(sheet.grid_dim_for_tab("Boots")));

        let summaries = sheet.tab_summaries(None);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].name, "QuadDump");
        assert_eq!(summaries[0].pending_cut, 1);
        assert_eq!(summaries[0].pending_raise, 1);
        assert_eq!(summaries[0].pending_actionable, 2);

        assert_eq!(summaries[1].name, "Boots");
        assert_eq!(summaries[1].cut, 1);
        assert_eq!(summaries[1].craft, 1);
        assert_eq!(summaries[1].hold, 1);
        assert_eq!(summaries[1].pending_actionable, 2); // CUT + CRAFT

        // Stale filter (>= 8h): q1 (18h) then b1 (10h)
        let stale = sheet.stale_items(8.0, None, false);
        let stale_ids: Vec<&str> = stale.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(stale_ids, vec!["q1", "b1"]);

        // Cut filter
        let cuts = sheet.cut_items(Some("boots"), false);
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0].id, "b1");
        assert_eq!(cuts[0].display_price(false), "11d");
        assert_eq!(cuts[0].display_price(true), "12d");
        assert_eq!(cuts[0].display_label(), "Ghoul Road (Sekhema Sandals)");
    }

    #[test]
    fn grid_coordinate_bounds_and_mapping() {
        let sheet = RepriceSheet::parse_json(SAMPLE_REPRICE_JSON).unwrap();
        let boot = &sheet.items[0]; // (0, 0, 2, 2) on 12x12
        let bounds = item_cell_bounds(boot, 12).expect("in bounds");
        assert_eq!(bounds, CellBounds { x: 0, y: 0, w: 2, h: 2 });
        assert_eq!(coord_label(boot), "C01,R01 (2x2)");
        assert_eq!(coord_compact(boot), "C01R01");

        // Exact 1440p overlay projection matches poe2-core/src/reprice.rs
        let rect = tile_rect_in_grid(boot, GridRect::default(), 12);
        assert_eq!(rect.x.round() as i32, 22);
        assert_eq!(rect.y.round() as i32, 168);
        assert_eq!(rect.width.round() as i32, 140);
        assert_eq!(rect.height.round() as i32, 140);

        // Quad item at (22, 22, 2, 2) is out-of-bounds on 12x12, in-bounds on 24x24
        let quad_item = &sheet.items[4];
        assert!(!item_in_bounds(quad_item, 12));
        assert!(item_cell_bounds(quad_item, 12).is_none());
        assert!(item_in_bounds(quad_item, 24));
        assert_eq!(
            item_cell_bounds(quad_item, 24),
            Some(CellBounds { x: 22, y: 22, w: 2, h: 2 })
        );

        // Oversized span clamps cleanly to grid boundary
        let mut edge = boot.clone();
        edge.x = 11;
        edge.y = 11;
        edge.w = 3;
        edge.h = 4;
        assert_eq!(
            item_cell_bounds(&edge, 12),
            Some(CellBounds { x: 11, y: 11, w: 1, h: 1 })
        );

        // Canvas projection stays within canvas bounds
        let (tx, ty, tw, th) = tile_rect_in_canvas(boot, 552.0, 12, 1.5, 16.0);
        assert!((tx - 1.5).abs() < 1e-3);
        assert!((ty - 1.5).abs() < 1e-3);
        assert!((tw - 89.0).abs() < 1e-3);
        assert!((th - 89.0).abs() < 1e-3);
    }

    #[test]
    fn done_state_atomic_roundtrip_and_sheet_toggle() {
        let tmp = TempDir::new("done-roundtrip");
        let done_path = reprice_done_path(&tmp.path, "Test League");

        // Missing file loads as empty
        let empty = DoneState::load(&done_path).expect("load missing");
        assert!(empty.done_ids.is_empty());

        // Toggle ON persists atomically and leaves no temp files behind
        assert!(DoneState::toggle_and_save(&done_path, "b1").expect("toggle on"));
        assert!(DoneState::toggle_and_save(&done_path, "q1").expect("toggle on 2"));
        let reloaded = DoneState::load(&done_path).expect("reload");
        assert_eq!(reloaded.done_ids, vec!["b1".to_string(), "q1".to_string()]);

        // Verify no leftover .tmp files in directory
        let parent = done_path.parent().unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());

        // Toggle OFF removes b1
        assert!(!DoneState::toggle_and_save(&done_path, "b1").expect("toggle off"));
        let reloaded2 = DoneState::load(&done_path).expect("reload 2");
        assert_eq!(reloaded2.done_ids, vec!["q1".to_string()]);

        // Bare JSON array also parses cleanly
        let bare = DoneState::parse_json(r#"["x1", "x2"]"#).expect("parse bare array");
        assert_eq!(bare.done_ids, vec!["x1", "x2"]);

        // Legacy in-sheet toggle preserves unknown top-level keys
        let sheet_path = reprice_sheet_path(&tmp.path, "Test League");
        std::fs::write(&sheet_path, SAMPLE_REPRICE_JSON).unwrap();
        assert!(toggle_sheet_done_atomic(&sheet_path, "b1").expect("sheet toggle on"));
        let raw_after = std::fs::read_to_string(&sheet_path).unwrap();
        assert!(raw_after.contains("\"extra_meta\": 42"));
        let parsed = RepriceSheet::parse_json(&raw_after).unwrap();
        assert_eq!(parsed.done_ids, vec!["b1".to_string()]);
        assert!(!toggle_sheet_done_atomic(&sheet_path, "b1").expect("sheet toggle off"));
    }

    #[test]
    fn playbook_deserialization_verdicts_filters_and_sorting() {
        let pb = CraftPlaybook::parse_json(SAMPLE_PLAYBOOK_JSON).expect("parse sample playbook");
        assert_eq!(pb.updated_utc, "2026-12-18T06:16:00Z");
        assert_eq!(pb.league, "Conquerors of Wraeclast");
        assert_eq!(pb.strategies.len(), 4);

        // Alias & roi_pct checks
        assert_eq!(pb.strategies[0].roi_pct, "+297% ROI");
        assert_eq!(pb.strategies[1].title, "Breach Ring Mid Roll");
        assert_eq!(pb.strategies[1].cost_per_attempt, "1.2d");
        assert_eq!(pb.strategies[1].roi_pct, "145.5%");
        assert_eq!(pb.strategies[1].decision_tree.len(), 2);
        assert_eq!(pb.strategies[2].roi_pct, "-30%");
        assert_eq!(
            pb.strategies[2].trap_note(),
            "White funnel strictly dominates Rare Chaos loop."
        );
        assert_eq!(pb.strategies[3].ev_div, None);
        assert_eq!(pb.strategies[3].ev_div_or_zero(), 0.0);

        // Verdict counts
        let counts = pb.counts();
        assert_eq!(counts.total, 4);
        assert_eq!(counts.go, 1);
        assert_eq!(counts.watch, 1);
        assert_eq!(counts.trap, 1);
        assert_eq!(counts.other, 1);
        assert_eq!(counts.watch_or_other(), 2);

        // Filters & sorting
        assert_eq!(pb.filter(PlaybookFilter::Go).len(), 1);
        assert_eq!(pb.filter(PlaybookFilter::Trap).len(), 1);
        assert_eq!(pb.filter(PlaybookFilter::Actionable).len(), 3);
        assert_eq!(pb.filter_by_slot("boots").len(), 1);

        let sorted = pb.query(PlaybookFilter::All, None, PlaybookSort::VerdictThenEvDesc);
        let ids: Vec<&str> = sorted.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["boots_2s", "ring_watch", "experimental_note", "helm_trap"]
        );

        let by_ev = pb.query(PlaybookFilter::All, None, PlaybookSort::EvDesc);
        let ev_ids: Vec<&str> = by_ev.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ev_ids,
            vec!["boots_2s", "ring_watch", "helm_trap", "experimental_note"]
        );

        // Bare JSON array format
        let bare = CraftPlaybook::parse_json(r#"[{"name":"Quick Flip","verdict":"GO","ev_div":3.0}]"#)
            .expect("parse bare array");
        assert!(bare.updated_utc.is_empty());
        assert_eq!(bare.strategies.len(), 1);
        assert_eq!(bare.strategies[0].title, "Quick Flip");
        assert!(bare.strategies[0].is_go());
    }

    #[test]
    fn merchant_cache_loads_merges_done_and_persists() {
        let tmp = TempDir::new("merchant-cache");
        let lg_dir = league_dir_under(&tmp.path, "Conquerors of Wraeclast");
        std::fs::create_dir_all(&lg_dir).unwrap();
        std::fs::write(lg_dir.join(REPRICE_SHEET_FILENAME), SAMPLE_REPRICE_JSON).unwrap();
        std::fs::write(lg_dir.join(PLAYBOOK_FILENAME), SAMPLE_PLAYBOOK_JSON).unwrap();

        let mut cache = MerchantCache::with_cooldown(Duration::from_secs(60));
        let st1 = cache.ensure_loaded(&tmp.path, "Conquerors of Wraeclast", false);
        assert!(st1.league_changed);
        assert!(st1.sheet_reloaded);
        assert!(st1.playbook_reloaded);
        assert_eq!(cache.sheet().unwrap().pending_price_changes(), 3);
        assert_eq!(cache.strategies().len(), 4);

        // Idle second call within cooldown does zero I/O
        let st2 = cache.ensure_loaded(&tmp.path, "Conquerors of Wraeclast", false);
        assert!(!st2.any_changed());

        // Toggle done and persist to reprice_done.json
        assert!(
            cache
                .toggle_done_and_persist(&tmp.path, "Conquerors of Wraeclast", "q1")
                .expect("persist done")
        );
        assert_eq!(cache.sheet().unwrap().pending_price_changes(), 2);

        // Fresh cache picks up both reprice_sheet.json and reprice_done.json merged
        let mut cache2 = MerchantCache::new();
        cache2.ensure_loaded(&tmp.path, "Conquerors of Wraeclast", true);
        assert_eq!(cache2.sheet().unwrap().pending_price_changes(), 2);
        assert!(cache2.done_state().contains("q1"));
    }

    #[test]
    fn playbook_cache_supports_data_dir_fallback_and_invalidation() {
        let tmp = TempDir::new("playbook-cache");
        let data_dir = tmp.path.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(data_dir.join(PLAYBOOK_FILENAME), SAMPLE_PLAYBOOK_JSON).unwrap();

        let mut cache = PlaybookCache::with_cooldown(Duration::from_secs(60));
        assert!(cache.ensure_loaded_for_league(
            &tmp.path,
            Some(&data_dir),
            "Conquerors of Wraeclast",
            false
        ));
        assert_eq!(cache.strategies().len(), 4);
        assert_eq!(cache.updated_utc(), "2026-12-18T06:16:00Z");

        // Second idle call hits cooldown
        assert!(!cache.ensure_loaded_for_league(
            &tmp.path,
            Some(&data_dir),
            "Conquerors of Wraeclast",
            false
        ));

        cache.invalidate();
        assert!(cache.ensure_loaded_for_league(
            &tmp.path,
            Some(&data_dir),
            "Conquerors of Wraeclast",
            false
        ));
    }

    #[test]
    fn craft_history_jsonl_roundtrip_dedupe_and_malformed_line_resilience() {
        let tmp = TempDir::new("craft-history");
        let lg_dir = league_dir_under(&tmp.path, "Conquerors of Wraeclast");
        let hist_path = craft_history_path(&lg_dir);
        assert!(hist_path.ends_with(CRAFT_HISTORY_FILENAME));

        // Missing file returns empty vec
        assert!(read_history_tail(&hist_path, 10).is_empty());

        // Hash is stable across CRLF vs LF and surrounding whitespace
        let h1 = hash_item_text("Rarity: Rare\r\nGrim Tread\r\nSekhema Sandals\r\n");
        let h1_lf = hash_item_text("  Rarity: Rare\nGrim Tread\nSekhema Sandals  ");
        assert_eq!(h1, h1_lf);
        assert_eq!(h1.len(), 16);
        let h2 = hash_item_text("Rarity: Rare\nStorm Loop\nSapphire Ring");
        assert_ne!(h1, h2);

        let make_rec = |ts: &str, name: &str, base: &str, hash: &str, sell: f64, ev: f64| {
            CraftHistoryRecord {
                schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
                timestamp_utc: ts.into(),
                league: "Conquerors of Wraeclast".into(),
                hash: hash.into(),
                item_name: name.into(),
                base_type: base.into(),
                slot_key: "Boots (INT)".into(),
                ilvl: 82,
                rarity: "Rare".into(),
                sell_div: sell,
                top_action: "Greater Exalt Prefix".into(),
                top_short_action: "Gr. Exalt P".into(),
                top_badge: "CRAFT".into(),
                top_ev_div: ev,
                top_net_div: ev - sell,
                top_cost_div: 0.25,
                click_target: "P3: Open Prefix".into(),
                vendor_for_gold: false,
                raw_text: format!("Rarity: Rare\n{name}\n{base}"),
                ..Default::default()
            }
        };

        let r1 = make_rec("2026-12-18T08:00:00Z", "Grim Tread", "Sekhema Sandals", &h1, 4.0, 6.5);
        let r1_dup = make_rec("2026-12-18T08:00:05Z", "Grim Tread", "Sekhema Sandals", &h1, 4.0, 6.5);
        let r2 = make_rec("2026-12-18T08:01:00Z", "Storm Loop", "Sapphire Ring", &h2, 1.5, 2.2);
        let r3 = make_rec("2026-12-18T08:02:00Z", "Grim Tread", "Sekhema Sandals", &h1, 5.0, 7.0);

        // First append creates parent dir and writes record
        assert!(append_history_record(&hist_path, &r1).expect("append r1"));
        // Consecutive duplicate hash is skipped
        assert!(!append_history_record(&hist_path, &r1_dup).expect("skip dup r1"));
        // Different hash appends
        assert!(append_history_record(&hist_path, &r2).expect("append r2"));
        // Non-consecutive repeat of h1 IS allowed (item re-inspected after another item)
        assert!(append_history_record(&hist_path, &r3).expect("append r3"));

        // Inject a malformed line and blank line into the JSONL file
        use std::io::Write;
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&hist_path).unwrap();
            writeln!(f, "{{not valid json at all").unwrap();
            writeln!(f).unwrap();
        }

        // Tail returns newest-first and skips malformed/blank lines
        let all = read_history_tail(&hist_path, 10);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], r3);
        assert_eq!(all[1], r2);
        assert_eq!(all[2], r1);

        // Limit clamps cleanly (newest-first)
        let top2 = read_history_tail(&hist_path, 2);
        assert_eq!(top2.len(), 2);
        assert_eq!(top2[0].timestamp_utc, "2026-12-18T08:02:00Z");
        assert_eq!(top2[1].timestamp_utc, "2026-12-18T08:01:00Z");
        assert!(read_history_tail(&hist_path, 0).is_empty());

        // Dedupe still works even if a malformed line trails the file
        let r3_dup = make_rec("2026-12-18T08:02:10Z", "Grim Tread", "Sekhema Sandals", &h1, 5.0, 7.0);
        assert!(!append_history_record(&hist_path, &r3_dup).expect("skip dup past bad line"));
    }

    #[test]
    fn schema_version_awareness_warns_only_above_v1() {
        // Legacy JSON without schema_version parses with None and no warning
        let sheet_legacy = RepriceSheet::parse_json(SAMPLE_REPRICE_JSON).expect("legacy sheet");
        assert_eq!(sheet_legacy.schema_version, None);
        assert!(sheet_legacy.schema_warning().is_none());

        let sheet_v1 = RepriceSheet::parse_json(r#"{"schema_version": 1, "items": []}"#).unwrap();
        assert_eq!(sheet_v1.schema_version, Some(1));
        assert!(sheet_v1.schema_warning().is_none());

        let sheet_v2 = RepriceSheet::parse_json(r#"{"schema_version": 2, "items": []}"#).unwrap();
        assert_eq!(sheet_v2.schema_version, Some(2));
        let warn = sheet_v2.schema_warning().expect("v2 sheet warning");
        assert!(warn.contains("schema_version 2"));

        // Playbook legacy / v1 / v2
        let pb_legacy = CraftPlaybook::parse_json(SAMPLE_PLAYBOOK_JSON).expect("legacy playbook");
        assert_eq!(pb_legacy.schema_version, None);
        assert!(pb_legacy.schema_warning().is_none());

        let pb_v1 =
            CraftPlaybook::parse_json(r#"{"schema_version": 1, "strategies": []}"#).unwrap();
        assert_eq!(pb_v1.schema_version, Some(1));
        assert!(pb_v1.schema_warning().is_none());

        let pb_v3 =
            CraftPlaybook::parse_json(r#"{"schema_version": 3, "strategies": []}"#).unwrap();
        assert_eq!(pb_v3.schema_version, Some(3));
        let pb_warn = pb_v3.schema_warning().expect("v3 playbook warning");
        assert!(pb_warn.contains("schema_version 3"));
    }

    #[test]
    fn craft_stash_config_sheet_done_roundtrip_and_batch_mark_junk() {
        let tmp = TempDir::new("craft-stash-roundtrip");
        let league = "Conquerors of Wraeclast";

        // 1) Config roundtrip + default fallbacks
        let mut grid_override = HashMap::new();
        grid_override.insert("QuadBases".to_string(), 24);
        let cfg = CraftStashConfig {
            account: "TestExile#1234".into(),
            currency: "wisdom".into(),
            prices: vec![997, 998, 999],
            auto_discover_wisdom: false,
            grid_override,
        };
        let cfg_path = craft_stash_config_path(&tmp.path, league);
        cfg.save_atomic(&cfg_path).expect("save config");
        let loaded_cfg = CraftStashConfig::load_for_league(&tmp.path, league).expect("load config");
        assert_eq!(loaded_cfg, cfg);
        assert!(loaded_cfg.is_configured());
        assert_eq!(loaded_cfg.prices_summary(), "997/998/999 wisdom");

        let partial = CraftStashConfig::parse_json(r#"{"account":"PlayerOne"}"#).expect("partial");
        assert_eq!(partial.currency, "wisdom");
        assert_eq!(partial.prices, vec![997, 998, 999]);

        // 2) Sheet roundtrip + auto 12/24 grid detection + cache merge
        let mut tabs = HashMap::new();
        tabs.insert(
            "CraftBases".into(),
            CraftStashTabMeta {
                name: "CraftBases".into(),
                grid: 12,
                total: 4,
                craft: 1,
                sell: 1,
                junk: 2,
            },
        );
        let sheet = CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: "2026-12-18T12:00:00Z".into(),
            league: league.into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs,
            items: vec![
                CraftStashItem {
                    id: "c1".into(),
                    name: "Ghoul Tread".into(),
                    base: "Sekhema Sandals".into(),
                    rarity: "Rare".into(),
                    ilvl: 82,
                    slot: "Boots (INT)".into(),
                    tab: "CraftBases".into(),
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                    price_tag: "999 wisdom".into(),
                    verdict: CraftVerdict::Craft,
                    orb_bucket: OrbBucket::Essence,
                    short_tag: "HORROR".into(),
                    as_is_d: 2.0,
                    opt_ev_d: 5.5,
                    net_gain_d: 3.5,
                    step_cost_d: 0.8,
                    best_move: "Essence of Horror (+Dextral)".into(),
                    top_kind: "HORROR".into(),
                    summary_line: "Roll Horror for 35% MS + ES".into(),
                    item_text: "Item Class: Boots\nRarity: Rare".into(),
                },
                CraftStashItem {
                    id: "s1".into(),
                    name: "Storm Ring".into(),
                    base: "Sapphire Ring".into(),
                    rarity: "Rare".into(),
                    ilvl: 81,
                    slot: "Ring".into(),
                    tab: "CraftBases".into(),
                    x: 2,
                    y: 0,
                    w: 1,
                    h: 1,
                    price_tag: "998 wisdom".into(),
                    verdict: CraftVerdict::Sell,
                    orb_bucket: OrbBucket::SellAsIs,
                    short_tag: "SELL".into(),
                    as_is_d: 1.4,
                    opt_ev_d: 1.4,
                    net_gain_d: 0.0,
                    step_cost_d: 0.0,
                    best_move: "Sell As-Is".into(),
                    top_kind: "STOP".into(),
                    summary_line: "Ready to list".into(),
                    item_text: "Item Class: Rings\nRarity: Rare".into(),
                },
                CraftStashItem {
                    id: "j1".into(),
                    name: "Brick Boots".into(),
                    base: "Wrapped Sandals".into(),
                    rarity: "Rare".into(),
                    ilvl: 65,
                    slot: "Boots (INT)".into(),
                    tab: "CraftBases".into(),
                    x: 4,
                    y: 0,
                    w: 2,
                    h: 2,
                    price_tag: "997 wisdom".into(),
                    verdict: CraftVerdict::Junk,
                    orb_bucket: OrbBucket::Junk,
                    short_tag: "JUNK".into(),
                    as_is_d: 0.02,
                    opt_ev_d: 0.02,
                    net_gain_d: 0.0,
                    step_cost_d: 0.0,
                    best_move: "Vendor for Gold".into(),
                    top_kind: "STOP".into(),
                    summary_line: "Below 2c".into(),
                    item_text: String::new(),
                },
                CraftStashItem {
                    id: "j2".into(),
                    name: "Brick Gloves".into(),
                    base: "Suede Bracers".into(),
                    rarity: "Rare".into(),
                    ilvl: 68,
                    slot: "Gloves (DEX)".into(),
                    tab: "CraftBases".into(),
                    x: 6,
                    y: 0,
                    w: 2,
                    h: 2,
                    price_tag: "997 wisdom".into(),
                    verdict: CraftVerdict::Junk,
                    orb_bucket: OrbBucket::Junk,
                    short_tag: "JUNK".into(),
                    as_is_d: 0.01,
                    opt_ev_d: 0.01,
                    net_gain_d: 0.0,
                    step_cost_d: 0.0,
                    best_move: "Vendor for Gold".into(),
                    top_kind: "STOP".into(),
                    summary_line: "Below 2c".into(),
                    item_text: String::new(),
                },
                CraftStashItem {
                    id: "q1".into(),
                    name: "Quad Base".into(),
                    base: "Sekhema Sandals".into(),
                    rarity: "Normal".into(),
                    ilvl: 82,
                    slot: "Boots (INT)".into(),
                    tab: "QuadDump".into(),
                    x: 20,
                    y: 22,
                    w: 2,
                    h: 2,
                    price_tag: "999 wisdom".into(),
                    verdict: CraftVerdict::Craft,
                    orb_bucket: OrbBucket::TransmuteAug,
                    short_tag: "P.TRN".into(),
                    as_is_d: 0.1,
                    opt_ev_d: 0.6,
                    net_gain_d: 0.5,
                    step_cost_d: 0.05,
                    best_move: "Perfect Transmute".into(),
                    top_kind: "TRANSMUTE".into(),
                    summary_line: "Roll P.Transmute".into(),
                    item_text: String::new(),
                },
            ],
            done_ids: HashSet::new(),
        };
        let sheet_path = craft_stash_sheet_path(&tmp.path, league);
        sheet.save_atomic(&sheet_path).expect("save sheet");

        // Auto-detects 24x24 quad grid when tab metadata is absent
        assert_eq!(sheet.grid_dim_for_tab("CraftBases"), 12);
        assert_eq!(sheet.grid_dim_for_tab("QuadDump"), 24);
        assert!(!sheet.items[4].in_bounds(12));
        assert!(sheet.items[4].in_bounds(24));
        assert_eq!(
            sheet.items[4].cell_bounds(24),
            Some(CellBounds { x: 20, y: 22, w: 2, h: 2 })
        );
        assert_eq!(sheet.items[0].coord_label(), "C01,R01 (2x2)");
        assert_eq!(sheet.items[0].coord_compact(), "C01R01");

        // 3) Cache loads config + sheet + done, and idle second call does zero I/O
        let mut cache = CraftStashCache::with_cooldown(Duration::from_secs(60));
        let st1 = cache.ensure_loaded(&tmp.path, league, false);
        assert!(st1.league_changed && st1.config_reloaded && st1.sheet_reloaded);
        assert_eq!(cache.sheet().unwrap().pending_count(), 5);

        let st2 = cache.ensure_loaded(&tmp.path, league, false);
        assert!(!st2.any_changed());

        // 4) Batch mark all junk done in CraftBases atomically
        let junk_ids = cache.sheet().unwrap().undone_junk_ids_for_tab("CraftBases");
        assert_eq!(junk_ids.len(), 2);
        let marked = mark_craft_stash_batch_done_atomic(&tmp.path, league, &junk_ids)
            .expect("batch mark junk");
        assert_eq!(marked, 2);
        // Re-running batch mark is idempotent
        assert_eq!(
            mark_craft_stash_batch_done_atomic(&tmp.path, league, &junk_ids).unwrap(),
            0
        );

        // 5) Toggle single item done atomically
        assert!(toggle_craft_stash_done_atomic(&tmp.path, league, "c1").unwrap());
        let mut cache2 = CraftStashCache::new();
        cache2.ensure_loaded(&tmp.path, league, true);
        let merged = cache2.sheet().unwrap();
        let sum = merged.tab_summary("CraftBases");
        assert_eq!(sum.done, 3); // j1, j2, c1
        assert_eq!(sum.pending_junk, 0);
        assert_eq!(sum.pending_craft, 0);
        assert_eq!(sum.pending_sell, 1);

        // Toggle c1 back off
        assert!(!toggle_craft_stash_done_atomic(&tmp.path, league, "c1").unwrap());
    }

    #[test]
    fn orb_bucket_classification_and_short_tags_cover_all_moves() {
        assert_eq!(
            OrbBucket::classify(CraftVerdict::Junk, "STOP", "Vendor for Gold"),
            OrbBucket::Junk
        );
        assert_eq!(
            short_tag_for_move(CraftVerdict::Junk, "STOP", "Vendor for Gold"),
            "JUNK"
        );
        assert_eq!(
            OrbBucket::classify(CraftVerdict::Sell, "STOP", "Sell As-Is"),
            OrbBucket::SellAsIs
        );
        assert_eq!(
            short_tag_for_move(CraftVerdict::Sell, "STOP", "Sell As-Is"),
            "SELL"
        );

        let cases = [
            ("TRANSMUTE", "Perfect Transmute", OrbBucket::TransmuteAug, "P.TRN"),
            ("AUGMENT", "Greater Augment", OrbBucket::TransmuteAug, "G.AUG"),
            ("HORROR", "Essence of Horror", OrbBucket::Essence, "HORROR"),
            ("G_ESSENCE", "Greater Essence of Haste", OrbBucket::Essence, "ESS"),
            ("EXALT_P", "Greater Exalt Prefix", OrbBucket::ExaltOmen, "EXALT"),
            ("ELDRA", "Bloodvial of Eldra", OrbBucket::ExaltOmen, "ELDRA"),
            ("HIDE_35", "Incurable Hide", OrbBucket::Desecrate, "DESEC"),
            ("RIB_P", "Preserved Rib", OrbBucket::Desecrate, "DESEC"),
            ("ANNUL", "Orb of Annulment", OrbBucket::AnnulChaos, "ANNUL"),
            ("CHAOS_LOOP", "Chaos Loop", OrbBucket::AnnulChaos, "CHAOS"),
            ("UNKNOWN_KIND", "Mystery Move", OrbBucket::Other, "CRAFT"),
        ];
        for (kind, mv, expected_bucket, expected_tag) in cases {
            assert_eq!(
                OrbBucket::classify(CraftVerdict::Craft, kind, mv),
                expected_bucket,
                "kind={kind} mv={mv}"
            );
            assert_eq!(
                short_tag_for_move(CraftVerdict::Craft, kind, mv),
                expected_tag,
                "kind={kind} mv={mv}"
            );
        }
    }

    #[test]
    fn trades_dedup_append_csv_day_grouping_window_and_cache() {
        use chrono::{TimeZone, Utc};
        let tmp = TempDir::new("trades-ledger");
        let league = "Conquerors of Wraeclast";
        let path = trades_path(&tmp.path, league);
        assert!(path.ends_with(TRADES_FILENAME));

        // Missing file reads empty
        assert!(read_trades(&path).is_empty());

        let make_trade = |ts: &str,
                          side: TradeSide,
                          source: TradeSource,
                          player: &str,
                          item: &str,
                          qty: u32,
                          amt: f64,
                          curr: &str,
                          div_val: f64,
                          dur: Option<u32>| {
            let id = TradeRecord::deterministic_id(ts, side, source, player, item, qty, amt, curr);
            TradeRecord {
                schema_version: TRADES_SCHEMA_VERSION,
                id,
                ts_utc: ts.to_string(),
                side,
                source,
                player: player.to_string(),
                item_name: item.to_string(),
                item_qty: qty,
                price_amount: amt,
                price_currency: curr.to_string(),
                div_value: div_val,
                chaos_per_div_at_time: 25.0,
                ex_per_div_at_time: 100.0,
                duration_secs: dur,
                raw_line: format!("raw {item}"),
            }
        };

        let t_today_sell = make_trade(
            "2026-12-18T14:30:00Z",
            TradeSide::Sell,
            TradeSource::Whisper,
            "TraderAlpha",
            "Woe Spur, Lattice Vest",
            1,
            2.0,
            "Divine Orb",
            2.0,
            Some(32),
        );
        let t_today_buy = make_trade(
            "2026-12-18T12:15:00Z",
            TradeSide::Buy,
            TradeSource::Whisper,
            "TraderBeta",
            "Enfolding Dawn, Robe",
            1,
            15.0,
            "Chaos Orb",
            0.6,
            Some(42),
        );
        let t_week_sell = make_trade(
            "2026-12-13T18:00:00Z",
            TradeSide::Sell,
            TradeSource::Merchant,
            "Ange",
            "Ghoul Nail, Iron Ring",
            1,
            1.5,
            "Divine Orb",
            1.5,
            None,
        );
        let t_old_buy = make_trade(
            "2026-11-01T09:00:00Z",
            TradeSide::Buy,
            TradeSource::Manual,
            "OldSeller",
            "Astramentis",
            1,
            10.0,
            "Divine Orb",
            10.0,
            Some(95),
        );

        // Append batch with an in-batch duplicate -> writes 4 unique records
        let appended = append_trade_records_dedup(
            &path,
            &[
                t_today_sell.clone(),
                t_today_sell.clone(),
                t_today_buy.clone(),
                t_week_sell.clone(),
                t_old_buy.clone(),
            ],
        )
        .expect("append initial trades");
        assert_eq!(appended, 4);

        // Re-appending exact same batch is 100% idempotent
        let appended_again = append_trade_records_dedup(
            &path,
            &[t_today_sell.clone(), t_today_buy.clone(), t_week_sell.clone()],
        )
        .expect("idempotent append");
        assert_eq!(appended_again, 0);

        let all_read = read_trades(&path);
        assert_eq!(all_read.len(), 4);

        let now = Utc.with_ymd_and_hms(2026, 12, 18, 18, 0, 0).unwrap();

        // Today window: only the 2 trades from 2026-12-18
        let sum_today = summarize_trades(&all_read, TradeTimeWindow::Today, "", now);
        assert_eq!(sum_today.trade_count, 2);
        assert!((sum_today.total_earned_div - 2.0).abs() < 1e-6);
        assert!((sum_today.total_spent_div - 0.6).abs() < 1e-6);
        assert!((sum_today.profit_div - 1.4).abs() < 1e-6);
        assert_eq!(sum_today.by_day.len(), 1);
        assert_eq!(sum_today.by_day[0].label, "Today");
        assert_eq!(sum_today.by_day[0].trades[0].id, t_today_sell.id); // newest first

        // 7d window: includes today + 5 days ago (3 trades)
        let sum_7d = summarize_trades(&all_read, TradeTimeWindow::Days7, "", now);
        assert_eq!(sum_7d.trade_count, 3);
        assert_eq!(sum_7d.by_day.len(), 2);
        assert_eq!(sum_7d.by_day[0].label, "Today");
        assert_eq!(sum_7d.by_day[1].label, "5 Days Ago");
        assert!((sum_7d.profit_div - (2.0 + 1.5 - 0.6)).abs() < 1e-6);

        // 30d window: excludes Nov 1 (47 days ago)
        let sum_30d = summarize_trades(&all_read, TradeTimeWindow::Days30, "", now);
        assert_eq!(sum_30d.trade_count, 3);

        // All window: includes all 4 trades
        let sum_all = summarize_trades(&all_read, TradeTimeWindow::All, "", now);
        assert_eq!(sum_all.trade_count, 4);
        assert_eq!(sum_all.by_day.len(), 3);
        assert_eq!(sum_all.by_day[2].date_key, "2026-11-01");
        assert_eq!(sum_all.by_day[2].label, "2026-11-01");

        // Search filter matches item name, player, or source
        let sum_search = summarize_trades(&all_read, TradeTimeWindow::All, "lattice", now);
        assert_eq!(sum_search.trade_count, 1);
        assert_eq!(sum_search.by_day[0].trades[0].player, "TraderAlpha");

        let sum_player = summarize_trades(&all_read, TradeTimeWindow::All, "traderbeta", now);
        assert_eq!(sum_player.trade_count, 1);
        assert_eq!(sum_player.by_day[0].trades[0].side, TradeSide::Buy);

        // CSV export escapes commas cleanly and leaves no temp files
        let csv_path = trades_export_csv_path(&tmp.path, league);
        let exported = export_trades_csv(&csv_path, &all_read).expect("export csv");
        assert_eq!(exported, 4);
        let csv_text = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_text.starts_with("id,ts_utc,side,source,player,item_name,"));
        assert!(csv_text.contains("\"Woe Spur, Lattice Vest\""));
        assert!(csv_text.contains("\"Ghoul Nail, Iron Ring\""));

        // TradesCache mtime + cooldown check
        let mut cache = TradesCache::with_cooldown(Duration::from_secs(60));
        assert!(cache.ensure_loaded(&tmp.path, league, false));
        assert_eq!(cache.count(), 4);
        // Idle check hits cooldown -> false
        assert!(!cache.ensure_loaded(&tmp.path, league, false));
        // Append 1 more trade and force reload -> picks up 5
        let t_extra = make_trade(
            "2026-12-18T16:00:00Z",
            TradeSide::Sell,
            TradeSource::Whisper,
            "TraderGamma",
            "Breach Ring",
            1,
            3.0,
            "Divine Orb",
            3.0,
            Some(18),
        );
        assert_eq!(append_trade_records_dedup(&path, &[t_extra]).unwrap(), 1);
        assert!(cache.ensure_loaded(&tmp.path, league, true));
        assert_eq!(cache.count(), 5);
    }

    #[test]
    fn format_listable_price_enforces_valid_poe2_integers() {
        let cpd = 20.0;
        // 0d and negative/NaN -> 0c
        assert_eq!(format_listable_price(0.0, cpd), "0c");
        assert_eq!(format_listable_price(-1.5, cpd), "0c");
        assert_eq!(format_listable_price(f64::NAN, cpd), "0c");
        // < 1d -> whole Chaos (step 1c below 20c, step 5c at/above 20c)
        assert_eq!(format_listable_price(0.02, cpd), "1c");
        assert_eq!(format_listable_price(0.85, cpd), "17c");
        assert_eq!(format_listable_price(0.50, cpd), "10c");
        // ~1d / ~2d -> whole Divines
        assert_eq!(format_listable_price(0.96, cpd), "1d");
        assert_eq!(format_listable_price(1.04, cpd), "1d");
        assert_eq!(format_listable_price(1.95, cpd), "2d");
        // Fractional < 3d (e.g. 2.58d) -> whole Chaos, NEVER decimal divines!
        let p_258 = format_listable_price(2.58, cpd);
        assert_eq!(p_258, "50c");
        assert!(!p_258.contains('.'));
        // >= 3d -> whole Divines
        assert_eq!(format_listable_price(3.4, cpd), "3d");
        assert_eq!(format_listable_price(9.2, cpd), "9d");
        assert_eq!(format_listable_price(2.92, cpd), "3d");
    }

    #[test]
    fn live_tab_refresh_replaces_renamed_tabs_and_reconciles_selected_tab() {
        let tmp = TempDir::new("renamed-tabs");
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_dir_under(&tmp.path, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        // 1) Initial sheet has old tab names ("AI", "Helms", "divine+") and account field
        let initial_json = r#"{
            "schema_version": 1,
            "at_utc": "2026-12-18T10:00:00Z",
            "account": "TestMerchant#4242",
            "tabs": {
                "AI": { "name": "AI", "grid": 12, "total": 1, "cut": 1, "hold": 0, "raise": 0, "craft": 0 },
                "Helms": { "name": "Helms", "grid": 12, "total": 1, "cut": 0, "hold": 1, "raise": 0, "craft": 0 },
                "divine+": { "name": "divine+", "grid": 12, "total": 1, "cut": 0, "hold": 1, "raise": 0, "craft": 0 }
            },
            "items": [
                {
                    "id": "id-1", "name": "Agony Dome", "base": "Ancestral Tiara",
                    "tab": "Helms", "x": 0, "y": 0, "w": 2, "h": 2,
                    "current_price": "10d", "new_price": "8d", "action": "CUT",
                    "reason": "Solver cut", "age_hours": 14.0
                },
                {
                    "id": "id-2", "name": "Ghoul Road", "base": "Sekhema Sandals",
                    "tab": "AI", "x": 2, "y": 0, "w": 2, "h": 2,
                    "current_price": "5d", "new_price": "4d", "action": "CUT",
                    "reason": "Slow 10h", "age_hours": 10.0
                },
                {
                    "id": "id-sold", "name": "Gone Ring", "base": "Sapphire Ring",
                    "tab": "divine+", "x": 4, "y": 0, "w": 1, "h": 1,
                    "current_price": "6d", "new_price": "6d", "action": "HOLD",
                    "reason": "Fresh", "age_hours": 1.0
                }
            ],
            "done_ids": ["id-1", "id-2", "id-sold"]
        }"#;
        let sheet_p = reprice_sheet_path(&tmp.path, league);
        std::fs::write(&sheet_p, initial_json).unwrap();

        // Account resolves cleanly from reprice_sheet.json even when craft_stash_config.json is absent
        assert_eq!(
            resolve_merchant_account(&tmp.path, league, None).as_deref(),
            Some("TestMerchant#4242")
        );

        let mut cache = MerchantCache::with_cooldown(Duration::from_secs(60));
        cache.ensure_loaded(&tmp.path, league, true);
        let mut selected_tab = Some("AI".to_string());
        let mut selected_item = Some("id-2".to_string());
        cache.reconcile_selection(&mut selected_tab, &mut selected_item);
        assert_eq!(selected_tab.as_deref(), Some("AI"));
        assert_eq!(selected_item.as_deref(), Some("id-2"));

        // 2) Live Trade2 response returns SAME listing IDs under renamed tabs + a Wisdom item (excluded)
        let raw_live = [
            serde_json::json!({
                "id": "id-1",
                "item": { "id": "id-1", "name": "Agony Dome", "baseType": "Ancestral Tiara", "w": 2, "h": 2 },
                "listing": {
                    "indexed": "2026-12-19T06:00:00Z",
                    "price": { "amount": 10, "currency": "divine" },
                    "stash": { "name": "Tiaras", "x": 0, "y": 0 }
                }
            }),
            serde_json::json!({
                "id": "id-2",
                "item": { "id": "id-2", "name": "Ghoul Road", "baseType": "Sekhema Sandals", "w": 2, "h": 2 },
                "listing": {
                    "indexed": "2026-12-19T12:00:00Z",
                    "price": { "amount": 4, "currency": "divine" },
                    "stash": { "name": "Vault", "x": 8, "y": 6 }
                }
            }),
            serde_json::json!({
                "id": "id-wisdom",
                "item": { "id": "id-wisdom", "name": "Craft Base", "baseType": "Sekhema Sandals", "w": 2, "h": 2 },
                "listing": {
                    "indexed": "2026-12-19T12:00:00Z",
                    "price": { "amount": 999, "currency": "wisdom" },
                    "stash": { "name": "CraftBases", "x": 0, "y": 0 }
                }
            }),
        ];
        let parsed_live: Vec<LiveTradeListing> = raw_live
            .iter()
            .filter_map(parse_live_trade_listing)
            .collect();
        assert_eq!(parsed_live.len(), 3);

        let now = chrono::DateTime::parse_from_rfc3339("2026-12-19T16:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let refreshed = build_live_refreshed_sheet(
            cache.sheet(),
            "TestMerchant#4242",
            &parsed_live,
            &HashMap::new(),
            now,
        );

        // Old renamed tabs ("AI", "Helms", "divine+") and sold/wisdom items must be completely gone!
        assert_eq!(refreshed.tabs.len(), 2);
        assert!(refreshed.tabs.contains_key("Tiaras"));
        assert!(refreshed.tabs.contains_key("Vault"));
        assert!(!refreshed.tabs.contains_key("AI"));
        assert!(!refreshed.tabs.contains_key("Helms"));
        assert!(!refreshed.tabs.contains_key("divine+"));
        assert!(!refreshed.tabs.contains_key("CraftBases"));
        assert_eq!(refreshed.items.len(), 2);
        assert_eq!(refreshed.account.as_deref(), Some("TestMerchant#4242"));

        // id-1 kept same price (10d) -> preserves prior CUT + done flag, updated to new tab "Tiaras"
        let it1 = refreshed.items.iter().find(|i| i.id == "id-1").unwrap();
        assert_eq!(it1.tab, "Tiaras");
        assert_eq!(it1.parsed_action(), RepriceAction::Cut);
        assert_eq!(it1.new_price, "8d");
        // id-2 was repriced 5d -> 4d -> reset to fresh HOLD, moved to "Vault" (8, 6), dropped from done_ids
        let it2 = refreshed.items.iter().find(|i| i.id == "id-2").unwrap();
        assert_eq!(it2.tab, "Vault");
        assert_eq!((it2.x, it2.y), (8, 6));
        assert_eq!(it2.parsed_action(), RepriceAction::Hold);
        assert_eq!(it2.current_price, "4d");
        assert_eq!(refreshed.done_ids, vec!["id-1".to_string()]);

        // 3) Save atomically, reload MerchantCache, and verify stale selected_tab ("AI") falls back cleanly!
        refreshed.save_atomic(&sheet_p).unwrap();
        let st = cache.ensure_loaded(&tmp.path, league, true);
        assert!(st.sheet_reloaded);
        cache.reconcile_selection(&mut selected_tab, &mut selected_item);
        assert_ne!(selected_tab.as_deref(), Some("AI"));
        assert!(
            matches!(selected_tab.as_deref(), Some("Tiaras") | Some("Vault")),
            "expected fallback to a live renamed tab, got {selected_tab:?}"
        );
        assert_eq!(selected_item, None);
    }
}
