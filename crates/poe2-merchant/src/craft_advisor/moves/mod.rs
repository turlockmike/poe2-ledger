//! Pure Game-Rules & Data-Driven PoE2 1.0 Move Generator (`craft_advisor::moves`).
//!
//! Emits ONLY mechanically legal, trap-guarded PoE2 1.0 crafting moves for an item's exact
//! state, with **zero hardcoded slot/mod representative tables, zero hardcoded Lord special-cases,
//! and zero hardcoded stat-threshold keeper lists**. Every pool-based move (Exalt, Plain
//! Desecrate, Abyssal Lord Omens, Forgemark, 2-Frac Cycle, Whittle) computes exact odds directly
//! from `poe2db_1_0.json` (`Poe2Db`) + learned valuation curves (`LocalFactorModel` /
//! `ModelOverridesFile` / Stage A `mod_factors`).
//!
//! Each kind of craft has its own file, and each move its own function, which gives no move when the craft
//! is illegal, unpriced or pointless for the item. [`generate_candidate_moves_with_model`] calls them in the
//! order in which the moves and warnings are reported.

#![forbid(unsafe_code)]

mod chaos;
mod cycle;
mod essences;
mod factors;
mod finish;
mod flux;
mod forgemark;
mod magic;
mod mdp_grounding;
mod mdp_policy;
mod open_slot;
mod prices;
mod rules;
mod tablet;

pub use factors::lookup_mod_factor;
pub use mdp_grounding::{
    apply_unpaid_ceiling_bracket_guard, empirical_same_base_comp_ceiling_div,
    ground_sub_top_base_target_div,
};
pub use rules::is_combined_hybrid_es_trap;
#[cfg(test)]
pub(crate) use rules::whittling_targets_on_side;

use crate::craft_advisor::pool_eval::{ExactPoolEval, ModOddsEntry, evaluate_normal_pool_move};
use crate::local_model::{LocalFactorModel, ModelOverridesFile};
use crate::normal_bases::NormalBasePriceTable;
use crate::poe2price::Poe2PriceModFactor;
use crate::v3_pricer::V3PriceVerdict;
use poe2_craft_solver::state::{CraftState, ItemMeta, slot_category};
use poe2_craft_solver::{
    ParsedItem, Poe2Db, SolverPrices, WELL_CHOICES, has_unrevealed_veil, state_from_parsed,
};

/// Move generation scope:
/// - [`MoveGenMode::Full`] generates the complete root menu (finishing moves, all tiers, Echoes,
///   Ancient bones, Bloodvials, Catalysed Exalts, stacked 2x Forgemarks).
/// - [`MoveGenMode::Continuation`] generates the lean Depth-2+ Bellman lookahead menu on branch
///   states `s'`: skips terminal/finishing moves (`STOP`, `Q20+Iron`, `Catalyse`, `Catalysed Exalt`)
///   and secondary tier variants while keeping every strategic follow-up (`Essence of Horror`,
///   `Essence of the Breach`, `Void Flux`, `Magic` progression, primary `Desecrate`/`Full-Side`,
///   `Omen of Light`, primary `Greater Exalt`/`Greater Exaltation`, `2-Frac Cycle`, `1x Forgemark`,
///   `Frac Lone Chaos`, `Whittle`, and `1x3 Unveil`).
/// - [`MoveGenMode::DeterministicContinuation`] extends [`MoveGenMode::Continuation`] for Depth-1
///   states `s'` reached by a 100%-deterministic single-outcome setup move (e.g., `Essence of
///   Horror`, `Essence of the Breach`, `Omen of Light`, `Astrid's Creativity`, `Perfect Essence`,
///   `Alloy`) by enabling symmetric `Ancient` + `Echoes` + Lord desecration variants, guaranteeing
///   exact Bellman symmetry between `Setup -> Desecrate` and `Desecrate -> Setup` at minimal latency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveGenMode {
    Full,
    Continuation,
    DeterministicContinuation,
}

impl MoveGenMode {
    /// True for any continuation lookahead mode (`Continuation` or `DeterministicContinuation`).
    #[inline]
    pub(crate) fn is_continuation(self) -> bool {
        !matches!(self, Self::Full)
    }

