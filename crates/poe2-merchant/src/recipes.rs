//! Declarative 10-slot PoE2 1.0 live crafting recipe catalog, legality validator,
//! direct Trade2 URL builder, and rate-limited live buy/sell evaluator (`recipes_eval_cache.json`).
//!
//! Designed as a standalone, `#![forbid(unsafe_code)]`, UI-agnostic module so the CLI,
//! GPUI companion app, and automated scanners evaluate identical PoE2 1.0 recipes against
//! live Trade2 input floors, live Trade2 output q25/median prices, and live `poe.ninja` orb costs.

#![forbid(unsafe_code)]

use crate::live_comps::{MAX_FETCH_LISTINGS, MAX_UNAUTH_STAT_FILTERS, VALID_TRADE2_CATEGORIES};
use crate::paths::{league_slug, trade2_rate_limit_path};
use crate::rate_limit::{
    FETCH_MIN_PACE_MS, RETRY_AFTER_SAFETY_MARGIN_SECS, record_response_headers,
    wait_for_fetch_rate_limit_with_options, wait_for_search_rate_limit_with_max,
};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Current schema version for `data/craft_recipes.json`, `recipes_eval_cache.json`, and `RecipeEvalSheet`.
pub const RECIPES_SCHEMA_VERSION: u32 = 1;

/// Canonical per-league disk cache filename for live recipe Trade2 evaluations.
pub const RECIPES_EVAL_CACHE_FILENAME: &str = "recipes_eval_cache.json";

/// Default disk-cache TTL in seconds (30 minutes).
pub const RECIPES_EVAL_CACHE_TTL_SECS: u64 = 1_800;

/// Maximum cached entries persisted in `recipes_eval_cache.json`.
const MAX_RECIPE_CACHE_ENTRIES: usize = 256;

/// Default league used for offline URL formatting when no league is supplied.
const DEFAULT_RECIPE_LEAGUE: &str = "Conquerors of Wraeclast";

const RECIPE_USER_AGENT: &str = "poe2-crafting-bench/2.0 (recipe-scanner)";

fn default_schema_version() -> u32 {
    RECIPES_SCHEMA_VERSION
}

fn default_avg_cycles() -> f64 {
    1.0
}

#[inline]
fn round4(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

#[inline]
fn round1(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10.0).round() * 0.1
    } else {
        0.0
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// One crafting material / currency line referenced by exact `poe.ninja` item name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftRecipeMat {
    pub name: String,
    pub qty: f64,
}

/// Declarative specification for one PoE2 1.0 crafting recipe with live Trade2 buy & sell queries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftRecipeSpec {
    pub id: String,
    pub slot: String,
    pub title: String,
    pub buy_query: serde_json::Value,
    pub sell_query: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub miss_sell_query: Option<serde_json::Value>,
    #[serde(default)]
    pub mat_costs: Vec<CraftRecipeMat>,
    pub hit_prob: f64,
    #[serde(default)]
    pub miss_salvage_ratio: f64,
    #[serde(default = "default_avg_cycles")]
    pub avg_cycles: f64,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Top-level `data/craft_recipes.json` catalog envelope.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftRecipeCatalog {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub updated_utc: String,
    #[serde(default)]
    pub recipes: Vec<CraftRecipeSpec>,
}

/// Evaluated live (or offline what-if) economics for a single [`CraftRecipeSpec`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecipeLiveEval {
    pub id: String,
    pub slot: String,
    pub title: String,
    pub league: String,
    pub evaluated_at_utc: String,
    pub evaluated_at_epoch_s: u64,
    pub from_cache: bool,
    #[serde(default)]
    pub stale: bool,
    pub buy_stock: u64,
    pub buy_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buy_floor_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buy_q25_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buy_median_div: Option<f64>,
    pub sell_stock: u64,
    pub sell_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sell_floor_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sell_q25_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sell_median_div: Option<f64>,
    /// Effective input base price (in Divines) used in EV calculation.
    pub buy_div: f64,
    /// Effective output sale price (in Divines) used in EV calculation.
    pub sell_div: f64,
    /// Total crafting materials cost (in Divines) computed from live `orb_prices_div`.
    pub mat_cost_div: f64,
    /// Material names missing from `orb_prices_div` (valued at `0.0d` when absent).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_mat_names: Vec<String>,
    /// `buy_div + mat_cost_div`.
    pub total_cost_div: f64,
    /// `hit_prob * sell_div + (1 - hit_prob) * miss_salvage_div`.
    pub expected_rev_div: f64,
    /// `expected_rev_div - total_cost_div`.
    pub expected_profit_div: f64,
    /// `100.0 * expected_profit_div / total_cost_div` (0.0 when `total_cost_div <= 0`).
    pub roi_pct: f64,
    pub hit_prob: f64,
    pub miss_salvage_ratio: f64,
    pub avg_cycles: f64,
    pub buy_url: String,
    pub sell_url: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Evaluated sheet of multiple recipes (e.g. a full 10-slot scan snapshot).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecipeEvalSheet {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub league: String,
    pub updated_utc: String,
    #[serde(default)]
    pub results: Vec<RecipeLiveEval>,
}

impl RecipeEvalSheet {
    /// Sort evaluated recipes in-place by descending expected profit (Divines).
    pub fn sort_by_profit_desc(&mut self) {
        self.results
            .sort_by(|a, b| b.expected_profit_div.total_cmp(&a.expected_profit_div));
    }

    /// Sort evaluated recipes in-place by descending ROI percentage.
    pub fn sort_by_roi_desc(&mut self) {
        self.results.sort_by(|a, b| b.roi_pct.total_cmp(&a.roi_pct));
    }

    /// Atomically serialize and save this sheet to disk.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self).context("serialize RecipeEvalSheet")?;
        atomic_write_bytes(path, &bytes)
    }

    /// Load a previously saved [`RecipeEvalSheet`] from disk.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read RecipeEvalSheet from {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("parse RecipeEvalSheet from {}", path.display()))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct RecipeEvalCacheFile {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    entries: HashMap<String, RecipeLiveEval>,
}

