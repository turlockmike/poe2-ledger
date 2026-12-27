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