    /// True when full-side & open-slot desecration should include `Ancient`, `Echoes`, and Lord
    /// full-side variants (`Full` root menu + `DeterministicContinuation` single-outcome setup).
    #[inline]
    pub(crate) fn allows_rich_desecration(self) -> bool {
        matches!(self, Self::Full | Self::DeterministicContinuation)
    }
}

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
#[derive(Clone, Debug, Default)]
pub struct CandidateMove {
    pub move_id: String,
    pub short_name: String,
    pub action_label: String,
    pub badge: String,
    pub target_slot: String,
    pub target_mod: String,
    pub cost_div: f64,
    /// Optional explicit total expected crafting spend across all steps/retries (Divines), used by
    /// multi-step exact Bellman MDP moves (`row.expected_remaining_div`). When `None`, `eval.rs`
    /// computes total expected spend from `cost_div` + Bellman continuation expected spend.
    pub total_expected_cost_div: Option<f64>,
    /// Optional calibrated Rare outcome confidence (`0..=95`) computed directly on synthesized
    /// target Rare items (e.g. MDP archetype targets) to prevent Normal-base confidence laundering.
    pub outcome_confidence: Option<u8>,
    /// Zero-downside moves (`STOP`, `UNVEIL`, `FINISH`, open-slot `DESECRATE`/`EXALT`)
    /// only need `net_div >= min_craft_net_div.max(0.05)` instead of the
    /// `0.10 * downside` hurdle.
    pub is_zero_risk: bool,
    pub outcomes: Vec<CandidateOutcome>,
    pub plan_steps: Vec<String>,
    /// Exact top per-modifier pick probabilities computed straight from `poe2db_1_0.json`.
    pub top_mod_odds: Vec<ModOddsEntry>,
}

impl CandidateOutcome {
    /// The only outcome of a move without chance. `text` is the item it leaves, or `None` if it stays the same.
    fn certain(label: String, text: Option<String>) -> Self {
        Self {
            label,
            prob: 1.0,
            is_hit: true,
            synthesized_text: text,
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }
    }
}

/// One side of the item, prefixes or suffixes. The mods are indices in `ParsedItem::mods`.
struct Side {
    /// `"prefix"` or `"suffix"`.
    key: &'static str,
    title: &'static str,
    letter: &'static str,
    max: u8,
    held: Vec<usize>,
    unfractured: Vec<usize>,
}

impl Side {
    fn new(parsed: &ParsedItem, is_prefix: bool, max: u8) -> Self {
        let (key, title, letter) =
            if is_prefix { ("prefix", "Prefix", "P") } else { ("suffix", "Suffix", "S") };
        let held: Vec<usize> = (0..parsed.mods.len()).filter(|&i| parsed.mods[i].side == key).collect();
        let unfractured = held.iter().copied().filter(|&i| !parsed.mods[i].fractured).collect();
        Self { key, title, letter, max, held, unfractured }
    }

    fn count(&self) -> u8 {
        self.held.len() as u8
    }

    fn open_slots(&self) -> u8 {
        self.max.saturating_sub(self.count())
    }

    /// The name of the next free slot, such as `P3`.
    fn next_slot(&self) -> String {
        format!("{}{}", self.letter, self.count() + 1)
    }

    fn is_prefix(&self) -> bool {
        self.key == "prefix"
    }

    fn necromancy_omen(&self) -> &'static str {
        if self.is_prefix() { "Omen of Sinistral Necromancy" } else { "Omen of Dextral Necromancy" }
    }

    fn exaltation_omen(&self) -> &'static str {
        if self.is_prefix() { "Omen of Sinistral Exaltation" } else { "Omen of Dextral Exaltation" }
    }
}

/// Everything the moves look at: the item, what it is worth and what currency costs.
struct MoveContext<'a> {
    parsed: &'a ParsedItem,
    item_text: &'a str,
    pdb: &'a Poe2Db,
    prices: &'a SolverPrices,
    pricing: &'a V3PriceVerdict,
    model: &'a LocalFactorModel,
    overrides: &'a ModelOverridesFile,
    normal_bases: &'a NormalBasePriceTable,
    mod_factors: &'a [Poe2PriceModFactor],
    root_div: f64,
    state: CraftState,
    meta: ItemMeta,
    slot_id: u8,
    /// The slot's category, one of `state::CAT_*`.
    category: u8,
    prefixes: Side,
    suffixes: Side,
    crafted_cap: u8,
    is_crafted_full: bool,
    has_veiled: bool,
    is_rare: bool,
    mod_factor_cache: std::cell::RefCell<Vec<Option<(f64, bool)>>>,
    full_def_price_ex: std::cell::OnceCell<f64>,
}