#[derive(Clone, Debug, Default)]
struct Trade2SideStats {
    total_stock: u64,
    sample_count: usize,
    floor_div: Option<f64>,
    q25_div: Option<f64>,
    median_div: Option<f64>,
}

/// Path to `recipes_eval_cache.json` inside `league_dir`.
pub fn recipes_eval_cache_path(league_dir: &Path) -> PathBuf {
    league_dir.join(RECIPES_EVAL_CACHE_FILENAME)
}

/// Load and parse a declarative [`CraftRecipeCatalog`] JSON file (e.g. `data/craft_recipes.json`).
pub fn load_recipe_catalog(path: &Path) -> Result<CraftRecipeCatalog> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("read recipe catalog from {}", path.display()))?;
    let cat: CraftRecipeCatalog = serde_json::from_str(&raw)
        .with_context(|| format!("parse recipe catalog JSON from {}", path.display()))?;
    Ok(cat)
}

/// Build a direct, permanent clickable PoE2 Trade2 search URL (`?q=<url-encoded JSON>`)
/// for any Trade2 POST payload (`buy_query` or `sell_query`).
pub fn build_trade2_search_url(league: &str, query_body: &serde_json::Value) -> String {
    let eff_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    let league_enc = url_encode_component(eff_league);
    let compact_json = serde_json::to_string(query_body).unwrap_or_else(|_| "{}".to_string());
    let q_enc = url_encode_component(&compact_json);
    format!("https://www.pathofexile.com/trade2/search/poe2/{league_enc}?q={q_enc}")
}

/// Structurally validate every recipe in `cat` against PoE2 1.0 crafting mechanics and
/// GGG Trade2 legality rules. Returns an empty `Vec` on full pass, or human-readable errors.
pub fn validate_recipe_catalog(cat: &CraftRecipeCatalog) -> Vec<String> {
    let mut errs = Vec::new();
    if cat.recipes.is_empty() {
        errs.push("catalog has zero recipes".to_string());
        return errs;
    }

    let mut seen_ids: HashSet<String> = HashSet::new();
    for (idx, r) in cat.recipes.iter().enumerate() {
        let label = if r.id.trim().is_empty() {
            format!("recipe[{idx}]")
        } else {
            r.id.trim().to_string()
        };

        if r.id.trim().is_empty() {
            errs.push(format!("{label}: id must be non-empty"));
        } else if !seen_ids.insert(r.id.trim().to_string()) {
            errs.push(format!("{label}: duplicate recipe id"));
        }
        if r.slot.trim().is_empty() {
            errs.push(format!("{label}: slot must be non-empty"));
        }
        if r.title.trim().is_empty() {
            errs.push(format!("{label}: title must be non-empty"));
        }
        if !r.hit_prob.is_finite() || r.hit_prob <= 0.0 || r.hit_prob > 1.0 {
            errs.push(format!(
                "{label}: hit_prob ({}) must be finite and in (0.0, 1.0]",
                r.hit_prob
            ));
        }
        if !r.miss_salvage_ratio.is_finite()
            || r.miss_salvage_ratio < 0.0
            || r.miss_salvage_ratio > 1.0
        {
            errs.push(format!(
                "{label}: miss_salvage_ratio ({}) must be finite and in [0.0, 1.0]",
                r.miss_salvage_ratio
            ));
        }
        if !r.avg_cycles.is_finite() || r.avg_cycles < 1.0 {
            errs.push(format!(
                "{label}: avg_cycles ({}) must be finite and >= 1.0",
                r.avg_cycles
            ));
        }
        if r.mat_costs.is_empty() {
            errs.push(format!("{label}: mat_costs must be non-empty"));
        }
        for (mi, mat) in r.mat_costs.iter().enumerate() {
            if mat.name.trim().is_empty() {
                errs.push(format!("{label}: mat_costs[{mi}] has empty name"));
            }
            if !mat.qty.is_finite() || mat.qty <= 0.0 {
                errs.push(format!(
                    "{label}: mat_costs[{}] ({}) qty must be finite and > 0",
                    mi, mat.name
                ));
            }
        }
        if r.steps.is_empty() {
            errs.push(format!("{label}: steps must be non-empty"));
        }

        // Validate Trade2 payloads (buy_query, sell_query, and optional miss_sell_query)
        validate_trade2_payload(&label, "buy_query", &r.buy_query, true, r, &mut errs);
        validate_trade2_payload(&label, "sell_query", &r.sell_query, false, r, &mut errs);
        if let Some(ref miss_q) = r.miss_sell_query {
            validate_trade2_payload(&label, "miss_sell_query", miss_q, false, r, &mut errs);
        }

        // PoE2 1.0 forbidden mechanics / trap checks
        let mat_names_low: Vec<String> = r
            .mat_costs
            .iter()
            .map(|m| m.name.trim().to_ascii_lowercase())
            .collect();
        let all_prose_low = format!(
            "{} {} {} {}",
            r.title,
            r.notes,
            r.steps.join(" "),
            mat_names_low.join(" ")
        )
        .to_ascii_lowercase();

        for forbidden in [
            "recombinator",
            "recombinate",
            "recombinating",
            "brutus' brain",
            "brutus brain",
            "catha's brilliance",
            "prismatic catalyst",
        ] {
            if all_prose_low.contains(forbidden) {
                errs.push(format!(
                    "{label}: references forbidden/removed PoE2 1.0 mechanic '{forbidden}'"
                ));
            }
        }

        // Greater Essences are Magic->Rare ONLY (never valid in Rare craft recipes)
        if mat_names_low
            .iter()
            .any(|m| m.starts_with("greater essence"))
        {
            errs.push(format!(
                "{label}: Greater Essence in mat_costs is illegal on Rare craft bases (Magic->Rare only)"
            ));
        }

        // Abyssal Lord Omens (Sovereign / Liege / Blackblooded) CANNOT be used with Ribs, Craniums,
        // Altered Collarbones, or Gnawed bones (`allows_lord_omens = false`).
        let uses_lord_omen = mat_names_low.iter().any(|m| {
            m.contains("omen of the sovereign")
                || m.contains("omen of the liege")
                || m.contains("omen of the blackblooded")
        });
        let uses_ineligible_bone = mat_names_low.iter().any(|m| {
            m.ends_with(" rib")
                || m.contains("cranium")
                || m.contains("altered collarbone")
                || m.contains("gnawed ")
        });
        if uses_lord_omen && uses_ineligible_bone {
            errs.push(format!(
                "{label}: Abyssal Lord Omens (Sovereign/Liege/Blackblooded) cannot be combined with Rib/Cranium/Altered Collarbone/Gnawed bones"
            ));
        }
    }

    errs
}

