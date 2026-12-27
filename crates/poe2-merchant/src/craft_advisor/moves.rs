//! Pure Game-Rules & Data-Driven PoE2 1.0 Move Generator (`craft_advisor::moves`).
//!
//! Emits ONLY mechanically legal, trap-guarded PoE2 1.0 crafting moves for an item's exact
//! state, with **zero hardcoded slot/mod representative tables, zero hardcoded Lord special-cases,
//! and zero hardcoded stat-threshold keeper lists**. Every pool-based move (Exalt, Plain
//! Desecrate, Abyssal Lord Omens, Forgemark, 2-Frac Cycle, Whittle) computes exact odds directly
//! from `poe2db_1_0.json` (`Poe2Db`) + learned valuation curves (`LocalFactorModel` /
//! `ModelOverridesFile` / Stage A `mod_factors`).
//!
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::pool_eval::{
    ModOddsEntry, evaluate_lord_pool_move, evaluate_normal_pool_move,
};
use crate::craft_advisor::synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, add_horror_and_project_runes, remove_mod_and_add,
    remove_two_mods_and_add, replace_ele_res_with_chaos_res, set_catalyst_quality,
};
use crate::local_model::{LocalFactorModel, ModelOverridesFile, normalize_mod_key_and_roll};
use crate::poe2price::{Poe2PriceModFactor, project_unfinished_defences_for_poe2price};
use crate::v3_pricer::V3PriceVerdict;
use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, SLOT_AMULET, SLOT_BELT, SLOT_BODY,
    SLOT_BOOTS, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_RING, slot_category, slot_key_to_id,
};
use poe2_craft_solver::{
    ParsedItem, ParsedMod, Poe2Db, SolverPrices, compute_finishing_cost, has_unrevealed_veil,
    projected_defences, state_from_parsed,
};

/// Zero-call (`0.001ms`) local multiplicative algebra using Stage A `poe2price -m` per-mod
/// multipliers (`mod_factors`), eliminating redundant HTTP calls on pure miss/removal branches
/// and sibling multi-removal permutations (`Essence of the Breach`, `Essence of Horror`).
#[derive(Clone, Debug, PartialEq)]
pub enum OutcomeAlgebra {
    /// Pure miss or removal replacing an existing mod with neutral filler:
    /// `val = (root_unified / removed_factor.clamp(0.5, 25.0)).min(root_unified * 1.15)`.
    RemoveModFactor { removed_factor: f64 },
    /// Derived from a sibling anchor outcome at `anchor_outcome_idx` in the SAME `CandidateMove`
    /// that removes a weaker mod (`anchor_removed_factor`) while this branch removes a different
    /// mod (`this_removed_factor`):
    /// `gross_val = anchor_gross_val * (anchor_removed_factor / this_removed_factor)`.
    RelativeToAnchor {
        anchor_outcome_idx: usize,
        anchor_removed_factor: f64,
        this_removed_factor: f64,
    },
}