impl<'a> MoveContext<'a> {
    #[cfg(test)]
    fn new(
        parsed: &'a ParsedItem,
        item_text: &'a str,
        pdb: &'a Poe2Db,
        prices: &'a SolverPrices,
        pricing: &'a V3PriceVerdict,
        model: &'a LocalFactorModel,
        overrides: &'a ModelOverridesFile,
    ) -> Self {
        static EMPTY_NORMAL_BASES: std::sync::OnceLock<NormalBasePriceTable> =
            std::sync::OnceLock::new();
        let empty = EMPTY_NORMAL_BASES.get_or_init(NormalBasePriceTable::default);
        Self::new_with_bases(
            parsed, item_text, pdb, prices, pricing, model, overrides, empty,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_bases(
        parsed: &'a ParsedItem,
        item_text: &'a str,
        pdb: &'a Poe2Db,
        prices: &'a SolverPrices,
        pricing: &'a V3PriceVerdict,
        model: &'a LocalFactorModel,
        overrides: &'a ModelOverridesFile,
        normal_bases: &'a NormalBasePriceTable,
    ) -> Self {
        let (state, meta) = state_from_parsed(parsed);
        let slot_id = meta.slot_id;
        let (max_p, max_s) = meta.max_ps();
        let crafted_cap = state.eff_crafted_mod_cap(&meta);
        let crafted = parsed.mods.iter().filter(|m| m.crafted).count() as u8;
        Self {
            parsed,
            item_text,
            pdb,
            prices,
            pricing,
            model,
            overrides,
            normal_bases,
            mod_factors: pricing.ml_estimate.as_ref().map_or(&[], |e| e.mod_factors.as_slice()),
            root_div: pricing.fair_div.max(0.01),
            category: slot_category(slot_id),
            slot_id,
            state,
            meta,
            prefixes: Side::new(parsed, true, max_p),
            suffixes: Side::new(parsed, false, max_s),
            crafted_cap,
            is_crafted_full: crafted >= crafted_cap,
            has_veiled: has_unrevealed_veil(item_text),
            is_rare: parsed.rarity.eq_ignore_ascii_case("Rare"),
            mod_factor_cache: std::cell::RefCell::new(vec![None; parsed.mods.len()]),
            full_def_price_ex: std::cell::OnceCell::new(),
        }
    }

    /// Both sides, each with the other one.
    fn sides(&self) -> [(&Side, &Side); 2] {
        [(&self.prefixes, &self.suffixes), (&self.suffixes, &self.prefixes)]
    }

    /// One mod drawn by weight from item level 35 up, in a free slot or in place of the mod `replacing`
    /// (its index and value factor). Only a revealed Forgemark is `fractured`.
    fn draw_one(
        &self,
        side: &str,
        replacing: Option<(usize, f64)>,
        fractured: bool,
        verb: &str,
    ) -> Option<ExactPoolEval> {
        self.draw_one_min_ilvl(side, 35, replacing, fractured, verb)
    }

    /// One mod drawn by weight from `min_ilvl` up (e.g. `35` for Greater Forgemarks, `50` for
    /// Perfect Forgemarks), in a free slot or in place of `replacing`.
    fn draw_one_min_ilvl(
        &self,
        side: &str,
        min_ilvl: u8,
        replacing: Option<(usize, f64)>,
        fractured: bool,
        verb: &str,
    ) -> Option<ExactPoolEval> {
        self.pool_move(side, min_ilvl, 1, false, replacing, fractured, verb)
    }

    /// The best mod the Well of Souls offers, in a free slot or in place of the mod `replacing`.
    fn best_at_well(&self, side: &str, replacing: Option<(usize, f64)>, verb: &str) -> Option<ExactPoolEval> {
        self.best_at_well_min_ilvl(side, 0, replacing, verb)
    }

    /// The best mod the Well of Souls offers from `min_ilvl` up (e.g. `40` for Ancient bones).
    fn best_at_well_min_ilvl(
        &self,
        side: &str,
        min_ilvl: u8,
        replacing: Option<(usize, f64)>,
        verb: &str,
    ) -> Option<ExactPoolEval> {
        self.pool_move(side, min_ilvl, WELL_CHOICES, true, replacing, false, verb)
    }

    #[allow(clippy::too_many_arguments)]
    fn pool_move(
        &self,
        side: &str,
        min_ilvl: u8,
        draws: usize,
        at_well: bool,
        replacing: Option<(usize, f64)>,
        fractured: bool,
        verb: &str,
    ) -> Option<ExactPoolEval> {
        evaluate_normal_pool_move(
            self.parsed,
            self.item_text,
            side,
            min_ilvl,
            draws,
            at_well,
            replacing.map(|(idx, _)| idx),
            replacing.map_or(1.0, |(_, factor)| factor),
            fractured,
            at_well,
            verb,
            self.pdb,
            self.model,
            self.overrides,
            self.root_div,
        )
    }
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

/// True when the item's unrevealed modifier(s) sit on a single side while the OPPOSITE side has
/// open affix slot(s) for legal deferred-reveal crafting (e.g. `1P/3S` Ring with `Desecrated Suffix`
/// intentionally locking 3/3 Suffixes before a `2P` Catalysing + Greater Exaltation slam).
fn has_legal_opposite_side_deferred_craft(ctx: &MoveContext) -> bool {
    if !ctx.is_rare {
        return false;
    }
    let mut unrev_p = false;
    let mut unrev_s = false;
    for m in &ctx.parsed.mods {
        if rules::is_unrevealed_mod(m) {
            if m.side.eq_ignore_ascii_case("prefix") {
                unrev_p = true;
            } else if m.side.eq_ignore_ascii_case("suffix") {
                unrev_s = true;
            }
        }
    }
    if !unrev_p && !unrev_s {
        let mut after_ilvl = false;
        for raw in ctx.item_text.lines() {
            let t = raw.trim();
            if t.starts_with("Item Level:") {
                after_ilvl = true;
                continue;
            }
            if !after_ilvl {
                continue;
            }
            let low = t.to_ascii_lowercase();
            if low.contains("desecrated prefix") || low.contains("veiled prefix") {
                unrev_p = true;
            }
            if low.contains("desecrated suffix") || low.contains("veiled suffix") {
                unrev_s = true;
            }
        }
    }
    (unrev_s && !unrev_p && ctx.prefixes.open_slots() > 0)
        || (unrev_p && !unrev_s && ctx.suffixes.open_slots() > 0)
}

/// The top mods of a pool move with their odds, saying which estimates the odds depend on.
fn format_top_odds_line(ev: &ExactPoolEval) -> Option<String> {
    if ev.top_mod_odds.is_empty() {
        return None;
    }
    let parts: Vec<String> = ev
        .top_mod_odds
        .iter()
        .take(4)
        .map(|o| format!("{} ({:.1}%)", short_mod_snippet(&o.mod_text), o.prob * 100.0))
        .collect();
    let pool_size = ev.pool_size;
    let source = if ev.estimates.is_empty() {
        format!("Exact poe2db pool ({pool_size} mods)")
    } else {
        let names: Vec<&str> = ev.estimates.iter().map(|e| e.name).collect();
        format!("Estimated odds from the poe2db pool ({pool_size} mods; assumes {})", names.join(", "))
    };
    Some(format!("{source}: {}", parts.join(" · ")))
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
    generate_candidate_moves_with_mode(
        parsed,
        item_text,
        pdb,
        prices,
        pricing,
        local_model,
        overrides,
        MoveGenMode::Full,
    )
}

/// Full data-driven candidate move generator backed by `Poe2Db` (`poe2db_1_0.json`) +
/// `LocalFactorModel` + `ModelOverridesFile` + optional `NormalBasePriceTable`.
#[allow(clippy::too_many_arguments)]
pub fn generate_candidate_moves_with_model_and_bases(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    pricing: &V3PriceVerdict,
    local_model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    normal_bases: &NormalBasePriceTable,
) -> (Vec<CandidateMove>, Vec<String>) {
    generate_candidate_moves_with_mode_and_bases(
        parsed,
        item_text,
        pdb,
        prices,
        pricing,
        local_model,
        overrides,
        normal_bases,
        MoveGenMode::Full,
    )
}

/// Data-driven candidate move generator parameterized by [`MoveGenMode`] (`Full` for root moves,
/// `Continuation` for Depth-2 Bellman branch lookahead `V_1(s')`).
#[allow(clippy::too_many_arguments)]
pub fn generate_candidate_moves_with_mode(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    pricing: &V3PriceVerdict,
    local_model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    mode: MoveGenMode,
) -> (Vec<CandidateMove>, Vec<String>) {
    let empty_bases = NormalBasePriceTable::default();
    generate_candidate_moves_with_mode_and_bases(
        parsed,
        item_text,
        pdb,
        prices,
        pricing,
        local_model,
        overrides,
        &empty_bases,
        mode,
    )
}

/// Data-driven candidate move generator parameterized by [`MoveGenMode`] and an optional
/// [`NormalBasePriceTable`] for grounding Normal base restart costs in the MDP solver.
#[allow(clippy::too_many_arguments)]
pub fn generate_candidate_moves_with_mode_and_bases(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    pricing: &V3PriceVerdict,
    local_model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    normal_bases: &NormalBasePriceTable,
    mode: MoveGenMode,
) -> (Vec<CandidateMove>, Vec<String>) {
    let is_full = mode == MoveGenMode::Full;
    let mut moves = if is_full {
        vec![finish::sell_as_is()]
    } else {
        Vec::new()
    };
    let mut warnings: Vec<String> = Vec::new();

    if parsed.corrupted {
        warnings.push(format!(
            "Item is {} — crafting locked; sell as-is.",
            parsed.lock_reason.as_deref().unwrap_or("Corrupted")
        ));
    }
    if parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique") {
        return (moves, warnings);
    }

    let ctx = MoveContext::new_with_bases(
        parsed,
        item_text,
        pdb,
        prices,
        pricing,
        local_model,
        overrides,
        normal_bases,
    );

    if ctx.category == poe2_craft_solver::CAT_TABLET {
        moves.extend(tablet::tablet_moves_with_mode(&ctx, mode, &mut warnings));
        return (moves, warnings);
    }

    if is_full && let Some(cliff_warn) = finish::detect_valuation_cliff_warning(&ctx) {
        warnings.push(cliff_warn);
    }

    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    if !is_fractured && parsed.ilvl >= 65 && is_combined_hybrid_es_trap(parsed) {
        warnings.push("Combined Hybrid %ES (>100% / >110% chest) detected — a Forgemark is not offered on the merged %ES line, because it could remove two mods at once.".to_string());
    }

    if ctx.has_veiled {
        let pending_forgemark = rules::has_pending_forgemark_or_bloodmark(item_text);
        let can_defer_reveal = has_legal_opposite_side_deferred_craft(&ctx);
        if pending_forgemark {
            // Emit real-EV Forgemark / Bloodmark reveal in BOTH `Full` and `Continuation` modes
            // (including on already-fractured post-Breach states holding a preserved mark!).
            moves.extend(finish::reveal_pending_forgemarks_with_mode(&ctx, mode));
            if is_full {
                if is_fractured || !can_defer_reveal {
                    warnings.push("Item holds an unrevealed modifier — unveil at the Well of Souls / Reforging Bench before crafting.".to_string());
                }
                moves.extend(finish::quality_and_iron_runes(&ctx));
            }
            // Live-verified PoE2 1.0.1: while unfractured (`!is_fractured`), legal pre-reveal
            // actions remain available: `Essence of the Breach` (strictly blocked once fractured),
            // `Fracturing Orb` when `>= 4` OTHER fracturable explicit mods exist (k43 — unrevealed
            // Forgemark/Bloodmark mods do NOT count toward the 4-mod gate and cannot be fractured
            // by the orb, so revealing afterwards fractures the pending mark(s) too!), open-slot
            // Exalts, and stacking a 2nd Forgemark/Bloodvial when 1 mark is pending.
            if ctx.is_rare && !is_fractured {
                moves.extend(essences::breach_with_mode(&ctx, mode, &mut warnings));
                moves.extend(chaos::fracturing_orb(&ctx, mode, &mut warnings));
                if !pdb.is_empty() {
                    moves.extend(open_slot::greater_exalt_with_mode(&ctx, mode, &mut warnings));
                    moves.extend(open_slot::greater_exaltation_with_mode(&ctx, mode, &mut warnings));
                    if is_full {
                        moves.extend(open_slot::catalysed_exalt(&ctx, &mut warnings));
                        moves.extend(open_slot::catalysed_greater_exaltation(&ctx, &mut warnings));
                    }
                    if rules::count_pending_forgemarks_or_bloodmarks(parsed, ctx.category) == 1 {
                        moves.extend(forgemark::one_or_two_with_mode(&ctx, mode, &mut warnings));
                    }
                }
            }
            return (moves, warnings);
        }
        // Unrevealed Desecrated Prefix/Suffix: evaluate REAL Well of Souls (1x3) & Abyssal Echoes
        // (2x3) unveil EV AND allow legal pre-unveil moves (open-slot Exalt / Greater Exaltation /
        // Catalysing Exaltation and Forgemark on OTHER non-veiled mods).
        moves.extend(finish::unveil_desecrated_with_mode(&ctx, mode));
        if !can_defer_reveal {
            warnings.push("Item holds an unrevealed modifier — unveil at the Well of Souls / Reforging Bench before crafting.".to_string());
        }
        if is_full {
            moves.extend(finish::quality_and_iron_runes(&ctx));
        }
        if ctx.is_rare && !pdb.is_empty() {
            moves.extend(open_slot::greater_exalt_with_mode(&ctx, mode, &mut warnings));
            moves.extend(open_slot::greater_exaltation_with_mode(&ctx, mode, &mut warnings));
            if is_full {
                moves.extend(open_slot::catalysed_exalt(&ctx, &mut warnings));
                moves.extend(open_slot::catalysed_greater_exaltation(&ctx, &mut warnings));
            }
            moves.extend(forgemark::one_or_two_with_mode(&ctx, mode, &mut warnings));
        }
        return (moves, warnings);
    }

    if is_full {
        if let Some(mdp_mv) = mdp_policy::optimal_mdp_move(&ctx) {
            moves.push(mdp_mv);
        }
        moves.extend(finish::quality_and_iron_runes(&ctx));
        moves.extend(finish::catalyse(&ctx, &mut warnings));
    }
    if !ctx.is_rare {
        moves.extend(magic::normal_or_magic_with_mode(&ctx, mode, &mut warnings));
        if ctx.parsed.rarity.eq_ignore_ascii_case("Magic") && !pdb.is_empty() {
            moves.extend(forgemark::one_or_two_with_mode(&ctx, mode, &mut warnings));
        }
        return (moves, warnings);
    }

    moves.extend(flux::void_flux(&ctx, &mut warnings));
    moves.extend(flux::elemental_flux_hybrid(&ctx, &mut warnings));
    moves.extend(essences::breach_with_mode(&ctx, mode, &mut warnings));
    moves.extend(essences::horror_with_mode(&ctx, mode, &mut warnings));

    // All remaining moves draw from the real mod pools.
    if pdb.is_empty() {
        warnings.push(
            "poe2db_1_0.json not loaded — pool-based moves (Desecrate, Lord Omens, Exalt, Forgemark, Whittle) skipped."
                .to_string(),
        );
        return (moves, warnings);
    }
    if !is_full {
        moves.extend(chaos::fracturing_orb(&ctx, mode, &mut warnings));
        moves.extend(forgemark::one_or_two_with_mode(&ctx, mode, &mut warnings));
    }
    moves.extend(essences::perfect_essences_and_alloys_with_mode(&ctx, mode, &mut warnings));
    moves.extend(essences::essence_of_the_abyss_with_mode(&ctx, mode, &mut warnings));
    moves.extend(essences::socket_astrid(&ctx, mode, &mut warnings));
    moves.extend(open_slot::desecrate_with_mode(&ctx, mode, &mut warnings));
    moves.extend(open_slot::full_side_desecrate_with_mode(&ctx, mode, &mut warnings));
    moves.extend(open_slot::omen_of_light_with_mode(&ctx, mode, &mut warnings));
    moves.extend(open_slot::greater_exalt_with_mode(&ctx, mode, &mut warnings));
    moves.extend(open_slot::greater_exaltation_with_mode(&ctx, mode, &mut warnings));
    if is_full {
        moves.extend(open_slot::catalysed_exalt(&ctx, &mut warnings));
        moves.extend(open_slot::catalysed_greater_exaltation(&ctx, &mut warnings));
    }
    moves.extend(cycle::two_fractured_sides(&ctx, &mut warnings));
    if is_full {
        moves.extend(forgemark::one_or_two_with_mode(&ctx, mode, &mut warnings));
    }
    moves.extend(chaos::fractured_lone_mod_chaos_with_mode(&ctx, mode, &mut warnings));
    moves.extend(chaos::whittle_with_mode(&ctx, mode, &mut warnings));
    moves.extend(chaos::annul_rare_with_mode(&ctx, mode, &mut warnings));
    if is_full {
        moves.extend(chaos::fracturing_orb(&ctx, mode, &mut warnings));
    }
    (moves, warnings)
}