fn validate_trade2_payload(
    recipe_label: &str,
    field: &str,
    payload: &serde_json::Value,
    is_buy: bool,
    spec: &CraftRecipeSpec,
    errs: &mut Vec<String>,
) {
    let prefix = format!("{recipe_label}.{field}");
    let Some(q) = payload.get("query") else {
        errs.push(format!("{prefix}: missing top-level 'query' object"));
        return;
    };

    // 1. status.option == "securable"
    let status_opt = q
        .pointer("/status/option")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !status_opt.eq_ignore_ascii_case("securable") {
        errs.push(format!(
            "{prefix}: query.status.option must be 'securable' (got '{status_opt}')"
        ));
    }

    // 2. sort.price == "asc"
    let sort_price = payload
        .pointer("/sort/price")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !sort_price.eq_ignore_ascii_case("asc") {
        errs.push(format!(
            "{prefix}: sort.price must be 'asc' (got '{sort_price}')"
        ));
    }

    // 3. Valid Trade2 category
    let cat_opt = q
        .pointer("/filters/type_filters/filters/category/option")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if cat_opt.is_empty() || !VALID_TRADE2_CATEGORIES.contains(&cat_opt) {
        errs.push(format!(
            "{prefix}: invalid or missing type_filters.filters.category.option ('{cat_opt}')"
        ));
    }

    // 4. Rarity must be "nonunique" (prevents 1c Uniques masquerading as craft bases / outputs)
    let rarity_opt = q
        .pointer("/filters/type_filters/filters/rarity/option")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !rarity_opt.eq_ignore_ascii_case("nonunique") {
        errs.push(format!(
            "{prefix}: type_filters.filters.rarity.option must be 'nonunique' (got '{rarity_opt}')"
        ));
    }

    // 4b. PoE2 Trade2 schema: `ilvl` MUST live under `type_filters.filters.ilvl`, NEVER `misc_filters.filters.ilvl`,
    //     and `query.name` MUST NOT be set on non-Unique queries (GGG Trade2 rejects Rare names).
    if q.pointer("/filters/misc_filters/filters/ilvl").is_some() {
        errs.push(format!(
            "{prefix}: ilvl must be inside type_filters.filters.ilvl, not misc_filters.filters.ilvl"
        ));
    }
    if q.get("name").is_some() {
        errs.push(format!(
            "{prefix}: query.name must never be set for non-Unique items"
        ));
    }

    // 5. Corrupted must be "false"
    let corrupted_opt = q
        .pointer("/filters/misc_filters/filters/corrupted/option")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !corrupted_opt.eq_ignore_ascii_case("false") {
        errs.push(format!(
            "{prefix}: misc_filters.filters.corrupted.option must be 'false' (got '{corrupted_opt}')"
        ));
    }

    // 6. Never lock currency == "divine" (hides Chaos/Exalt listings)
    if let Some(price_opt) = q
        .pointer("/filters/trade_filters/filters/price/option")
        .and_then(|v| v.as_str())
        && price_opt.eq_ignore_ascii_case("divine")
    {
        errs.push(format!(
            "{prefix}: forbidden currency lock trade_filters.filters.price.option='divine'"
        ));
    }
    if let Some(cur_opt) = q
        .pointer("/filters/trade_filters/filters/currency/option")
        .and_then(|v| v.as_str())
        && cur_opt.eq_ignore_ascii_case("divine")
    {
        errs.push(format!(
            "{prefix}: forbidden currency lock trade_filters.filters.currency.option='divine'"
        ));
    }

    // 7. Total stat filters <= MAX_UNAUTH_STAT_FILTERS (4)
    let mut stat_count = 0usize;
    if let Some(groups) = q.get("stats").and_then(|v| v.as_array()) {
        for grp in groups {
            if let Some(flist) = grp.get("filters").and_then(|v| v.as_array()) {
                stat_count += flist.len();
            }
        }
    }
    if stat_count > MAX_UNAUTH_STAT_FILTERS {
        errs.push(format!(
            "{prefix}: {stat_count} stat filters exceeds unauthenticated Trade2 cap ({MAX_UNAUTH_STAT_FILTERS})"
        ));
    }

    // 8. Craft-base legality for buy_query (crafted / fractured_item gates)
    if is_buy {
        let mats_low: Vec<String> = spec
            .mat_costs
            .iter()
            .map(|m| m.name.trim().to_ascii_lowercase())
            .collect();
        let needs_uncrafted = mats_low.iter().any(|m| {
            m.contains("essence of horror")
                || m.contains("essence of the breach")
                || m.contains("essence of the sanguar")
                || m.contains("bloodbound essence")
                || m.contains("essence of insanity")
                || m.contains("essence of delirium")
                || m.contains("essence of hysteria")
                || m.contains("essence of the abyss")
                || m.contains("essence of abyss")
                || m.contains("perfect essence")
                || m.contains("alloy")
                || m.contains("crystallisation")
        });
        if needs_uncrafted {
            let crafted_opt = q
                .pointer("/filters/misc_filters/filters/crafted/option")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !crafted_opt.eq_ignore_ascii_case("false") {
                errs.push(format!(
                    "{prefix}: recipe uses Essence/Alloy/Crystallisation so buy_query must set misc_filters.filters.crafted.option='false'"
                ));
            }
        }

        let needs_unfractured = mats_low.iter().any(|m| {
            m.contains("essence of the breach")
                || m.contains("scarlet hide")
                || m.contains("incurable hide")
                || m.contains("undying hide")
                || m.contains("vermilion gold")
                || m.contains("auric gold")
                || m.contains("eternal gold")
                || m.contains("crimson iron")
                || m.contains("sanguine iron")
                || m.contains("sovereign iron")
                || m.contains("bloodvial")
                || m.contains("bloodstone of sevira")
                || m.contains("fracturing orb")
        });
        if needs_unfractured {
            let frac_opt = q
                .pointer("/filters/misc_filters/filters/fractured_item/option")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !frac_opt.eq_ignore_ascii_case("false") {
                errs.push(format!(
                    "{prefix}: recipe uses Breach/Forgemark/Bloodvial/Bloodstone so buy_query must set misc_filters.filters.fractured_item.option='false'"
                ));
            }
        }
    }
}