/// Normalize a PoE2 modifier text into a number-agnostic lowercase template for matching against
/// Stage A `poe2price -m` `mod_factors`.
fn normalize_mod_for_factor_match(raw: &str) -> String {
    let stripped = crate::craft_advisor::synth::strip_inline_roll_ranges(raw);
    let mut low = stripped.to_ascii_lowercase();
    for tag in [
        "(fractured)",
        "(crafted)",
        "(desecrated)",
        "(implicit)",
        "(local)",
        "(rune)",
        "(enchant)",
    ] {
        if low.contains(tag) {
            low = low.replace(tag, "");
        }
    }
    let mut out = String::with_capacity(low.len());
    let bytes = low.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            || ((bytes[i] == b'+' || bytes[i] == b'-')
                && i + 1 < bytes.len()
                && bytes[i + 1].is_ascii_digit())
        {
            if bytes[i] == b'+' || bytes[i] == b'-' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            out.push('#');
        } else if let Some(ch) = low[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Look up the multiplicative price factor for `mod_text` from Stage A `poe2price -m`
/// `mod_factors` (clamped to `[0.5, 25.0]`). Handles semicolon-duplicated factor lines emitted by
/// `poe2price -m` (e.g. `"+44 to Spirit; +44 to Spirit"`). Returns `None` if no match exists.
pub fn lookup_mod_factor(mod_text: &str, factors: &[Poe2PriceModFactor]) -> Option<f64> {
    if factors.is_empty() || mod_text.trim().is_empty() {
        return None;
    }
    let target_tmpl = normalize_mod_for_factor_match(mod_text);
    if target_tmpl.is_empty() {
        return None;
    }

    let mut concrete_prod = 1.0f64;
    let mut concrete_hits = 0u32;
    for f in factors {
        if !f.factor.is_finite() || f.factor <= 0.0 || f.text.trim().is_empty() {
            continue;
        }
        if f.text.trim().starts_with("pseudo_") {
            continue;
        }
        let matches = f
            .text
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .any(|seg| normalize_mod_for_factor_match(seg) == target_tmpl);
        if matches {
            concrete_prod *= f.factor;
            concrete_hits += 1;
        }
    }
    if concrete_hits > 0 {
        return Some(concrete_prod.clamp(0.5, 25.0));
    }

    let pseudo_key: Option<&str> =
        if target_tmpl.contains("to fire resistance") && !target_tmpl.contains("minions") {
            Some("pseudo_total_fire_resistance")
        } else if target_tmpl.contains("to cold resistance") && !target_tmpl.contains("minions") {
            Some("pseudo_total_cold_resistance")
        } else if target_tmpl.contains("to lightning resistance")
            && !target_tmpl.contains("minions")
        {
            Some("pseudo_total_lightning_resistance")
        } else if target_tmpl.contains("to chaos resistance") && !target_tmpl.contains("minions") {
            Some("pseudo_total_chaos_resistance")
        } else if target_tmpl.contains("all elemental resistances")
            && !target_tmpl.contains("minions")
        {
            Some("pseudo_total_elemental_resistance")
        } else if target_tmpl.contains("to maximum life") && !target_tmpl.contains("minions") {
            Some("pseudo_total_life")
        } else if target_tmpl.contains("increased movement speed")
            && !target_tmpl.contains("minions")
        {
            Some("pseudo_increased_movement_speed")
        } else {
            None
        };

    if let Some(pk) = pseudo_key {
        for f in factors {
            if f.factor.is_finite() && f.factor > 0.0 && f.text.trim().eq_ignore_ascii_case(pk) {
                return Some(f.factor.clamp(0.5, 25.0));
            }
        }
    }
    None
}

/// Data-driven value multiplier for an equipped modifier `m`:
/// 1. Stage A `poe2price -m` per-mod factor (when available),
/// 2. Learned `LocalFactorModel` / `model_overrides.json` curve multiplier for `(slot, mod_key, roll)`,
/// 3. Neutral `1.0` when unseen.
fn mod_value_multiplier(
    m: &ParsedMod,
    parsed: &ParsedItem,
    mod_factors: &[Poe2PriceModFactor],
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
) -> f64 {
    let slot_key = &parsed.slot_key;
    if let Some(f) = lookup_mod_factor(&m.text, mod_factors) {
        return f;
    }
    let mut prod = 1.0_f64;
    let mut hits = 0u32;
    for part in m.text.split(" + ") {
        let (mk, roll) = normalize_mod_key_and_roll(part);
        if !mk.is_empty() {
            // On armour/focus/shield slots where local ES/AR/EV prefixes are consolidated into
            // the header defence curve (`Energy Shield: #` / `Armour: #` / `Evasion Rating: #`)
            // to avoid double-counting, derive this affix's true marginal keeper factor directly
            // from the full local model (including numeric synergy cliffs) BEFORE cross-slot
            // fallback (otherwise Ring/Amulet flat ES curves pollute Body Armour flat ES!).
            let low = mk.to_ascii_lowercase();
            let is_local_def = !low.contains("minions")
                && !low.contains("recharge")
                && !low.contains("delay");
            let is_es_mod = is_local_def
                && (low == "+# to maximum energy shield"
                    || low == "#% increased energy shield"
                    || low.contains("increased armour and energy shield")
                    || low.contains("increased evasion and energy shield"));
            let is_ar_mod = is_local_def
                && (low == "+# to armour"
                    || low == "#% increased armour"
                    || low.contains("increased armour and evasion"));
            let is_ev_mod = is_local_def
                && (low == "+# to evasion rating" || low == "#% increased evasion rating");
            let has_explicit_slot_ov = overrides
                .mod_mult_overrides
                .get(slot_key)
                .is_some_and(|sm| sm.contains_key(&mk));
            if !has_explicit_slot_ov
                && ((is_es_mod && parsed.energy_shield > 0)
                    || (is_ar_mod && parsed.armour > 0)
                    || (is_ev_mod && parsed.evasion > 0))
            {
                let (st, meta) = state_from_parsed(parsed);
                let (proj_es, proj_ev, proj_ar) = projected_defences(&st, &meta, false);
                let mut full_p = parsed.clone();
                full_p.energy_shield = proj_es.max(parsed.energy_shield);
                full_p.evasion = proj_ev.max(parsed.evasion);
                full_p.armour = proj_ar.max(parsed.armour);
                let mut red_p = full_p.clone();
                if is_es_mod {
                    red_p.energy_shield = ((full_p.energy_shield as f64) * 0.65).round() as i32;
                }
                if is_ar_mod {
                    red_p.armour = ((full_p.armour as f64) * 0.65).round() as i32;
                }
                if is_ev_mod {
                    red_p.evasion = ((full_p.evasion as f64) * 0.65).round() as i32;
                }
                let full_v = model.predict_item_local(
                    overrides,
                    slot_key,
                    &parsed.base_type,
                    "",
                    &full_p,
                    300.0,
                );
                let red_v = model.predict_item_local(
                    overrides,
                    slot_key,
                    &parsed.base_type,
                    "",
                    &red_p,
                    300.0,
                );
                if full_v.price_ex > 0.0 && red_v.price_ex > 0.0 {
                    let ratio = (full_v.price_ex / red_v.price_ex).clamp(1.0, 25.0);
                    prod *= ratio;
                    hits += 1;
                    continue;
                }
            }
            if let Some(lm) = model.lookup_learned_mod_mult(overrides, slot_key, &mk, roll) {
                prod *= lm;
                hits += 1;
            }
        }
    }
    if hits > 0 {
        prod.clamp(0.5, 25.0)
    } else {
        1.0
    }
}

/// One concrete branch outcome emitted by the move generator before batch pricing.
#[derive(Clone, Debug)]
pub struct CandidateOutcome {
    pub label: String,
    pub prob: f64,
    pub is_hit: bool,
    /// Concrete synthesized item text to price via `poe2price -m`.
    /// `None` reuses the root item's unified value (`STOP` / `UNVEIL`).
    pub synthesized_text: Option<String>,
    /// Extra finishing cost (e.g., Catalysts or Q20+Iron Runes applied on this outcome)
    /// deducted from this branch's outcome value.
    pub extra_cost_div: f64,
    /// Optional fixed Divine value override (e.g. `0.0` for `Vendor for Gold`).
    pub fixed_value_div: Option<f64>,
    /// Optional zero-call `mod_factors` algebraic derivation (`0.001ms`, skips network batch).
    pub algebra: Option<OutcomeAlgebra>,
}

/// One candidate crafting move ready for batch outcome pricing in [`crate::craft_advisor::eval`].
#[derive(Clone, Debug)]
pub struct CandidateMove {
    pub move_id: String,
    pub short_name: String,
    pub action_label: String,
    pub badge: String,
    pub target_slot: String,
    pub target_mod: String,
    pub cost_div: f64,
    /// Zero-downside moves (`STOP`, `UNVEIL`, `FINISH`, open-slot `DESECRATE`/`EXALT`,
    /// `VOID FLUX`) only need `net_div >= min_craft_net_div.max(0.05)` instead of the
    /// `0.10 * downside` hurdle.
    pub is_zero_risk: bool,
    pub outcomes: Vec<CandidateOutcome>,
    pub plan_steps: Vec<String>,
    /// Exact top per-modifier pick probabilities computed straight from `poe2db_1_0.json`.
    pub top_mod_odds: Vec<ModOddsEntry>,
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

/// Look up a required currency's live Divine price from `prices` with ZERO hardcoded fallbacks.
/// If missing or non-positive, records a deduplicated warning and returns `None` so callers skip
/// the move instead of inventing fake currency costs.
fn require_price_div(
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
fn cheapest_perfect_essence_div(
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

fn first_number(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = text[start..i].parse::<f64>() {
                return v;
            }
        }
        i += 1;
    }
    0.0
}

fn short_mod_snippet(text: &str) -> String {
    let clean = crate::craft_advisor::synth::strip_inline_roll_ranges(text);
    let first = clean.split(" + ").next().unwrap_or(&clean).trim();
    if first.chars().count() <= 42 {
        first.to_string()
    } else {
        let head: String = first.chars().take(39).collect();
        format!("{head}...")
    }
}

fn format_top_odds_line(pool_size: usize, odds: &[ModOddsEntry]) -> Option<String> {
    if odds.is_empty() {
        return None;
    }
    let parts: Vec<String> = odds
        .iter()
        .take(4)
        .map(|o| format!("{} ({:.1}%)", short_mod_snippet(&o.mod_text), o.prob * 100.0))
        .collect();
    Some(format!(
        "Exact poe2db pool ({pool_size} mods): {}",
        parts.join(" · ")
    ))
}

/// True when `parsed` exhibits the PoE2 Combined Hybrid `%ES` game-mechanic trap (`> 100%`
/// explicit `%ES` on Gloves/Boots/Helmet/Focus, or `> 110%` on Body Armour), where a single
/// `%ES` line is a merged hybrid+pure mod and `Incurable Hide` risks bricking both.
pub fn is_combined_hybrid_es_trap(parsed: &ParsedItem) -> bool {
    let slot_id = slot_key_to_id(&parsed.slot_key);
    if !matches!(
        slot_id,
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_BODY | SLOT_FOCUS
    ) {
        return false;
    }
    let threshold = if slot_id == SLOT_BODY { 110.0 } else { 100.0 };
    let mut total_explicit_pct_es = 0.0f64;
    for m in &parsed.mods {
        let low = m.text.to_ascii_lowercase();
        if low.contains("bonded:") || low.contains("(rune)") || low.contains("minions") {
            continue;
        }
        if low.contains("% increased energy shield")
            || (low.contains("increased")
                && low.contains("energy shield")
                && !low.contains("recharge"))
        {
            let v = first_number(&low);
            if v > threshold {
                return true;
            }
            total_explicit_pct_es += v;
        }
    }
    total_explicit_pct_es > threshold
}

/// Game-rule check for Void Flux eligibility: explicit non-fractured, non-crafted, non-desecrated
/// single Elemental Resistance suffix.
fn is_single_ele_res_suffix(m: &ParsedMod) -> bool {
    if m.side != "suffix" || m.fractured || m.crafted || m.desecrated {
        return false;
    }
    let low = m.text.to_ascii_lowercase();
    if low.contains("minions") || low.contains("all elemental") || low.contains("chaos") {
        return false;
    }
    low.contains("to fire resistance")
        || low.contains("to cold resistance")
        || low.contains("to lightning resistance")
}

/// Game-rule check for Void Flux: item must have zero explicit Chaos Resistance.
fn has_explicit_chaos_res(parsed: &ParsedItem) -> bool {
    parsed.mods.iter().any(|m| {
        let low = m.text.to_ascii_lowercase();
        !low.contains("minions") && low.contains("to chaos resistance")
    })
}

fn has_horror_mod(parsed: &ParsedItem) -> bool {
    parsed.mods.iter().any(|m| {
        let low = m.text.to_ascii_lowercase();
        low.contains("effect of socketed augment") || low.contains("effect of socketed items")
    })
}

fn has_max_quality_mod(parsed: &ParsedItem) -> bool {
    parsed
        .mods
        .iter()
        .any(|m| m.text.to_ascii_lowercase().contains("to maximum quality"))
}

fn is_breach_ring(parsed: &ParsedItem) -> bool {
    parsed
        .base_type
        .to_ascii_lowercase()
        .contains("breach ring")
}

/// Game-rule check: detect the best PoE2 1.0 Catalyst family for a Ring or Amulet directly from
/// the item's actual modifiers (`ImplicitTags` / catalyst categories), returning
/// `(catalyst_name, catalyst_quality_kind, target_q, label)`.
fn detect_jewellery_catalyst_plan(
    parsed: &ParsedItem,
    slot_id: u8,
    will_have_max_q20: bool,
) -> Option<(&'static str, &'static str, u8, String)> {
    let breach_base = is_breach_ring(parsed);
    let max_q: u8 = if breach_base && will_have_max_q20 {
        60
    } else if breach_base || will_have_max_q20 {
        40
    } else {
        20
    };

    if slot_id == SLOT_AMULET {
        // PoE2 1.0.1 Mods.datc64 ImplicitTags: +3 Minion / +3 Spell / +3 Melee reach +4 at Q34%.
        // (+3 Projectile & +3 Trap have empty ImplicitTags and cannot be scaled by any Catalyst!)
        for m in &parsed.mods {
            let low = m.text.to_ascii_lowercase();
            if low.contains("level of all ") && low.contains(" skills") && first_number(&low) >= 3.0
            {
                let target_q = if will_have_max_q20 { 34 } else { 20 };
                if low.contains("minion") {
                    return Some((
                        "Necrotic Catalyst",
                        "Minion Modifiers",
                        target_q,
                        format!("Q{target_q}% Necrotic Catalyst"),
                    ));
                }
                if low.contains("spell") {
                    return Some((
                        "Sibilant Catalyst",
                        "Caster Modifiers",
                        target_q,
                        format!("Q{target_q}% Sibilant Catalyst"),
                    ));
                }
                if low.contains("melee") {
                    return Some((
                        "Reaver Catalyst",
                        "Attack Modifiers",
                        target_q,
                        format!("Q{target_q}% Reaver Catalyst"),
                    ));
                }
            }
        }
        if will_have_max_q20 {
            return Some((
                "Carapace Catalyst",
                "Defence Modifiers",
                max_q,
                format!("Q{max_q}% Carapace Catalyst"),
            ));
        }
        return None;
    }

    if slot_id == SLOT_RING {
        // Pick the Catalyst matching the highest count of scalable modifiers on this Ring!
        let mut counts: [(&'static str, &'static str, usize); 5] = [
            ("Necrotic Catalyst", "Minion Modifiers", 0),
            ("Reaver Catalyst", "Attack Modifiers", 0),
            ("Flesh Catalyst", "Life Modifiers", 0),
            ("Chayula's Catalyst", "Chaos Modifiers", 0),
            ("Adaptive Catalyst", "Attribute Modifiers", 0),
        ];
        for m in &parsed.mods {
            let low = m.text.to_ascii_lowercase();
            if low.contains("minion") && !low.contains("melee splash") {
                counts[0].2 += 1;
            }
            if low.contains("to attacks") || low.contains("attack speed") {
                counts[1].2 += 1;
            }
            if low.contains("to maximum life") && !low.contains("minion") {
                counts[2].2 += 1;
            }
            if low.contains("chaos") && !low.contains("minion") {
                counts[3].2 += 1;
            }
            if low.contains("to strength")
                || low.contains("to dexterity")
                || low.contains("to intelligence")
                || low.contains("to all attributes")
            {
                counts[4].2 += 1;
            }
        }
        let best = counts.into_iter().max_by_key(|c| c.2)?;
        if best.2 >= 2 || (will_have_max_q20 && best.2 >= 1) {
            return Some((best.0, best.1, max_q, format!("Q{max_q}% {}", best.0)));
        }
    }

    None
}

fn slot_bone_name(cat: u8) -> &'static str {
    match cat {
        CAT_ARMOUR => "Preserved Rib",
        CAT_JEWELLERY => "Preserved Collarbone",
        CAT_WEAPON | CAT_QUIVER => "Preserved Jawbone",
        _ => "Preserved Cranium",
    }
}

fn slot_forgemark_name(slot_id: u8, prices: &SolverPrices) -> &'static str {
    match slot_category(slot_id) {
        CAT_ARMOUR => "Incurable Hide",
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices
                    .price_chaos("Incurable Hide")
                    .unwrap_or(f64::INFINITY);
                let gold = prices.price_chaos("Auric Gold").unwrap_or(f64::INFINITY);
                if hide <= gold {
                    "Incurable Hide"
                } else {
                    "Auric Gold"
                }
            } else {
                "Auric Gold"
            }
        }
        CAT_WEAPON | CAT_QUIVER => "Sanguine Iron",
        _ => "Raw Bloodstone",
    }
}

