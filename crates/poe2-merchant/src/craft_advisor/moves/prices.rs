//! Live currency prices for the moves. A move whose currency has no price is skipped, never guessed.

use poe2_craft_solver::SolverPrices;

pub(super) fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

/// Look up a required currency's live Divine price from `prices` with ZERO hardcoded fallbacks.
/// If missing or non-positive, records a deduplicated warning and returns `None` so callers skip
/// the move instead of inventing fake currency costs.
pub(super) fn require_price_div(
    prices: &SolverPrices,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<f64> {
    let cpd = prices.effective_cpd();
    if !cpd.is_finite() || cpd <= 0.0 {
        return None;
    }
    if let Some(c) = prices.price_chaos(name)
        && c.is_finite()
        && c > 0.0
    {
        return Some(round_4dp(c / cpd));
    }
    let msg = format!("Live price missing for {name} — dependent move skipped");
    if !warnings.iter().any(|w| w == &msg) {
        warnings.push(msg);
    }
    None
}

/// Find the cheapest available Perfect Essence for the 2-Fractured Side Cycle from live `prices`
/// (zero hardcoded currency name/cost!).
pub(super) fn cheapest_perfect_essence_div(
    prices: &SolverPrices,
    warnings: &mut Vec<String>,
) -> Option<(&'static str, f64)> {
    const CANDIDATES: &[&str] = &[
        "Perfect Essence of Sorcery",
        "Perfect Essence of Enhancement",
        "Perfect Essence of Electricity",
        "Perfect Essence of Flames",
        "Perfect Essence of Ice",
        "Perfect Essence of Alacrity",
        "Perfect Essence of Abrasion",
        "Perfect Essence of Ruin",
        "Perfect Essence of Battle",
        "Perfect Essence of Haste",
    ];
    let cpd = prices.effective_cpd();
    if !cpd.is_finite() || cpd <= 0.0 {
        return None;
    }
    let best = CANDIDATES
        .iter()
        .filter_map(|&nm| {
            prices
                .price_chaos(nm)
                .filter(|c| c.is_finite() && *c > 0.0)
                .map(|c| (nm, round_4dp(c / cpd)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if best.is_none() {
        let msg = "Live price missing for Perfect Essences — 2-Frac Cycle skipped".to_string();
        if !warnings.iter().any(|w| w == &msg) {
            warnings.push(msg);
        }
    }
    best
}