fn lookup_orb_price(orb_prices_div: &HashMap<String, f64>, name: &str) -> Option<f64> {
    if let Some(&p) = orb_prices_div.get(name)
        && p.is_finite()
        && p >= 0.0
    {
        return Some(p);
    }
    let needle = name.trim();
    for (k, &v) in orb_prices_div {
        if k.trim().eq_ignore_ascii_case(needle) && v.is_finite() && v >= 0.0 {
            return Some(v);
        }
    }
    None
}

fn compute_mat_costs(
    mats: &[CraftRecipeMat],
    orb_prices_div: &HashMap<String, f64>,
) -> (f64, Vec<String>) {
    let mut sum = 0.0;
    let mut missing = Vec::new();
    for m in mats {
        let qty = if m.qty.is_finite() && m.qty > 0.0 {
            m.qty
        } else {
            0.0
        };
        if let Some(unit_div) = lookup_orb_price(orb_prices_div, &m.name) {
            sum += unit_div * qty;
        } else {
            missing.push(m.name.clone());
        }
    }
    (round4(sum), missing)
}

fn apply_recipe_economics(
    spec: &CraftRecipeSpec,
    eval: &mut RecipeLiveEval,
    buy_div: f64,
    sell_div: f64,
    orb_prices_div: &HashMap<String, f64>,
) {
    let clean_buy = if buy_div.is_finite() && buy_div > 0.0 {
        buy_div
    } else {
        0.0
    };
    let clean_sell = if sell_div.is_finite() && sell_div > 0.0 {
        sell_div
    } else {
        0.0
    };
    let (mat_cost_div, missing_mat_names) = compute_mat_costs(&spec.mat_costs, orb_prices_div);
    let total_cost_div = round4(clean_buy + mat_cost_div);
    let hit_prob = if spec.hit_prob.is_finite() {
        spec.hit_prob.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let salvage_ratio = if spec.miss_salvage_ratio.is_finite() {
        spec.miss_salvage_ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let miss_salvage_div = clean_buy * salvage_ratio;
    let (expected_rev_div, expected_profit_div, roi_pct) = if clean_sell > 0.0 {
        let rev = round4(hit_prob * clean_sell + (1.0 - hit_prob) * miss_salvage_div);
        let prof = round4(rev - total_cost_div);
        let roi = if total_cost_div > 1e-9 {
            round1((prof / total_cost_div) * 100.0)
        } else {
            0.0
        };
        (rev, prof, roi)
    } else {
        // Offline / unpriced sell target: never fabricate bogus -mat_cost / -100% ROI!
        (0.0, 0.0, 0.0)
    };

    eval.buy_div = round4(clean_buy);
    eval.sell_div = round4(clean_sell);
    eval.mat_cost_div = mat_cost_div;
    eval.missing_mat_names = missing_mat_names;
    eval.total_cost_div = total_cost_div;
    eval.expected_rev_div = expected_rev_div;
    eval.expected_profit_div = expected_profit_div;
    eval.roi_pct = roi_pct;
    eval.hit_prob = hit_prob;
    eval.miss_salvage_ratio = salvage_ratio;
    eval.avg_cycles = if spec.avg_cycles.is_finite() && spec.avg_cycles >= 1.0 {
        spec.avg_cycles
    } else {
        1.0
    };
}

/// Pure offline economics helper for unit tests and instant what-if sensitivity checks.
/// Computes exact `mat_cost_div`, `total_cost_div`, `expected_rev_div`, `expected_profit_div`,
/// `roi_pct`, and clickable Trade2 `buy_url` / `sell_url` with zero network I/O.
pub fn evaluate_recipe_offline_math(
    spec: &CraftRecipeSpec,
    buy_div: f64,
    sell_div: f64,
    orb_prices_div: &HashMap<String, f64>,
) -> RecipeLiveEval {
    evaluate_recipe_offline_math_for_league(
        spec,
        DEFAULT_RECIPE_LEAGUE,
        buy_div,
        sell_div,
        orb_prices_div,
    )
}

/// League-parameterized variant of [`evaluate_recipe_offline_math`].
pub fn evaluate_recipe_offline_math_for_league(
    spec: &CraftRecipeSpec,
    league: &str,
    buy_div: f64,
    sell_div: f64,
    orb_prices_div: &HashMap<String, f64>,
) -> RecipeLiveEval {
    let eff_league = if league.trim().is_empty() {
        DEFAULT_RECIPE_LEAGUE
    } else {
        league.trim()
    };
    let clean_buy = if buy_div.is_finite() && buy_div > 0.0 {
        Some(round4(buy_div))
    } else {
        None
    };
    let clean_sell = if sell_div.is_finite() && sell_div > 0.0 {
        Some(round4(sell_div))
    } else {
        None
    };
    let mut eval = RecipeLiveEval {
        id: spec.id.clone(),
        slot: spec.slot.clone(),
        title: spec.title.clone(),
        league: eff_league.to_string(),
        evaluated_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        evaluated_at_epoch_s: now_epoch_secs(),
        from_cache: false,
        stale: false,
        buy_stock: 0,
        buy_sample_count: 0,
        buy_floor_div: clean_buy,
        buy_q25_div: clean_buy,
        buy_median_div: clean_buy,
        sell_stock: 0,
        sell_sample_count: 0,
        sell_floor_div: clean_sell,
        sell_q25_div: clean_sell,
        sell_median_div: clean_sell,
        buy_url: build_trade2_search_url(eff_league, &spec.buy_query),
        sell_url: build_trade2_search_url(eff_league, &spec.sell_query),
        steps: spec.steps.clone(),
        notes: spec.notes.clone(),
        tags: spec.tags.clone(),
        ..Default::default()
    };
    apply_recipe_economics(spec, &mut eval, buy_div, sell_div, orb_prices_div);
    eval
}

fn cache_key(league: &str, recipe_id: &str) -> String {
    format!("{}::{}", league_slug(league), recipe_id.trim())
}

fn lookup_cached_recipe_eval(
    cache_path: &Path,
    key: &str,
    ttl_check: Option<(u64, u64)>,
) -> Option<RecipeLiveEval> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let cache: RecipeEvalCacheFile = serde_json::from_str(&raw).ok()?;
    let entry = cache.entries.get(key)?;
    if let Some((now_s, ttl_s)) = ttl_check
        && now_s.saturating_sub(entry.evaluated_at_epoch_s) > ttl_s
    {
        return None;
    }
    let mut hit = entry.clone();
    hit.from_cache = true;
    hit.stale = ttl_check.is_none();
    Some(hit)
}

fn save_cached_recipe_eval_atomic(
    cache_path: &Path,
    key: &str,
    eval: &RecipeLiveEval,
) -> Result<()> {
    let mut cache: RecipeEvalCacheFile = fs::read_to_string(cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| RecipeEvalCacheFile {
            schema_version: RECIPES_SCHEMA_VERSION,
            entries: HashMap::new(),
        });
    cache.schema_version = RECIPES_SCHEMA_VERSION;
    cache.entries.insert(key.to_string(), eval.clone());

    if cache.entries.len() > MAX_RECIPE_CACHE_ENTRIES {
        let mut by_age: Vec<(String, u64)> = cache
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.evaluated_at_epoch_s))
            .collect();
        by_age.sort_by_key(|&(_, ts)| ts);
        let drop_n = cache.entries.len().saturating_sub(MAX_RECIPE_CACHE_ENTRIES);
        for (k, _) in by_age.into_iter().take(drop_n) {
            cache.entries.remove(&k);
        }
    }

    let bytes = serde_json::to_vec_pretty(&cache).context("serialize recipes_eval_cache.json")?;
    atomic_write_bytes(cache_path, &bytes)
}