fn slot_num_label(parsed: &ParsedItem, mod_idx: usize) -> String {
    let Some(target) = parsed.mods.get(mod_idx) else {
        return String::new();
    };
    let mut ordinal = 0u8;
    for (i, m) in parsed.mods.iter().enumerate() {
        if m.side == target.side {
            ordinal += 1;
            if i == mod_idx {
                let prefix = if target.side == "prefix" { "P" } else { "S" };
                return format!("{prefix}{ordinal}");
            }
        }
    }
    String::new()
}

/// Generate all mechanically legal, pure-data candidate crafting moves using the live learned
/// [`LocalFactorModel`] and [`ModelOverridesFile`] alongside [`Poe2Db`].
pub fn generate_candidate_moves(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    pricing: &V3PriceVerdict,
) -> (Vec<CandidateMove>, Vec<String>) {
    generate_candidate_moves_with_model(
        parsed,
        item_text,
        pdb,
        prices,
        pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    )
}

/// Full data-driven candidate move generator backed by `Poe2Db` (`poe2db_1_0.json`) +
/// `LocalFactorModel` + `ModelOverridesFile`.
#[allow(clippy::too_many_arguments)]
pub fn generate_candidate_moves_with_model(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    pricing: &V3PriceVerdict,
    local_model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
) -> (Vec<CandidateMove>, Vec<String>) {
    let mut moves: Vec<CandidateMove> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mod_factors: &[Poe2PriceModFactor] = pricing
        .ml_estimate
        .as_ref()
        .map(|e| e.mod_factors.as_slice())
        .unwrap_or(&[]);
    let root_div = pricing.fair_div.max(0.01);

    // Always include baseline `STOP & Sell As-Is`
    moves.push(CandidateMove {
        move_id: "stop".to_string(),
        short_name: "Sell As-Is".to_string(),
        action_label: "STOP & Sell As-Is".to_string(),
        badge: "STOP".to_string(),
        target_slot: String::new(),
        target_mod: String::new(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome {
            label: "Sell item as-is".to_string(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: None,
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        plan_steps: vec!["List item directly at fair/fast Trade2 price".to_string()],
        top_mod_odds: Vec::new(),
    });

    let is_unique = parsed.rarity.eq_ignore_ascii_case("Unique");
    if parsed.corrupted || is_unique {
        if parsed.corrupted {
            warnings.push(format!(
                "Item is {} — crafting locked; sell as-is.",
                parsed.lock_reason.as_deref().unwrap_or("Corrupted")
            ));
        }
        return (moves, warnings);
    }

    let (root, meta) = state_from_parsed(parsed);
    let slot_id = meta.slot_id;
    let cat = slot_category(slot_id);
    let (max_p, max_s) = meta.max_ps();
    let p_indices: Vec<usize> = parsed
        .mods
        .iter()
        .enumerate()
        .filter(|(_, m)| m.side == "prefix")
        .map(|(i, _)| i)
        .collect();
    let s_indices: Vec<usize> = parsed
        .mods
        .iter()
        .enumerate()
        .filter(|(_, m)| m.side == "suffix")
        .map(|(i, _)| i)
        .collect();
    let p_cnt = p_indices.len() as u8;
    let s_cnt = s_indices.len() as u8;
    let open_p = max_p.saturating_sub(p_cnt);
    let open_s = max_s.saturating_sub(s_cnt);

    let unfrac_p: Vec<usize> = p_indices
        .iter()
        .copied()
        .filter(|&i| !parsed.mods[i].fractured)
        .collect();
    let unfrac_s: Vec<usize> = s_indices
        .iter()
        .copied()
        .filter(|&i| !parsed.mods[i].fractured)
        .collect();

    let crafted_cap = root.eff_crafted_mod_cap(&meta);
    let crafted_cnt = parsed.mods.iter().filter(|m| m.crafted).count() as u8;
    let is_crafted_full = crafted_cnt >= crafted_cap;
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    let is_desecrated = parsed.mods.iter().any(|m| m.desecrated);
    let has_veiled = has_unrevealed_veil(item_text);
    let is_rare = parsed.rarity.eq_ignore_ascii_case("Rare");

    if has_veiled {
        let low_txt = item_text.to_ascii_lowercase();
        let is_forgemark_veil = low_txt.contains("forgemark") || low_txt.contains("bloodmark");
        let (short_name, action_label, step1) = if is_forgemark_veil {
            (
                "Reveal Forgemark".to_string(),
                "Reveal Forgemark at Reforging Bench".to_string(),
                "Take item to Reforging Bench and reveal Forgemark before further crafting"
                    .to_string(),
            )
        } else {
            (
                "Unveil at Well (F8)".to_string(),
                "Unveil at Well of Souls (press F8 to rank choices)".to_string(),
                "Open Well of Souls and press F8 to rank the 3 unveil options".to_string(),
            )
        };
        moves.push(CandidateMove {
            move_id: "unveil_required".to_string(),
            short_name,
            action_label: action_label.clone(),
            badge: "UNVEIL".to_string(),
            target_slot: "Veiled".to_string(),
            target_mod: "Unrevealed modifier".to_string(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: action_label,
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![step1],
            top_mod_odds: Vec::new(),
        });
        warnings.push("Item holds an unrevealed modifier — unveil at the Well of Souls / Reforging Bench before crafting.".to_string());
    }

    let combined_es_trap = is_combined_hybrid_es_trap(parsed);
    if combined_es_trap {
        warnings.push("Combined Hybrid %ES (>100% / >110% chest) detected — Incurable Hide blocked to prevent bricking merged %ES.".to_string());
    }

    // -----------------------------------------------------------------------
    // 1. Zero-risk Finish: Q20 + Greater Iron Runes (only if Q < 20 or empty sockets)
    // -----------------------------------------------------------------------
    if let Some(proj_text) = project_unfinished_defences_for_poe2price(item_text, parsed) {
        let fin = compute_finishing_cost(&meta, prices);
        if fin.total_div.is_finite() && fin.total_div > 0.0 {
            let cost_div = round_4dp(fin.total_div);
            let should_emit = pricing
                .projected_ml_div
                .is_none_or(|proj_ml| proj_ml > pricing.as_is_ml_div + cost_div)
                || pricing.as_is_ml_div <= 0.0;
            if should_emit {
                let obs = parsed.energy_shield.max(parsed.evasion).max(parsed.armour);
                let proj_es = pricing.projected_es.unwrap_or(obs);
                let label = if proj_es > parsed.energy_shield && parsed.energy_shield > 0 {
                    format!(
                        "Q20 + Greater Iron Runes ({} -> {} ES)",
                        parsed.energy_shield, proj_es
                    )
                } else {
                    "Q20 + Greater Iron Runes".to_string()
                };
                moves.push(CandidateMove {
                    move_id: "finish_q20_iron".to_string(),
                    short_name: "Q20 + Iron Runes".to_string(),
                    action_label: format!("Finish: {label}"),
                    badge: "FINISH".to_string(),
                    target_slot: "Header".to_string(),
                    target_mod: label.clone(),
                    cost_div,
                    is_zero_risk: true,
                    outcomes: vec![CandidateOutcome {
                        label,
                        prob: 1.0,
                        is_hit: true,
                        synthesized_text: Some(proj_text),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    }],
                    plan_steps: vec![
                        "Apply Armourer's Scraps / Whetstones to Q20%".to_string(),
                        "Socket Greater Iron Runes into empty sockets and list".to_string(),
                    ],
                    top_mod_odds: Vec::new(),
                });
            }
        }
    }

    // -----------------------------------------------------------------------
    // 2. Zero-risk Finish: Catalyse & List (Amulets & Rings)
    // -----------------------------------------------------------------------
    if is_rare
        && !has_veiled
        && let Some((cat_name, cat_kind, target_q, label)) =
            detect_jewellery_catalyst_plan(parsed, slot_id, has_max_quality_mod(parsed))
        && parsed.quality < target_q
        && let Some(unit_div) = require_price_div(prices, cat_name, &mut warnings)
    {
        let missing_q = target_q.saturating_sub(parsed.quality) as f64;
        let cost_div = round_4dp(missing_q * unit_div);
        let synth_txt = set_catalyst_quality(item_text, parsed, target_q, cat_kind);
        moves.push(CandidateMove {
            move_id: "finish_catalyse".to_string(),
            short_name: format!("Catalyse Q{target_q}%"),
            action_label: format!("Finish: {label}"),
            badge: "FINISH".to_string(),
            target_slot: "Quality".to_string(),
            target_mod: label.clone(),
            cost_div,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: label.clone(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some(synth_txt),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![
                format!("Apply ~{}x {cat_name} to reach Q{target_q}%", missing_q as u32),
                "List catalyzed finished item on Trade2".to_string(),
            ],
            top_mod_odds: Vec::new(),
        });
    }

    if !is_rare || has_veiled {
        return (moves, warnings);
    }

    // -----------------------------------------------------------------------
    // 3. Void Flux (Ele Res -> same-tier Chaos Res when explicit_chaos_res == 0)
    // -----------------------------------------------------------------------
    if !has_explicit_chaos_res(parsed) {
        let ele_res_indices: Vec<usize> = parsed
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| is_single_ele_res_suffix(m))
            .map(|(i, _)| i)
            .collect();
        if !ele_res_indices.is_empty()
            && let Some(flux_div) = require_price_div(prices, "Void Flux", &mut warnings)
        {
            let k = ele_res_indices.len() as f64;
            let mut outcomes = Vec::with_capacity(ele_res_indices.len());
            for &ri in &ele_res_indices {
                let m = &parsed.mods[ri];
                let chaos_pct = crate::craft_advisor::synth::void_flux_chaos_res_pct(m);
                let synth_txt = replace_ele_res_with_chaos_res(item_text, parsed, ri);
                outcomes.push(CandidateOutcome {
                    label: format!(
                        "{} -> +{chaos_pct}% Chaos Res",
                        short_mod_snippet(&m.text)
                    ),
                    prob: 1.0 / k,
                    is_hit: true,
                    synthesized_text: Some(synth_txt),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                });
            }
            let first_slot = slot_num_label(parsed, ele_res_indices[0]);
            let first_txt = short_mod_snippet(&parsed.mods[ele_res_indices[0]].text);
            moves.push(CandidateMove {
                move_id: "void_flux".to_string(),
                short_name: "Void Flux".to_string(),
                action_label: "Void Flux (Ele Res -> Same-Tier Chaos Res)".to_string(),
                badge: "FLUX".to_string(),
                target_slot: first_slot,
                target_mod: first_txt,
                cost_div: flux_div,
                // Void Flux can lower value if Ele Res was more valuable than Chaos Res -> let EV/downside decide!
                is_zero_risk: false,
                outcomes,
                plan_steps: vec![
                    "Apply Void Flux to convert an explicit Elemental Resistance to same-tier Chaos Resistance".to_string(),
                ],
                top_mod_odds: Vec::new(),
            });
        }
    }

    // -----------------------------------------------------------------------
    // 4. Essence of the Breach (+ Sinistral Crystallisation ONLY if prefixes < max_p)
    //    Verified PoE2 1.0 game rule: legal on Rings & Amulets even when already Fractured as
    //    long as crafted cap is open and >= 1 unfractured prefix exists.
    // -----------------------------------------------------------------------
    if !is_crafted_full
        && !has_max_quality_mod(parsed)
        && matches!(slot_id, SLOT_RING | SLOT_AMULET)
        && !unfrac_p.is_empty()
        && let Some((cat_name, cat_kind, target_q, tgt_lbl)) =
            detect_jewellery_catalyst_plan(parsed, slot_id, true)
    {
        let need_sin_cryst = p_cnt < max_p && !unfrac_s.is_empty();
        let breach_div_opt = require_price_div(prices, "Essence of the Breach", &mut warnings);
        let omen_div_opt = if need_sin_cryst {
            require_price_div(prices, "Omen of Sinistral Crystallisation", &mut warnings)
        } else {
            Some(0.0)
        };
        let cat_unit_div_opt = require_price_div(prices, cat_name, &mut warnings);
        if let (Some(breach_div), Some(omen_div), Some(cat_unit_div)) =
            (breach_div_opt, omen_div_opt, cat_unit_div_opt)
        {
            let missing_q = target_q.saturating_sub(parsed.quality) as f64;
            let cat_cost_div = round_4dp(missing_q * cat_unit_div);
            let k = unfrac_p.len() as f64;

            let p_factors: Vec<f64> = unfrac_p
                .iter()
                .map(|&pi| {
                    mod_value_multiplier(
                        &parsed.mods[pi],
                        parsed,
                        mod_factors,
                        local_model,
                        overrides,
                    )
                })
                .collect();
            let use_anchor_algebra = !mod_factors.is_empty() && unfrac_p.len() >= 2;
            let anchor_pos = p_factors
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            let anchor_factor = p_factors.get(anchor_pos).copied().unwrap_or(1.0);

            let mut outcomes = Vec::with_capacity(unfrac_p.len());
            for (pos, &pi) in unfrac_p.iter().enumerate() {
                let removed = &parsed.mods[pi];
                let step1 = remove_mod_and_add(
                    item_text,
                    parsed,
                    Some(pi),
                    Some(BREACH_MAX_QUALITY_MOD_TEXT),
                    true,
                    true,
                    false,
                );
                let finished_text = match poe2_craft_solver::parse_poe2_item(&step1, pdb) {
                    Ok(p1) => set_catalyst_quality(&step1, &p1, target_q, cat_kind),
                    Err(_) => step1,
                };
                let kept_desc: Vec<String> = p_indices
                    .iter()
                    .copied()
                    .filter(|&j| j != pi)
                    .map(|j| short_mod_snippet(&parsed.mods[j].text))
                    .collect();
                let is_hit = p_factors[pos] <= 1.25;
                let label = if kept_desc.is_empty() {
                    format!(
                        "Breach deletes {} -> {tgt_lbl}",
                        short_mod_snippet(&removed.text)
                    )
                } else {
                    format!(
                        "Breach deletes {} (keeps {} -> Q{target_q})",
                        short_mod_snippet(&removed.text),
                        kept_desc.join(" + ")
                    )
                };
                let algebra = if use_anchor_algebra && pos != anchor_pos {
                    Some(OutcomeAlgebra::RelativeToAnchor {
                        anchor_outcome_idx: anchor_pos,
                        anchor_removed_factor: anchor_factor,
                        this_removed_factor: p_factors[pos],
                    })
                } else {
                    None
                };
                outcomes.push(CandidateOutcome {
                    label,
                    prob: 1.0 / k,
                    is_hit,
                    synthesized_text: Some(finished_text),
                    extra_cost_div: cat_cost_div,
                    fixed_value_div: None,
                    algebra,
                });
            }

            let (short_name, action_label, step1_txt) = if need_sin_cryst {
                (
                    "Sinistral Cryst + Breach".to_string(),
                    "Omen of Sinistral Crystallisation + Essence of the Breach".to_string(),
                    "Activate Omen of Sinistral Crystallisation so Breach removes a Prefix (protects Suffixes)".to_string(),
                )
            } else {
                (
                    "Essence of the Breach".to_string(),
                    "Essence of the Breach (0 Omen — 3/3 Prefixes full)".to_string(),
                    "Apply Essence of the Breach directly (3/3 Prefixes full -> 0 Omen needed)"
                        .to_string(),
                )
            };

            moves.push(CandidateMove {
                move_id: "essence_breach".to_string(),
                short_name,
                action_label,
                badge: "BREACH".to_string(),
                target_slot: if unfrac_p.len() == 1 {
                    slot_num_label(parsed, unfrac_p[0])
                } else {
                    "RAND_P".to_string()
                },
                target_mod: format!(
                    "Removes 1 of {} unfractured Prefix{} -> +20% Max Quality",
                    unfrac_p.len(),
                    if unfrac_p.len() == 1 { "" } else { "es" }
                ),
                cost_div: round_4dp(breach_div + omen_div),
                is_zero_risk: unfrac_p.len() == 1 && p_factors[0] <= 1.15,
                outcomes,
                plan_steps: vec![
                    step1_txt,
                    format!(
                        "Apply ~{}x {cat_name} to reach Q{target_q}% ({tgt_lbl})",
                        missing_q as u32
                    ),
                ],
                top_mod_odds: Vec::new(),
            });
        }
    }

    // -----------------------------------------------------------------------
    // 5. Essence of Horror (+ Dextral Crystallisation ONLY if suffixes < max_s)
    // -----------------------------------------------------------------------
    if !is_crafted_full
        && !has_horror_mod(parsed)
        && parsed.sockets >= 2
        && matches!(slot_id, SLOT_GLOVES | SLOT_BOOTS | SLOT_HELMET)
        && !unfrac_s.is_empty()
    {
        let need_dex_cryst = s_cnt < max_s && !unfrac_p.is_empty();
        let horror_div_opt = require_price_div(prices, "Essence of Horror", &mut warnings);
        let omen_div_opt = if need_dex_cryst {
            require_price_div(prices, "Omen of Dextral Crystallisation", &mut warnings)
        } else {
            Some(0.0)
        };
        if let (Some(horror_div), Some(omen_div)) = (horror_div_opt, omen_div_opt) {
            let fin = compute_finishing_cost(&meta, prices);
            let rune_finish_div = round_4dp(fin.total_div);
            let k = unfrac_s.len() as f64;

            let s_factors: Vec<f64> = unfrac_s
                .iter()
                .map(|&si| {
                    mod_value_multiplier(
                        &parsed.mods[si],
                        parsed,
                        mod_factors,
                        local_model,
                        overrides,
                    )
                })
                .collect();
            let use_anchor_algebra = !mod_factors.is_empty() && unfrac_s.len() >= 2;
            let anchor_pos = s_factors
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            let anchor_factor = s_factors.get(anchor_pos).copied().unwrap_or(1.0);

            let mut outcomes = Vec::with_capacity(unfrac_s.len());
            for (pos, &si) in unfrac_s.iter().enumerate() {
                let removed = &parsed.mods[si];
                let synth_txt = add_horror_and_project_runes(item_text, parsed, Some(si));
                let is_hit = s_factors[pos] <= 1.25;
                let kept_s: Vec<String> = s_indices
                    .iter()
                    .copied()
                    .filter(|&j| j != si)
                    .map(|j| short_mod_snippet(&parsed.mods[j].text))
                    .collect();
                let label = if kept_s.is_empty() {
                    format!(
                        "Horror deletes {} (Q20 + 2x Iron)",
                        short_mod_snippet(&removed.text)
                    )
                } else {
                    format!(
                        "Horror deletes {} (keeps {})",
                        short_mod_snippet(&removed.text),
                        kept_s.join(" + ")
                    )
                };
                let algebra = if use_anchor_algebra && pos != anchor_pos {
                    Some(OutcomeAlgebra::RelativeToAnchor {
                        anchor_outcome_idx: anchor_pos,
                        anchor_removed_factor: anchor_factor,
                        this_removed_factor: s_factors[pos],
                    })
                } else {
                    None
                };
                outcomes.push(CandidateOutcome {
                    label,
                    prob: 1.0 / k,
                    is_hit,
                    synthesized_text: Some(synth_txt),
                    extra_cost_div: rune_finish_div,
                    fixed_value_div: None,
                    algebra,
                });
            }

            let (short_name, action_label, step1_txt) = if need_dex_cryst {
                (
                    "Dextral Cryst + Horror".to_string(),
                    "Omen of Dextral Crystallisation + Essence of Horror".to_string(),
                    "Activate Omen of Dextral Crystallisation so Horror removes a Suffix (protects Prefixes)".to_string(),
                )
            } else {
                (
                    "Essence of Horror".to_string(),
                    "Essence of Horror (0 Omen — 3/3 Suffixes full)".to_string(),
                    "Apply Essence of Horror directly (3/3 Suffixes full -> 0 Omen needed)"
                        .to_string(),
                )
            };

            moves.push(CandidateMove {
                move_id: "essence_horror".to_string(),
                short_name,
                action_label,
                badge: "HORROR".to_string(),
                target_slot: if unfrac_s.len() == 1 {
                    slot_num_label(parsed, unfrac_s[0])
                } else {
                    "RAND_S".to_string()
                },
                target_mod: format!(
                    "Removes 1 of {} unfractured Suffix{} -> 60% Augment Effect",
                    unfrac_s.len(),
                    if unfrac_s.len() == 1 { "" } else { "es" }
                ),
                cost_div: round_4dp(horror_div + omen_div),
                is_zero_risk: unfrac_s.len() == 1 && s_factors[0] <= 1.15,
                outcomes,
                plan_steps: vec![
                    step1_txt,
                    "Quality to Q20% and socket 2x Greater Iron Runes (58% ES/AR/EV)".to_string(),
                ],
                top_mod_odds: Vec::new(),
            });
        }
    }

    // -----------------------------------------------------------------------
    // All remaining moves require real `poe2db_1_0.json` mod pools (ZERO fabricated fallbacks!)
    // -----------------------------------------------------------------------
    if pdb.is_empty() {
        warnings.push(
            "poe2db_1_0.json not loaded — pool-based moves (Desecrate, Lord Omens, Exalt, Forgemark, Whittle) skipped."
                .to_string(),
        );
        return (moves, warnings);
    }

    // -----------------------------------------------------------------------
    // 6. Zero-risk Open-Slot Desecration (Plain + ALL 3 Abyssal Lords from poe2db!)
    // -----------------------------------------------------------------------
    if !is_desecrated && (open_p > 0 || open_s > 0) {
        let bone_name = slot_bone_name(cat);
        if let Some(bone_div) = require_price_div(prices, bone_name, &mut warnings) {
            // PoE2 1.0 game rule: Lord Omens apply strictly to Weapons, Quivers & Jewellery (NEVER Armour/Focus/Shield/Buckler).
            let allows_lord_omens = matches!(cat, CAT_JEWELLERY | CAT_WEAPON | CAT_QUIVER);

            for &(side, open_same, open_other, necro_name, side_tag, side_title, cur_cnt) in &[
                (
                    "prefix",
                    open_p,
                    open_s,
                    "Omen of Sinistral Necromancy",
                    "p",
                    "Prefix",
                    p_cnt,
                ),
                (
                    "suffix",
                    open_s,
                    open_p,
                    "Omen of Dextral Necromancy",
                    "s",
                    "Suffix",
                    s_cnt,
                ),
            ] {
                if open_same == 0 {
                    continue;
                }
                let need_necro = open_other > 0;
                let Some(necro_div) = (if need_necro {
                    require_price_div(prices, necro_name, &mut warnings)
                } else {
                    Some(0.0)
                }) else {
                    continue;
                };
                let slot_lbl = format!(
                    "{}{}",
                    if side == "prefix" { "P" } else { "S" },
                    cur_cnt + 1
                );

                // 6a. Evaluate ALL 3 Abyssal Lords purely from `poe2db_1_0.json` + `LocalFactorModel`
                //     (zero hardcoded slot/mod preferences!) and emit the highest-EV Lord Omen.
                if allows_lord_omens {
                    let mut best_lord_mv: Option<(f64, CandidateMove)> = None;
                    for &(lord_key, omen_name, lord_display, short_lord) in &[
                        ("amanamu", "Omen of the Liege", "Amanamu", "Liege"),
                        ("kurgal", "Omen of the Blackblooded", "Kurgal", "Blackblooded"),
                        ("ulaman", "Omen of the Sovereign", "Ulaman", "Sovereign"),
                    ] {
                        let Some(omen_div) = require_price_div(prices, omen_name, &mut warnings)
                        else {
                            continue;
                        };
                        let total_cost = round_4dp(omen_div + bone_div + necro_div);
                        if let Some(ev) = evaluate_lord_pool_move(
                            parsed,
                            item_text,
                            side,
                            lord_key,
                            lord_display,
                            None,
                            1.0,
                            pdb,
                            local_model,
                            overrides,
                            root_div,
                        ) {
                            let local_net = ev.local_ev_div - total_cost;
                            let omen_prefix = if need_necro {
                                format!("{necro_name} + {omen_name} + ")
                            } else {
                                format!("{omen_name} + ")
                            };
                            let pool_list = ev
                                .lord_option_texts
                                .iter()
                                .map(|t| short_mod_snippet(t))
                                .collect::<Vec<_>>()
                                .join(" | ");
                            let step2 = if ev.lord_pool_size <= 3 && ev.normal_fill_slots == 0 {
                                format!(
                                    "100% guaranteed ({}/{} {lord_display} options — all shown at Well): {pool_list}",
                                    ev.lord_pool_size, ev.lord_pool_size
                                )
                            } else if ev.normal_fill_slots > 0 {
                                format!(
                                    "All {} {lord_display} option(s) guaranteed + {} normal pool option(s) at Well: {pool_list}",
                                    ev.lord_pool_size, ev.normal_fill_slots
                                )
                            } else {
                                let top_p = ev
                                    .top_mod_odds
                                    .first()
                                    .map(|o| o.prob * 100.0)
                                    .unwrap_or(0.0);
                                format!(
                                    "Well draws 3 of {} {lord_display} options (top pick {top_p:.0}%): {pool_list}",
                                    ev.lord_pool_size
                                )
                            };
                            let mut plan_steps = vec![
                                format!(
                                    "Activate {omen_prefix}apply {bone_name} into open {slot_lbl}"
                                ),
                                step2,
                            ];
                            if let Some(odds_line) =
                                format_top_odds_line(ev.pool_size, &ev.top_mod_odds)
                            {
                                plan_steps.push(odds_line);
                            }
                            let top_txt = ev
                                .top_mod_odds
                                .first()
                                .map(|o| {
                                    format!(
                                        "{:.0}% ({} {lord_display}): {}",
                                        o.prob * 100.0,
                                        ev.lord_pool_size,
                                        short_mod_snippet(&o.mod_text)
                                    )
                                })
                                .unwrap_or_else(|| format!("Open {side_title} ({lord_display})"));
                            let mv = CandidateMove {
                                move_id: format!("desecrate_{lord_key}_open_{side_tag}"),
                                short_name: format!(
                                    "{short_lord} + {bone_name}{}",
                                    if side == "suffix" { " (S)" } else { "" }
                                ),
                                action_label: format!(
                                    "{omen_prefix}{bone_name} (Open {side_title})"
                                ),
                                badge: "DESECRATE".to_string(),
                                target_slot: slot_lbl.clone(),
                                target_mod: top_txt,
                                cost_div: total_cost,
                                is_zero_risk: true,
                                outcomes: ev.outcomes,
                                plan_steps,
                                top_mod_odds: ev.top_mod_odds,
                            };
                            if best_lord_mv
                                .as_ref()
                                .is_none_or(|(best_net, _)| local_net > *best_net)
                            {
                                best_lord_mv = Some((local_net, mv));
                            }
                        }
                    }
                    if let Some((_, mv)) = best_lord_mv {
                        moves.push(mv);
                    }
                }

                // 6b. Plain Open-Slot Desecration (exact 3-choice pick-best over full core + desecrated pool)
                if let Some(ev) = evaluate_normal_pool_move(
                    parsed,
                    item_text,
                    side,
                    0,
                    3,
                    true,
                    None,
                    1.0,
                    false,
                    true,
                    "Unveil",
                    pdb,
                    local_model,
                    overrides,
                    root_div,
                ) {
                    let total_cost = round_4dp(bone_div + necro_div);
                    let action_lbl = if need_necro {
                        format!("{necro_name} + {bone_name} (Open {side_title})")
                    } else {
                        format!("{bone_name} (0 Omen — Open {side_title})")
                    };
                    let mut plan_steps = vec![
                        format!("Apply {bone_name} into open {slot_lbl} (0% risk to existing mods)"),
                        "Unveil best of 3 options at Well of Souls".to_string(),
                    ];
                    if let Some(odds_line) = format_top_odds_line(ev.pool_size, &ev.top_mod_odds) {
                        plan_steps.push(odds_line);
                    }
                    moves.push(CandidateMove {
                        move_id: format!("desecrate_open_{side_tag}"),
                        short_name: if side == "suffix" {
                            format!("{bone_name} (S)")
                        } else {
                            bone_name.to_string()
                        },
                        action_label: action_lbl,
                        badge: "DESECRATE".to_string(),
                        target_slot: slot_lbl,
                        target_mod: format!("Open {side_title} ({} mods)", ev.pool_size),
                        cost_div: total_cost,
                        is_zero_risk: true,
                        outcomes: ev.outcomes,
                        plan_steps,
                        top_mod_odds: ev.top_mod_odds,
                    });
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // 7. Zero-risk Open-Slot Greater Exalt (exact 1-draw over `min_ilvl = 35` pool)
    // -----------------------------------------------------------------------
    if parsed.ilvl >= 35
        && (open_p > 0 || open_s > 0)
        && let Some(g_ex_div) = require_price_div(prices, "Greater Exalted Orb", &mut warnings)
    {
        for &(side, open_same, open_other, omen_name, id_tag, slot_prefix, cur_cnt) in &[
            (
                "prefix",
                open_p,
                open_s,
                "Omen of Sinistral Exaltation",
                "exalt_open_p",
                "P",
                p_cnt,
            ),
            (
                "suffix",
                open_s,
                open_p,
                "Omen of Dextral Exaltation",
                "exalt_open_s",
                "S",
                s_cnt,
            ),
        ] {
            if open_same == 0 {
                continue;
            }
            let Some(omen_div) = (if open_other > 0 {
                require_price_div(prices, omen_name, &mut warnings)
            } else {
                Some(0.0)
            }) else {
                continue;
            };
            let Some(ev) = evaluate_normal_pool_move(
                parsed,
                item_text,
                side,
                35,
                1,
                false,
                None,
                1.0,
                false,
                false,
                "Exalt",
                pdb,
                local_model,
                overrides,
                root_div,
            ) else {
                continue;
            };
            let total_cost = round_4dp(g_ex_div + omen_div);
            let action_lbl = if open_other > 0 {
                format!(
                    "{omen_name} + Greater Exalted Orb ({slot_prefix}{})",
                    cur_cnt + 1
                )
            } else {
                format!(
                    "Greater Exalted Orb (0 Omen — {slot_prefix}{})",
                    cur_cnt + 1
                )
            };
            let mut plan_steps = vec![format!(
                "Slam Greater Exalted Orb into open {slot_prefix}{} (min ilvl 35)",
                cur_cnt + 1
            )];
            if let Some(odds_line) = format_top_odds_line(ev.pool_size, &ev.top_mod_odds) {
                plan_steps.push(odds_line);
            }
            moves.push(CandidateMove {
                move_id: id_tag.to_string(),
                short_name: format!("Gr. Exalt {slot_prefix}"),
                action_label: action_lbl,
                badge: "EXALT".to_string(),
                target_slot: format!("{slot_prefix}{}", cur_cnt + 1),
                target_mod: format!(
                    "Open {} ({} mods)",
                    if side == "prefix" { "Prefix" } else { "Suffix" },
                    ev.pool_size
                ),
                cost_div: total_cost,
                is_zero_risk: true,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
            });
        }
    }

    // -----------------------------------------------------------------------
    // 8. 2-Fractured Side Essence + Necromancy Cycle ("Free Omen of Light" Loop)
    // -----------------------------------------------------------------------
    for &(side, side_indices, unfrac_side, max_side, necro_omen, id_tag) in &[
        (
            "prefix",
            &p_indices,
            &unfrac_p,
            max_p,
            "Omen of Sinistral Necromancy",
            "cycle_2frac_p",
        ),
        (
            "suffix",
            &s_indices,
            &unfrac_s,
            max_s,
            "Omen of Dextral Necromancy",
            "cycle_2frac_s",
        ),
    ] {
        let frac_cnt = side_indices.len().saturating_sub(unfrac_side.len()) as u8;
        if side_indices.len() as u8 != max_side
            || frac_cnt != max_side.saturating_sub(1)
            || unfrac_side.len() != 1
        {
            continue;
        }
        let lone_idx = unfrac_side[0];
        let lone_mod = &parsed.mods[lone_idx];
        let other_side_crafted = parsed
            .mods
            .iter()
            .enumerate()
            .any(|(i, m)| i != lone_idx && m.crafted);
        if other_side_crafted && crafted_cap <= 1 {
            continue;
        }
        let lone_factor = mod_value_multiplier(
            lone_mod,
            parsed,
            mod_factors,
            local_model,
            overrides,
        );
        if lone_mod.tier == 1 && lone_factor >= 1.5 {
            continue;
        }

        let Some(ev) = evaluate_normal_pool_move(
            parsed,
            item_text,
            side,
            0,
            3,
            true,
            Some(lone_idx),
            lone_factor,
            false,
            true,
            "Cycle hit",
            pdb,
            local_model,
            overrides,
            root_div,
        ) else {
            continue;
        };
        // P0 #5: strictly select an actual hit outcome (never promote a miss slice!) and never
        // clamp away genuinely tiny hit odds (`< 0.5%` -> skip move rather than faking 3%).
        let Some(top_hit) = ev.outcomes.iter().find(|o| o.is_hit && o.prob >= 0.005) else {
            continue;
        };
        let p_hit_cycle = top_hit.prob.min(1.0);
        let exp_cycles = 1.0 / p_hit_cycle;

        let bone_name = slot_bone_name(cat);
        let Some(bone_div) = require_price_div(prices, bone_name, &mut warnings) else {
            continue;
        };
        let Some(necro_div) = require_price_div(prices, necro_omen, &mut warnings) else {
            continue;
        };
        let Some((cheap_ess_name, cheap_ess_div)) =
            cheapest_perfect_essence_div(prices, &mut warnings)
        else {
            continue;
        };
        let step_cost_div = round_4dp(cheap_ess_div + necro_div + bone_div);
        let expected_total_cost = round_4dp(step_cost_div * exp_cycles);

        let target_slot = slot_num_label(parsed, lone_idx);
        let mut plan_steps = vec![
            format!(
                "Apply {cheap_ess_name} to clear {target_slot} (2 Fractured mods 100% locked)"
            ),
            format!(
                "Apply {necro_omen} + {bone_name} -> unveil 3 choices ({:.1}% hit/cycle, ~{exp_cycles:.1} avg cycles)",
                p_hit_cycle * 100.0
            ),
            "Repeat cycle on miss without needing Omen of Light!".to_string(),
        ];
        if let Some(odds_line) = format_top_odds_line(ev.pool_size, &ev.top_mod_odds) {
            plan_steps.push(odds_line);
        }
        moves.push(CandidateMove {
            move_id: id_tag.to_string(),
            short_name: format!("2-Frac {target_slot} Cycle"),
            action_label: format!(
                "2-Fractured Side Cycle on {target_slot} ({cheap_ess_name} -> {necro_omen} + {bone_name})"
            ),
            badge: "CYCLE".to_string(),
            target_slot,
            target_mod: short_mod_snippet(&lone_mod.text),
            cost_div: expected_total_cost,
            is_zero_risk: false,
            outcomes: vec![CandidateOutcome {
                label: format!(
                    "{} (~{exp_cycles:.1} cycles @ {step_cost_div:.2}d/cyc)",
                    top_hit.label
                ),
                prob: 1.0,
                is_hit: true,
                synthesized_text: top_hit.synthesized_text.clone(),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
        });
    }

    // -----------------------------------------------------------------------
    // 9. 1x / 2x Forgemark (Incurable Hide / Auric Gold / Sanguine Iron, min_ilvl = 35)
    //    Target selection is 100% data-driven: lowest value-multiplier unfractured mod(s).
    //    When `combined_es_trap` is active (>100% / >110% chest merged %ES), exclude merged
    //    `% increased Energy Shield` prefixes from Forgemark targeting while STILL allowing
    //    safe Forgemarks on unrelated clean suffixes (e.g. Stun Threshold / Life Regen).
    // -----------------------------------------------------------------------
    if !is_fractured && parsed.ilvl >= 65 {
        let mut ranked_unfrac: Vec<(usize, f64, u8, u8)> = parsed
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                !m.fractured
                    && !m.crafted
                    && !(combined_es_trap
                        && m.side == "prefix"
                        && m.text.to_ascii_lowercase().contains("increased energy shield"))
            })
            .map(|(i, m)| {
                let f = mod_value_multiplier(
                    m,
                    parsed,
                    mod_factors,
                    local_model,
                    overrides,
                );
                (i, f, m.tier, m.ilvl)
            })
            .collect();

        ranked_unfrac.sort_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        let weak_mods: Vec<(usize, f64)> = ranked_unfrac
            .iter()
            .filter(|&&(_, f, tier, _)| f <= 1.25 && (tier == 0 || tier >= 2 || f <= 1.05))
            .map(|&(i, f, _, _)| (i, f))
            .collect();
        let has_keeper =
            ranked_unfrac.len() > weak_mods.len() || parsed.mods.iter().any(|m| m.crafted);

        let fm_name = slot_forgemark_name(slot_id, prices);
        if let Some(&(w0, w0_factor)) = weak_mods.first()
            && has_keeper
            && let Some(fm_div) = require_price_div(prices, fm_name, &mut warnings)
        {
            let m0 = &parsed.mods[w0];
            let slot0 = slot_num_label(parsed, w0);

            if let Some(ev0) = evaluate_normal_pool_move(
                parsed,
                item_text,
                &m0.side,
                35,
                3,
                false,
                Some(w0),
                w0_factor,
                true,
                false,
                "Reveal",
                pdb,
                local_model,
                overrides,
                root_div,
            ) {
                let mut plan_steps = vec![
                    format!(
                        "Apply {fm_name} targeting {slot0} ({}) — 0% risk to kept mods",
                        short_mod_snippet(&m0.text)
                    ),
                    "Click Reveal at Reforging Bench (locks revealed mod as Fractured)".to_string(),
                ];
                if let Some(odds_line) = format_top_odds_line(ev0.pool_size, &ev0.top_mod_odds) {
                    plan_steps.push(odds_line);
                }
                // Keep ev0's outcomes & odds available to reuse in 2x Forgemark (zero duplicate eval!)
                let ev0_outcomes = ev0.outcomes.clone();
                let ev0_odds = ev0.top_mod_odds.clone();
                moves.push(CandidateMove {
                    move_id: "forgemark_1x".to_string(),
                    short_name: format!("1x {fm_name}"),
                    action_label: format!("{fm_name} on {slot0} ({})", short_mod_snippet(&m0.text)),
                    badge: "HIDE".to_string(),
                    target_slot: slot0.clone(),
                    target_mod: short_mod_snippet(&m0.text),
                    cost_div: fm_div,
                    is_zero_risk: false,
                    outcomes: ev0.outcomes,
                    plan_steps,
                    top_mod_odds: ev0.top_mod_odds,
                });

                // 2x Stacked Forgemark before Single Reveal: symmetric joint distribution over
                // (good0, miss0) x (good1, miss1) excluding same-family duplicates on same-side targets.
                if let Some(&(w1, w1_factor)) = weak_mods.get(1) {
                    let m1 = &parsed.mods[w1];
                    let slot1 = slot_num_label(parsed, w1);
                    if let Some(ev_b) = evaluate_normal_pool_move(
                        parsed,
                        item_text,
                        &m1.side,
                        35,
                        3,
                        false,
                        Some(w1),
                        w1_factor,
                        true,
                        false,
                        "Reveal",
                        pdb,
                        local_model,
                        overrides,
                        root_div,
                    ) {
                        let p0_good: f64 = ev0_outcomes
                            .iter()
                            .filter(|o| o.is_hit)
                            .map(|o| o.prob)
                            .sum::<f64>()
                            .clamp(0.0, 1.0);
                        let p1_good: f64 = ev_b
                            .outcomes
                            .iter()
                            .filter(|o| o.is_hit)
                            .map(|o| o.prob)
                            .sum::<f64>()
                            .clamp(0.0, 1.0);
                        let p0_miss = (1.0 - p0_good).max(0.0);
                        let p1_miss = (1.0 - p1_good).max(0.0);

                        let line0_top = ev0_odds
                            .first()
                            .map(|o| o.mod_text.as_str())
                            .unwrap_or("");
                        // For same-side targets, never synthesize the same mod twice!
                        let same_side = m0.side.eq_ignore_ascii_case(&m1.side);
                        let line1_top = ev_b
                            .top_mod_odds
                            .iter()
                            .find(|o| !same_side || !o.mod_text.eq_ignore_ascii_case(line0_top))
                            .map(|o| o.mod_text.as_str())
                            .unwrap_or("");
                        let line0_miss = ev0_outcomes
                            .iter()
                            .find(|o| !o.is_hit)
                            .and_then(|o| o.label.strip_prefix("Miss "))
                            .unwrap_or("");
                        let line1_miss = ev_b
                            .outcomes
                            .iter()
                            .find(|o| !o.is_hit)
                            .and_then(|o| o.label.strip_prefix("Miss "))
                            .unwrap_or("");

                        if !line0_top.is_empty() && !line1_top.is_empty() {
                            let synth_both = |l0: &str, l1: &str| -> String {
                                remove_two_mods_and_add(
                                    item_text,
                                    parsed,
                                    w0,
                                    (!l0.is_empty()).then_some(l0),
                                    w1,
                                    (!l1.is_empty()).then_some(l1),
                                    true,
                                )
                            };

                            // Exact symmetric joint probabilities normalized cleanly to sum 1.0
                            let raw_both_hit = p0_good * p1_good;
                            let raw_only_0 = p0_good * p1_miss;
                            let raw_only_1 = p0_miss * p1_good;
                            let raw_both_miss = (p0_miss * p1_miss).max(0.0);
                            let raw_sum =
                                (raw_both_hit + raw_only_0 + raw_only_1 + raw_both_miss).max(1e-9);
                            let p_both_hit = raw_both_hit / raw_sum;
                            let p_only_0 = raw_only_0 / raw_sum;
                            let p_only_1 = raw_only_1 / raw_sum;
                            let p_both_miss = raw_both_miss / raw_sum;
                            let both_removed_factor = (w0_factor * w1_factor).clamp(0.5, 25.0);

                            let mut joint_outcomes: Vec<CandidateOutcome> = Vec::with_capacity(4);
                            if p_both_hit > 1e-4 {
                                joint_outcomes.push(CandidateOutcome {
                                    label: format!(
                                        "Both hit ({} + {})",
                                        short_mod_snippet(line0_top),
                                        short_mod_snippet(line1_top)
                                    ),
                                    prob: p_both_hit,
                                    is_hit: true,
                                    synthesized_text: Some(synth_both(line0_top, line1_top)),
                                    extra_cost_div: 0.0,
                                    fixed_value_div: None,
                                    algebra: None,
                                });
                            }
                            // Partial hit: 1 slot hits + 1 slot misses (combine into 1 priced branch using higher-prob side)
                            let p_one_hit = p_only_0 + p_only_1;
                            if p_one_hit > 1e-4 {
                                let (partial_lbl, partial_txt) = if p_only_0 >= p_only_1 {
                                    (
                                        format!(
                                            "1 of 2 hit ({} + miss {slot1})",
                                            short_mod_snippet(line0_top)
                                        ),
                                        synth_both(line0_top, line1_miss),
                                    )
                                } else {
                                    (
                                        format!(
                                            "1 of 2 hit (miss {slot0} + {})",
                                            short_mod_snippet(line1_top)
                                        ),
                                        synth_both(line0_miss, line1_top),
                                    )
                                };
                                joint_outcomes.push(CandidateOutcome {
                                    label: partial_lbl,
                                    prob: p_one_hit,
                                    is_hit: true,
                                    synthesized_text: Some(partial_txt),
                                    extra_cost_div: 0.0,
                                    fixed_value_div: None,
                                    algebra: None,
                                });
                            }
                            if p_both_miss > 1e-4 {
                                joint_outcomes.push(CandidateOutcome {
                                    label: "Miss both reveals".to_string(),
                                    prob: p_both_miss,
                                    is_hit: false,
                                    synthesized_text: None,
                                    extra_cost_div: 0.0,
                                    fixed_value_div: None,
                                    algebra: Some(OutcomeAlgebra::RemoveModFactor {
                                        removed_factor: both_removed_factor,
                                    }),
                                });
                            }

                            if !joint_outcomes.is_empty() {
                                moves.push(CandidateMove {
                                    move_id: "forgemark_2x".to_string(),
                                    short_name: format!("2x {fm_name}"),
                                    action_label: format!(
                                        "2x Stacked {fm_name} on {slot0} + {slot1} before Single Reveal"
                                    ),
                                    badge: "HIDE".to_string(),
                                    target_slot: format!("{slot0}+{slot1}"),
                                    target_mod: format!(
                                        "{} + {}",
                                        short_mod_snippet(&m0.text),
                                        short_mod_snippet(&m1.text)
                                    ),
                                    cost_div: round_4dp(2.0 * fm_div),
                                    is_zero_risk: false,
                                    outcomes: joint_outcomes,
                                    plan_steps: vec![
                                        format!(
                                            "Apply 1st {fm_name} onto {slot0} (DO NOT reveal yet!)"
                                        ),
                                        format!(
                                            "Apply 2nd {fm_name} onto {slot1} before clicking Reveal"
                                        ),
                                        "Click Reveal once to unveil & fracture both simultaneously"
                                            .to_string(),
                                    ],
                                    top_mod_odds: ev0_odds,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // 10. Omen of Whittling + Greater Chaos (strictly lowest-ilvl unfractured mod, min_ilvl = 35)
    //     Pure game rule: requires EVERY unfractured mod to have known ilvl > 0 so we never pick
    //     the wrong lowest-ilvl target when a mod's ilvl could not be resolved!
    // -----------------------------------------------------------------------
    if pricing.fair_div >= 2.0 {
        let all_unfrac: Vec<(usize, &ParsedMod)> = parsed
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.fractured)
            .collect();
        let all_ilvl_known = !all_unfrac.is_empty() && all_unfrac.iter().all(|(_, m)| m.ilvl > 0);
        if all_ilvl_known
            && let Some(min_ilvl) = all_unfrac.iter().map(|(_, m)| m.ilvl).min()
        {
            let lowest: Vec<(usize, &ParsedMod)> = all_unfrac
                .into_iter()
                .filter(|(_, m)| m.ilvl == min_ilvl)
                .collect();
            let all_lowest_weak = !lowest.is_empty()
                && lowest.iter().all(|(_, m)| {
                    !m.crafted
                        && mod_value_multiplier(
                            m,
                            parsed,
                            mod_factors,
                            local_model,
                            overrides,
                        ) <= 1.25
                });
            if all_lowest_weak
                && let (Some(whittle_div), Some(g_chaos_div)) = (
                    require_price_div(prices, "Omen of Whittling", &mut warnings),
                    require_price_div(prices, "Greater Chaos Orb", &mut warnings),
                )
            {
                let (wi, wm) = lowest[0];
                let wm_factor = mod_value_multiplier(
                    wm,
                    parsed,
                    mod_factors,
                    local_model,
                    overrides,
                );
                if let Some(ev) = evaluate_normal_pool_move(
                    parsed,
                    item_text,
                    &wm.side,
                    35,
                    1,
                    false,
                    Some(wi),
                    wm_factor,
                    false,
                    false,
                    "Whittle hit",
                    pdb,
                    local_model,
                    overrides,
                    root_div,
                ) {
                    let w_slot = slot_num_label(parsed, wi);
                    let mut plan_steps = vec![
                        format!(
                            "Verify in-game Whittling highlight targets {w_slot} (ilvl {min_ilvl} {})",
                            short_mod_snippet(&wm.text)
                        ),
                        "Apply Omen of Whittling + Greater Chaos Orb (min ilvl 35)".to_string(),
                    ];
                    if let Some(odds_line) = format_top_odds_line(ev.pool_size, &ev.top_mod_odds) {
                        plan_steps.push(odds_line);
                    }
                    moves.push(CandidateMove {
                        move_id: "whittle_greater_chaos".to_string(),
                        short_name: "Whittle + Gr. Chaos".to_string(),
                        action_label: format!(
                            "Omen of Whittling + Greater Chaos on {w_slot} (ilvl {min_ilvl}: {})",
                            short_mod_snippet(&wm.text)
                        ),
                        badge: "WHITTLE".to_string(),
                        target_slot: w_slot,
                        target_mod: short_mod_snippet(&wm.text),
                        cost_div: round_4dp(whittle_div + g_chaos_div),
                        is_zero_risk: false,
                        outcomes: ev.outcomes,
                        plan_steps,
                        top_mod_odds: ev.top_mod_odds,
                    });
                }
            }
        }
    }

    (moves, warnings)
}