fn trade2_request_json<F>(label: &str, rl_path: &Path, mut send: F) -> Result<serde_json::Value>
where
    F: FnMut() -> Result<ureq::http::Response<ureq::Body>>,
{
    let mut resp_opt = None;
    for attempt in 0..2u8 {
        let resp = send()?;
        let status = resp.status().as_u16();
        let (ra_opt, _pace_ms) = record_response_headers(rl_path, resp.headers(), status == 429);
        if status == 429 {
            let ra_secs = ra_opt.unwrap_or(60).max(1);
            if ra_secs <= 5 && attempt == 0 {
                std::thread::sleep(Duration::from_secs(
                    ra_secs + RETRY_AFTER_SAFETY_MARGIN_SECS,
                ));
                continue;
            }
            bail!("HTTP 429 cooldown ({ra_secs}s remaining)");
        }
        resp_opt = Some(resp);
        break;
    }
    let mut resp = resp_opt
        .ok_or_else(|| anyhow::anyhow!("Trade2 {label} did not return a response"))?;
    let status = resp.status().as_u16();
    if status >= 400 {
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        bail!(
            "Trade2 {label} HTTP {status}: {}",
            body.chars().take(240).collect::<String>()
        );
    }
    resp.body_mut()
        .read_json()
        .with_context(|| format!("invalid JSON from Trade2 {label}"))
}

#[allow(clippy::too_many_arguments)]
fn fetch_trade2_side_stats(
    agent: &ureq::Agent,
    league_enc: &str,
    query_body: &serde_json::Value,
    rl_path: &Path,
    cookie_header: Option<&str>,
    cpd: f64,
    epd: f64,
    orb_prices_div: &HashMap<String, f64>,
) -> Result<Trade2SideStats> {
    let authenticated = cookie_header.is_some();
    wait_for_search_rate_limit_with_max(rl_path, 10_000)?;

    let search_url = format!("https://www.pathofexile.com/api/trade2/search/poe2/{league_enc}");
    let search_json = trade2_request_json("recipe-search", rl_path, || {
        let mut req = agent
            .post(&search_url)
            .header("User-Agent", RECIPE_USER_AGENT)
            .header("Accept", "application/json");
        if let Some(c) = cookie_header {
            req = req.header("Cookie", c);
        }
        req.send_json(query_body)
            .context("Trade2 recipe search POST failed")
    })?;

    let search_id = search_json.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let total_stock = search_json
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let ids: Vec<String> = search_json
        .get("result")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .take(MAX_FETCH_LISTINGS)
                .collect()
        })
        .unwrap_or_default();

    if ids.is_empty() || search_id.is_empty() {
        return Ok(Trade2SideStats {
            total_stock,
            ..Default::default()
        });
    }

    wait_for_fetch_rate_limit_with_options(
        rl_path,
        FETCH_MIN_PACE_MS,
        10_000,
        authenticated,
        10_000,
    )?;

    let fetch_url = format!(
        "https://www.pathofexile.com/api/trade2/fetch/{}?query={search_id}&realm=poe2",
        ids.join(",")
    );
    let fetch_json = trade2_request_json("recipe-fetch", rl_path, || {
        let mut req = agent
            .get(&fetch_url)
            .header("User-Agent", RECIPE_USER_AGENT)
            .header("Accept", "application/json");
        if let Some(c) = cookie_header {
            req = req.header("Cookie", c);
        }
        req.call().context("Trade2 recipe fetch GET failed")
    })?;

    let mut prices_div: Vec<f64> = Vec::new();
    if let Some(arr) = fetch_json.get("result").and_then(|v| v.as_array()) {
        for entry in arr {
            let Some(price) = entry.pointer("/listing/price") else {
                continue;
            };
            let Some(amount) = price.get("amount").and_then(|v| v.as_f64()) else {
                continue;
            };
            let Some(currency) = price.get("currency").and_then(|v| v.as_str()) else {
                continue;
            };
            if !amount.is_finite() || amount <= 0.0 {
                continue;
            }
            let Some(raw_div) = convert_price_to_div(amount, currency, cpd, epd, orb_prices_div)
            else {
                continue;
            };
            let p_div = round4(raw_div);
            if p_div.is_finite() && p_div > 0.0 {
                prices_div.push(p_div);
            }
        }
    }

    prices_div.sort_by(f64::total_cmp);
    Ok(Trade2SideStats {
        total_stock,
        sample_count: prices_div.len(),
        floor_div: prices_div.first().copied(),
        q25_div: sorted_percentile(&prices_div, 0.25),
        median_div: sorted_percentile(&prices_div, 0.50),
    })
}

/// Evaluate one [`CraftRecipeSpec`] against live GGG Trade2 buy & sell markets with
/// cross-process rate-limit pacing (`crate::rate_limit`), 30-minute disk caching
/// (`recipes_eval_cache.json` keyed by recipe ID + league), graceful stale fallback on HTTP 429,
/// and live `orb_prices_div` material cost recomputation.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_recipe_live(
    spec: &CraftRecipeSpec,
    league: &str,
    league_dir: &Path,
    orb_prices_div: &HashMap<String, f64>,
    cpd: f64,
    epd: f64,
    poesessid: Option<&str>,
    no_cache: bool,
) -> Result<RecipeLiveEval> {
    let eff_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    let cache_path = recipes_eval_cache_path(league_dir);
    let rl_path = trade2_rate_limit_path(league_dir);
    let key = cache_key(eff_league, &spec.id);
    let now_s = now_epoch_secs();

    if !no_cache
        && let Some(mut hit) = lookup_cached_recipe_eval(
            &cache_path,
            &key,
            Some((now_s, RECIPES_EVAL_CACHE_TTL_SECS)),
        )
    {
        // Recompute material & EV math against caller's freshest live orb prices even on cache hit
        let buy_basis = hit.buy_q25_div.or(hit.buy_floor_div).unwrap_or(0.0);
        let sell_basis = hit.sell_q25_div.or(hit.sell_median_div).unwrap_or(0.0);
        apply_recipe_economics(spec, &mut hit, buy_basis, sell_basis, orb_prices_div);
        hit.buy_url = build_trade2_search_url(eff_league, &spec.buy_query);
        hit.sell_url = build_trade2_search_url(eff_league, &spec.sell_query);
        return Ok(hit);
    }

    let cookie_header: Option<String> =
        poesessid.map(str::trim).filter(|s| !s.is_empty()).map(|s| {
            let sid = s.strip_prefix("POESESSID=").unwrap_or(s).trim();
            format!("POESESSID={sid}")
        });

    let league_enc = url_encode_component(eff_league);
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let buy_stats = match fetch_trade2_side_stats(
        &agent,
        &league_enc,
        &spec.buy_query,
        &rl_path,
        cookie_header.as_deref(),
        cpd,
        epd,
        orb_prices_div,
    ) {
        Ok(s) => s,
        Err(err) => {
            if let Some(mut stale) = lookup_cached_recipe_eval(&cache_path, &key, None) {
                let buy_basis = stale.buy_q25_div.or(stale.buy_floor_div).unwrap_or(0.0);
                let sell_basis = stale.sell_q25_div.or(stale.sell_median_div).unwrap_or(0.0);
                apply_recipe_economics(spec, &mut stale, buy_basis, sell_basis, orb_prices_div);
                return Ok(stale);
            }
            return Err(err).with_context(|| format!("fetch buy_query for recipe '{}'", spec.id));
        }
    };

    let sell_stats = match fetch_trade2_side_stats(
        &agent,
        &league_enc,
        &spec.sell_query,
        &rl_path,
        cookie_header.as_deref(),
        cpd,
        epd,
        orb_prices_div,
    ) {
        Ok(s) => s,
        Err(err) => {
            if let Some(mut stale) = lookup_cached_recipe_eval(&cache_path, &key, None) {
                let buy_basis = stale.buy_q25_div.or(stale.buy_floor_div).unwrap_or(0.0);
                let sell_basis = stale.sell_q25_div.or(stale.sell_median_div).unwrap_or(0.0);
                apply_recipe_economics(spec, &mut stale, buy_basis, sell_basis, orb_prices_div);
                return Ok(stale);
            }
            return Err(err).with_context(|| format!("fetch sell_query for recipe '{}'", spec.id));
        }
    };

    // Conservative execution prices: q25 input (resists single price-fixer) vs q25 fast-sale output
    let buy_basis = buy_stats.q25_div.or(buy_stats.floor_div).unwrap_or(0.0);
    let sell_basis = sell_stats.q25_div.or(sell_stats.median_div).unwrap_or(0.0);

    let mut eval = RecipeLiveEval {
        id: spec.id.clone(),
        slot: spec.slot.clone(),
        title: spec.title.clone(),
        league: eff_league.to_string(),
        evaluated_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        evaluated_at_epoch_s: now_epoch_secs(),
        from_cache: false,
        stale: false,
        buy_stock: buy_stats.total_stock,
        buy_sample_count: buy_stats.sample_count,
        buy_floor_div: buy_stats.floor_div,
        buy_q25_div: buy_stats.q25_div,
        buy_median_div: buy_stats.median_div,
        sell_stock: sell_stats.total_stock,
        sell_sample_count: sell_stats.sample_count,
        sell_floor_div: sell_stats.floor_div,
        sell_q25_div: sell_stats.q25_div,
        sell_median_div: sell_stats.median_div,
        buy_url: build_trade2_search_url(eff_league, &spec.buy_query),
        sell_url: build_trade2_search_url(eff_league, &spec.sell_query),
        steps: spec.steps.clone(),
        notes: spec.notes.clone(),
        tags: spec.tags.clone(),
        ..Default::default()
    };
    apply_recipe_economics(spec, &mut eval, buy_basis, sell_basis, orb_prices_div);

    let _ = save_cached_recipe_eval_atomic(&cache_path, &key, &eval);
    Ok(eval)
}

fn convert_price_to_div(
    amount: f64,
    currency: &str,
    cpd: f64,
    epd: f64,
    orb_prices_div: &HashMap<String, f64>,
) -> Option<f64> {
    if !amount.is_finite() || amount <= 0.0 {
        return None;
    }
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "div" | "d" => Some(amount),
        "chaos" | "c" => (cpd.is_finite() && cpd > 0.0).then_some(amount / cpd),
        "exalted" | "ex" | "exalt" => (epd.is_finite() && epd > 0.0).then_some(amount / epd),
        "mirror" => lookup_orb_price(orb_prices_div, "Mirror of Kalandra")
            .or_else(|| lookup_orb_price(orb_prices_div, "mirror"))
            .filter(|p| *p > 0.0)
            .map(|p| amount * p),
        other => lookup_orb_price(orb_prices_div, other)
            .filter(|p| *p > 0.0)
            .map(|p| amount * p),
    }
}

fn sorted_percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    if sorted.len() == 1 {
        return Some(round4(sorted[0]));
    }
    let idx = p.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64);
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - (lo as f64);
    Some(round4(sorted[lo] * (1.0 - frac) + sorted[hi] * frac))
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_recipes_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("craft_recipes.json")
    }

    #[test]
    fn craft_recipes_json_parses_covers_all_10_slots_and_passes_validation() {
        let path = workspace_recipes_path();
        let cat = load_recipe_catalog(&path).expect("load data/craft_recipes.json");
        assert!(
            cat.recipes.len() >= 10,
            "expected >= 10 recipes, got {}",
            cat.recipes.len()
        );

        let errs = validate_recipe_catalog(&cat);
        assert!(
            errs.is_empty(),
            "craft_recipes.json failed validation:\n{}",
            errs.join("\n")
        );

        // Verify all 10 required PoE2 1.0 slots are covered
        let slots_low: Vec<String> = cat
            .recipes
            .iter()
            .map(|r| r.slot.to_ascii_lowercase())
            .collect();
        for required in [
            "boots",
            "gloves",
            "body armour",
            "helmet",
            "amulet",
            "ring",
            "focus",
            "shield",
            "sceptre",
            "quarterstaff",
        ] {
            assert!(
                slots_low.iter().any(|s| s.contains(required)),
                "missing required slot '{required}' in slots: {slots_low:?}"
            );
        }

        // Verify both required Ring recipes are present
        let ids: HashSet<&str> = cat.recipes.iter().map(|r| r.id.as_str()).collect();
        assert!(ids.contains("breach_dual_crit_minion_ring"));
        assert!(ids.contains("unset_minion_ring"));
    }

    #[test]
    fn validator_catches_illegal_rarity_currency_lock_recombinator_and_lord_omen_on_rib() {
        let path = workspace_recipes_path();
        let mut cat = load_recipe_catalog(&path).expect("load catalog");

        // Corrupt recipe 0 with multiple violations
        cat.recipes[0].buy_query["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"] =
            serde_json::json!("any");
        cat.recipes[0].buy_query["query"]["filters"]["trade_filters"] = serde_json::json!({
            "filters": { "price": { "option": "divine", "max": 10 } }
        });
        cat.recipes[0].notes.push_str(" Avoid Recombinator.");
        cat.recipes[0].mat_costs.push(CraftRecipeMat {
            name: "Omen of the Liege".to_string(),
            qty: 1.0,
        });
        cat.recipes[0].mat_costs.push(CraftRecipeMat {
            name: "Preserved Rib".to_string(),
            qty: 1.0,
        });

        let errs = validate_recipe_catalog(&cat);
        assert!(
            errs.iter().any(|e| e.contains("rarity.option")),
            "expected rarity error in {errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("currency lock")),
            "expected divine currency lock error in {errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("recombinator")),
            "expected recombinator error in {errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("Abyssal Lord Omens")),
            "expected Lord Omen + Rib error in {errs:?}"
        );

        // Also verify k32 validator rules: misc_filters.filters.ilvl and query.name are rejected.
        let mut cat2 = load_recipe_catalog(&path).expect("load catalog");
        cat2.recipes[0].buy_query["query"]["filters"]["misc_filters"]["filters"]["ilvl"] =
            serde_json::json!({ "min": 82 });
        cat2.recipes[0].buy_query["query"]["name"] = serde_json::json!("Loath Guardian");
        let errs2 = validate_recipe_catalog(&cat2);
        assert!(
            errs2.iter().any(|e| e.contains("type_filters.filters.ilvl")),
            "misc_filters.filters.ilvl must fail validation: {errs2:?}"
        );
        assert!(
            errs2.iter().any(|e| e.contains("query.name")),
            "query.name on non-Unique must fail validation: {errs2:?}"
        );
    }

    #[test]
    fn offline_math_and_trade2_url_encoding_are_exact() {
        let path = workspace_recipes_path();
        let cat = load_recipe_catalog(&path).expect("load catalog");
        let amulet = cat
            .recipes
            .iter()
            .find(|r| r.id == "amulet_breach_minion3_to_4_spirit")
            .expect("amulet recipe");

        let mut orb_prices = HashMap::new();
        orb_prices.insert("Greater Exalted Orb".to_string(), 0.03);
        orb_prices.insert("Essence of the Breach".to_string(), 0.20);
        orb_prices.insert("Necrotic Catalyst".to_string(), 0.04);

        let ev = evaluate_recipe_offline_math(amulet, 9.0, 22.0, &orb_prices);
        // mat_cost = 0.03 + 0.20 + 34 * 0.04 = 1.59
        assert!(
            (ev.mat_cost_div - 1.59).abs() < 1e-4,
            "mat={}",
            ev.mat_cost_div
        );
        assert!(ev.missing_mat_names.is_empty());
        // total_cost = 9.0 + 1.59 = 10.59
        assert!(
            (ev.total_cost_div - 10.59).abs() < 1e-4,
            "cost={}",
            ev.total_cost_div
        );
        // expected_rev = 0.67 * 22.0 + 0.33 * (9.0 * 0.45) = 14.74 + 1.3365 = 16.0765
        assert!(
            (ev.expected_rev_div - 16.0765).abs() < 1e-4,
            "rev={}",
            ev.expected_rev_div
        );
        // expected_profit = 16.0765 - 10.59 = 5.4865
        assert!(
            (ev.expected_profit_div - 5.4865).abs() < 1e-4,
            "profit={}",
            ev.expected_profit_div
        );
        // roi = 5.4865 / 10.59 * 100 = 51.8%
        assert!((ev.roi_pct - 51.8).abs() < 0.2, "roi={}", ev.roi_pct);

        // URL encoding check
        let url = build_trade2_search_url("Conquerors of Wraeclast", &amulet.buy_query);
        assert!(url.starts_with(
            "https://www.pathofexile.com/trade2/search/poe2/Conquerors%20of%20Wraeclast?q="
        ));
        assert!(url.contains("%22securable%22"));
        assert!(url.contains("%22nonunique%22"));
        assert!(!url.contains(' '));
        assert!(!url.contains('{'));
    }

    #[test]
    fn recipe_eval_sheet_sort_and_cache_key_normalize() {
        let mut sheet = RecipeEvalSheet {
            schema_version: RECIPES_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            updated_utc: "2026-12-26T20:05:00Z".into(),
            results: vec![
                RecipeLiveEval {
                    id: "low".into(),
                    expected_profit_div: 2.0,
                    roi_pct: 80.0,
                    ..Default::default()
                },
                RecipeLiveEval {
                    id: "high".into(),
                    expected_profit_div: 12.5,
                    roi_pct: 40.0,
                    ..Default::default()
                },
            ],
        };
        sheet.sort_by_profit_desc();
        assert_eq!(sheet.results[0].id, "high");
        sheet.sort_by_roi_desc();
        assert_eq!(sheet.results[0].id, "low");
        assert_eq!(
            cache_key("Conquerors of Wraeclast", "boots_2s_i82_35ms_horror"),
            "conquerors_of_wraeclast::boots_2s_i82_35ms_horror"
        );
    }

    #[test]
    fn validator_rejects_1_0_1_essences_bloodstone_forgemarks_and_ineligible_lord_omen_bones() {
        let path = workspace_recipes_path();
        let base_cat = load_recipe_catalog(&path).expect("load catalog");

        // 1. Essence of the Sanguar / Bloodbound Essence / Corrupted Essences require crafted=false
        for mat_name in [
            "Essence of the Sanguar",
            "Bloodbound Essence",
            "Essence of Insanity",
            "Essence of Delirium",
            "Essence of Hysteria",
            "Essence of the Abyss",
        ] {
            let mut cat = base_cat.clone();
            cat.recipes[0].buy_query["query"]["filters"]["misc_filters"]["filters"]
                .as_object_mut()
                .unwrap()
                .remove("crafted");
            cat.recipes[0].mat_costs = vec![CraftRecipeMat {
                name: mat_name.into(),
                qty: 1.0,
            }];
            let errs = validate_recipe_catalog(&cat);
            assert!(
                errs.iter().any(|e| e.contains("crafted.option='false'")),
                "{mat_name} without crafted=false must fail validation: {errs:?}"
            );
        }

        // 2. Bloodstone of Sevira & base Forgemarks require fractured_item=false
        for mat_name in [
            "Bloodstone of Sevira",
            "Scarlet Hide",
            "Vermilion Gold",
            "Crimson Iron",
        ] {
            let mut cat = base_cat.clone();
            cat.recipes[0].buy_query["query"]["filters"]["misc_filters"]["filters"]
                .as_object_mut()
                .unwrap()
                .remove("fractured_item");
            cat.recipes[0].mat_costs = vec![CraftRecipeMat {
                name: mat_name.into(),
                qty: 1.0,
            }];
            let errs = validate_recipe_catalog(&cat);
            assert!(
                errs.iter()
                    .any(|e| e.contains("fractured_item.option='false'")),
                "{mat_name} without fractured_item=false must fail validation: {errs:?}"
            );
        }

        // 3. Abyssal Lord Omens + Gnawed bones or Altered Collarbone must be rejected
        for bad_bone in ["Gnawed Jawbone", "Gnawed Collarbone", "Altered Collarbone"] {
            let mut cat = base_cat.clone();
            cat.recipes[0].mat_costs = vec![
                CraftRecipeMat {
                    name: "Omen of the Sovereign".into(),
                    qty: 1.0,
                },
                CraftRecipeMat {
                    name: bad_bone.into(),
                    qty: 1.0,
                },
            ];
            let errs = validate_recipe_catalog(&cat);
            assert!(
                errs.iter().any(|e| e.contains("Abyssal Lord Omens")),
                "Lord Omen + {bad_bone} must be rejected: {errs:?}"
            );
        }
    }

    #[test]
    fn convert_price_to_div_returns_none_on_unknown_currency_and_unpriced_mirror() {
        let mut orb_prices = HashMap::new();
        assert_eq!(convert_price_to_div(5.0, "divine", 25.0, 250.0, &orb_prices), Some(5.0));
        assert_eq!(convert_price_to_div(50.0, "chaos", 25.0, 250.0, &orb_prices), Some(2.0));
        assert_eq!(convert_price_to_div(125.0, "exalted", 25.0, 250.0, &orb_prices), Some(0.5));
        assert_eq!(
            convert_price_to_div(10.0, "unknown_currency", 25.0, 250.0, &orb_prices),
            None
        );
        // Mirror with no live price in orb_prices returns None (zero hardcoded 1_000.0!)
        assert_eq!(
            convert_price_to_div(1.0, "mirror", 25.0, 250.0, &orb_prices),
            None
        );
        // Invalid cpd/epd returns None instead of silently substituting hardcoded ratios
        assert_eq!(convert_price_to_div(50.0, "chaos", 0.0, 250.0, &orb_prices), None);
        assert_eq!(convert_price_to_div(50.0, "exalted", 25.0, 0.0, &orb_prices), None);

        // Mirror priced from live orb_prices_div converts accurately
        orb_prices.insert("Mirror of Kalandra".into(), 680.0);
        assert_eq!(
            convert_price_to_div(2.0, "mirror", 25.0, 250.0, &orb_prices),
            Some(1360.0)
        );
    }
}
