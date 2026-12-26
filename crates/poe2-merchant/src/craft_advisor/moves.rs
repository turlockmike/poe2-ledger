//! Curated PoE2 1.0 Mechanical Move Generator (`craft_advisor::moves`).
//!
//! Emits ONLY sensible, mechanically legal, trap-guarded candidate crafting moves for an item's
//! exact state (typically 2–6 moves) plus `STOP & Sell As-Is`, each carrying concrete synthesized
//! outcome item texts and real `poe2db_1_0.json` probabilities.
//!
//! Zero brute-force junk, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, add_horror_and_project_runes, remove_mod_and_add,
    replace_ele_res_with_chaos_res, set_catalyst_quality,
};
use crate::poe2price::{Poe2PriceModFactor, project_unfinished_defences_for_poe2price};
use crate::v3_pricer::V3PriceVerdict;
use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, SLOT_AMULET, SLOT_BELT,
    SLOT_BODY, SLOT_BOOTS, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_RING, slot_category,
    slot_key_to_id,
};
use poe2_craft_solver::{
    ParsedItem, ParsedMod, Poe2Db, SolverPrices, compute_finishing_cost, has_unrevealed_veil,
    state_from_parsed,
};
use std::collections::HashSet;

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
/// Stage A `poe2price -m` `mod_factors` (strips roll ranges, `(fractured)/(crafted)/(desecrated)/
/// (implicit)/(local)` tags, and replaces numeric literals with `#`).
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
        } else {
            let ch = low[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Look up the multiplicative price factor for `mod_text` from Stage A `poe2price -m`
/// `mod_factors` (clamped to `[0.5, 25.0]`). Returns `None` if `factors` is empty or no matching
/// concrete/pseudo factor is found.
pub fn lookup_mod_factor(mod_text: &str, factors: &[Poe2PriceModFactor]) -> Option<f64> {
    if factors.is_empty() || mod_text.trim().is_empty() {
        return None;
    }
    let target_tmpl = normalize_mod_for_factor_match(mod_text);
    if target_tmpl.is_empty() {
        return None;
    }

    // 1. Exact number-agnostic template match (combines concrete + `(Local)` feature if both exist)
    let mut concrete_prod = 1.0f64;
    let mut concrete_hits = 0u32;
    for f in factors {
        if !f.factor.is_finite() || f.factor <= 0.0 || f.text.trim().is_empty() {
            continue;
        }
        if f.text.trim().starts_with("pseudo_") {
            continue;
        }
        let f_tmpl = normalize_mod_for_factor_match(&f.text);
        if f_tmpl == target_tmpl {
            concrete_prod *= f.factor;
            concrete_hits += 1;
        }
    }
    if concrete_hits > 0 {
        return Some(concrete_prod.clamp(0.5, 25.0));
    }

    // 2. Fallback to `pseudo_total_*` / stat-key match when `poe2price -m` aggregated the stat
    let pseudo_key: Option<&str> = if target_tmpl.contains("to fire resistance") && !target_tmpl.contains("minions") {
        Some("pseudo_total_fire_resistance")
    } else if target_tmpl.contains("to cold resistance") && !target_tmpl.contains("minions") {
        Some("pseudo_total_cold_resistance")
    } else if target_tmpl.contains("to lightning resistance") && !target_tmpl.contains("minions") {
        Some("pseudo_total_lightning_resistance")
    } else if target_tmpl.contains("to chaos resistance") && !target_tmpl.contains("minions") {
        Some("pseudo_total_chaos_resistance")
    } else if target_tmpl.contains("all elemental resistances") && !target_tmpl.contains("minions") {
        Some("pseudo_total_elemental_resistance")
    } else if target_tmpl.contains("to maximum life") && !target_tmpl.contains("minions") {
        Some("pseudo_total_life")
    } else if target_tmpl.contains("increased movement speed") && !target_tmpl.contains("minions") {
        Some("pseudo_increased_movement_speed")
    } else {
        None
    };

    if let Some(pk) = pseudo_key {
        for f in factors {
            if f.factor.is_finite()
                && f.factor > 0.0
                && f.text.trim().eq_ignore_ascii_case(pk)
            {
                return Some(f.factor.clamp(0.5, 25.0));
            }
        }
    }
    None
}

/// One concrete branch outcome emitted by the move generator before batch pricing.
#[derive(Clone, Debug)]
pub struct CandidateOutcome {
    pub label: String,
    pub prob: f64,
    pub is_hit: bool,
    /// Concrete synthesized item text to price via `poe2price -m`.
    /// `None` reuses the root item's unified value (`STOP`).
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
    /// Zero-downside moves (`STOP`, `FINISH`, open-slot `DESECRATE`/`EXALT`, `VOID FLUX`) only
    /// need `net_div >= min_craft_net_div.max(0.05)` instead of the `0.10 * downside` hurdle.
    pub is_zero_risk: bool,
    pub outcomes: Vec<CandidateOutcome>,
    pub plan_steps: Vec<String>,
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn price_div_or(prices: &SolverPrices, name: &str, fallback_chaos: f64) -> f64 {
    let c = prices.price_chaos(name).unwrap_or(fallback_chaos);
    round_4dp(c / prices.effective_cpd())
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

/// True when `parsed` exhibits the PoE2 Combined Hybrid `%ES` trap (`> 100%` explicit `%ES` on
/// Gloves/Boots/Helmet/Focus/Shield, or `> 110%` on Body Armour), where `Incurable Hide` is
/// structurally dangerous/blocked.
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
            || (low.contains("increased") && low.contains("energy shield") && !low.contains("recharge"))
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

/// True if modifier `m` is a high-value keeper modifier that should NEVER be treated as junk
/// for Forgemarks, Whittling, or random rerolls.
pub fn is_keeper_mod(m: &ParsedMod, slot_id: u8) -> bool {
    if m.fractured {
        return true;
    }
    let low = m.text.to_ascii_lowercase();
    let v = first_number(&low);

    // Crafted chase & build-defining uniques/essences
    if low.contains("effect of socketed augment")
        || low.contains("to maximum quality")
        || low.contains("melee splash")
        || low.contains("corrupted blood cannot")
        || low.contains("spirit reservation efficiency")
    {
        return true;
    }
    // +Level of skills
    if low.contains("level of all ") && low.contains(" skills") {
        return true;
    }
    // Spirit
    if low.contains("to spirit") && !low.contains("increased") && v >= 20.0 {
        return true;
    }
    // Movement speed on boots
    if slot_id == SLOT_BOOTS && low.contains("increased movement speed") && v >= 25.0 {
        return true;
    }
    // Minion modifiers on jewellery / focus / helmet / sceptre
    if low.contains("minion")
        && (low.contains("critical")
            || low.contains("increased damage")
            || low.contains("attack and cast speed")
            || low.contains("maximum life")
            || low.contains("elemental resistances"))
    {
        return true;
    }
    // Local Energy Shield on INT armour/focus
    if matches!(
        slot_id,
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_BODY | SLOT_FOCUS
    ) {
        if low.contains("to maximum energy shield") && v >= 55.0 {
            return true;
        }
        if low.contains("increased energy shield") && !low.contains("recharge") && v >= 55.0 {
            return true;
        }
        if low.contains("increased energy shield")
            && (low.contains("stun threshold") || low.contains("maximum life") || low.contains("maximum mana"))
            && v >= 28.0
        {
            return true;
        }
    }
    // Resistances (T1/T2 single-ele, Chaos, All Ele, and T1/T2 Desecrated Dual Res)
    if low.contains("to chaos resistance") && !low.contains("minions") && v >= 19.0 {
        return true;
    }
    if low.contains("and chaos resistance") && !low.contains("minions") && v >= 12.0 {
        return true;
    }
    if low.contains("to all elemental resistances") && !low.contains("minions") && v >= 12.0 {
        return true;
    }
    if low.contains(" and ")
        && low.contains("resistances")
        && !low.contains("minions")
        && v >= 14.0
    {
        return true;
    }
    if (low.contains("to fire resistance")
        || low.contains("to cold resistance")
        || low.contains("to lightning resistance"))
        && !low.contains("minions")
        && v >= 35.0
    {
        return true;
    }
    // Life / Rarity / Attributes / Caster / Crit
    if low.contains("to maximum life") && !low.contains("minions") {
        let min_life = if matches!(slot_id, SLOT_RING | SLOT_AMULET) {
            65.0
        } else {
            95.0
        };
        if v >= min_life {
            return true;
        }
    }
    if low.contains("rarity of items found") && v >= 15.0 {
        return true;
    }
    if low.contains("to all attributes") && v >= 18.0 {
        return true;
    }
    if (low.contains("to intelligence")
        || low.contains("to dexterity")
        || low.contains("to strength"))
        && v >= 26.0
    {
        return true;
    }
    if low.contains("increased cast speed") && !low.contains("minions") && v >= 17.0 {
        return true;
    }
    if low.contains("increased spell damage") && v >= 60.0 {
        return true;
    }
    if (low.contains("critical hit chance") || low.contains("critical damage bonus")) && v >= 22.0 {
        return true;
    }
    if m.tier > 0 && m.tier <= 2 && m.is_good {
        return true;
    }
    false
}

fn is_single_ele_res_suffix(m: &ParsedMod) -> bool {
    if m.side != "suffix" || m.fractured || m.crafted || m.desecrated {
        return false;
    }
    let low = m.text.to_ascii_lowercase();
    if low.contains("minions") || low.contains("all elemental") || low.contains("chaos") {
        return false;
    }
    let is_ele = low.contains("to fire resistance")
        || low.contains("to cold resistance")
        || low.contains("to lightning resistance");
    if !is_ele {
        return false;
    }
    // T1-T3 elemental res (>= 30% or tier 1..=3)
    (m.tier > 0 && m.tier <= 3) || first_number(&low) >= 30.0
}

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

fn count_minion_mods(parsed: &ParsedItem) -> usize {
    parsed
        .mods
        .iter()
        .filter(|m| {
            let low = m.text.to_ascii_lowercase();
            low.contains("minion") && !low.contains("melee splash")
        })
        .count()
}

/// Detect a Catalyst-scalable `+3` skill modifier on an Amulet:
/// returns `(catalyst_item_name, catalyst_quality_kind, target_label)`.
/// Note: `+3 Projectile` and `+3 Trap` have empty Catalyst `ImplicitTags` in PoE2 1.0.1 and
/// CANNOT be scaled to `+4`.
fn amulet_scalable_plus3_skill(parsed: &ParsedItem) -> Option<(&'static str, &'static str, &'static str)> {
    for m in &parsed.mods {
        let low = m.text.to_ascii_lowercase();
        if !low.contains("level of all ") || !low.contains(" skills") {
            continue;
        }
        let val = first_number(&low);
        if val < 3.0 {
            continue;
        }
        if low.contains("minion") {
            return Some(("Necrotic Catalyst", "Minion Modifiers", "+4 Minion"));
        }
        if low.contains("spell") {
            return Some(("Sibilant Catalyst", "Caster Modifiers", "+4 Spell"));
        }
        if low.contains("melee") {
            return Some(("Reaver Catalyst", "Attack Modifiers", "+4 Melee"));
        }
    }
    None
}

fn is_breach_ring(parsed: &ParsedItem) -> bool {
    parsed
        .base_type
        .to_ascii_lowercase()
        .contains("breach ring")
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
                let hide = prices.price_chaos("Incurable Hide").unwrap_or(f64::INFINITY);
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

/// Structural PoE2 1.0 mutual-exclusion family/group key for modifier text so family conflicts
/// (such as `+1 Spell Skills` vs `+1 Minion Skills` on Focus, both `IncreaseSocketedGemLevel`)
/// are enforced BOTH when `poe2db_1_0.json` is loaded AND when running with `Poe2Db::empty()`.
fn structural_mod_group(text: &str) -> Option<&'static str> {
    let low = text.to_ascii_lowercase();
    if low.contains("level of all ") && low.contains(" skills") {
        return Some("IncreaseSocketedGemLevel");
    }
    if low.contains("to maximum energy shield")
        && !low.contains("minions")
        && !low.contains("increased")
    {
        return Some("LocalEnergyShield");
    }
    if low.contains("increased energy shield")
        && !low.contains("recharge")
        && !low.contains("minions")
        && !low.contains("stun threshold")
        && !low.contains("maximum life")
        && !low.contains("maximum mana")
    {
        return Some("LocalIncreasedEnergyShieldPercent");
    }
    if low.contains("increased energy shield") && low.contains("stun threshold") {
        return Some("LocalIncreasedEnergyShieldStunThreshold");
    }
    if low.contains("increased spell damage") && !low.contains("mana") {
        return Some("SpellDamage");
    }
    if low.contains("increased movement speed") && !low.contains("minions") {
        return Some("MovementVelocity");
    }
    if low.contains("to spirit") && !low.contains("increased") {
        return Some("Spirit");
    }
    if low.contains("to maximum life") && !low.contains("minions") && !low.contains("increased") {
        return Some("IncreasedLife");
    }
    if low.contains("to maximum mana") && !low.contains("increased") {
        return Some("IncreasedMana");
    }
    if low.contains("to chaos resistance") && !low.contains("minions") {
        return Some("ChaosResistance");
    }
    if low.contains("to fire resistance") && !low.contains("minions") {
        return Some("FireResistance");
    }
    if low.contains("to cold resistance") && !low.contains("minions") {
        return Some("ColdResistance");
    }
    if low.contains("to lightning resistance") && !low.contains("minions") {
        return Some("LightningResistance");
    }
    if low.contains("to all elemental resistances") && !low.contains("minions") {
        return Some("AllResistances");
    }
    if low.contains("increased cast speed") && !low.contains("minions") {
        return Some("IncreasedCastSpeed");
    }
    if low.contains("to intelligence") {
        return Some("Intelligence");
    }
    if low.contains("to dexterity") {
        return Some("Dexterity");
    }
    if low.contains("to strength") {
        return Some("Strength");
    }
    if low.contains("to all attributes") {
        return Some("AllAttributes");
    }
    if low.contains("minions deal") && low.contains("increased damage") {
        return Some(if low.contains("hit recently") {
            "IncreasedMinionDamageIfYouHitEnemy"
        } else {
            "MinionDamage"
        });
    }
    if low.contains("rarity of items found") {
        return Some("ItemFoundRarityIncrease");
    }
    None
}

/// True when `candidate_line` shares a mutually exclusive modifier family/group with ANY kept
/// modifier (especially Fractured mods!) in `kept_mods`.
fn candidate_conflicts_with_kept(
    candidate_line: &str,
    kept_mods: &[&ParsedMod],
    slot_key: &str,
    side: &str,
    is_desecrated_pool: bool,
    pdb: &Poe2Db,
) -> bool {
    let cand_struct = structural_mod_group(candidate_line);
    let cand_db_fam = if !pdb.is_empty() {
        let (f, _, _) =
            pdb.lookup_mod_meta_with_tier(slot_key, side, "", candidate_line, is_desecrated_pool);
        if !f.is_empty() {
            Some(f)
        } else {
            let (f2, _, _) = pdb.lookup_mod_meta_with_tier(
                slot_key,
                side,
                "",
                candidate_line,
                !is_desecrated_pool,
            );
            (!f2.is_empty()).then_some(f2)
        }
    } else {
        None
    };

    for m in kept_mods {
        if let (Some(cg), Some(mg)) = (cand_struct, structural_mod_group(&m.text))
            && cg == mg
        {
            return true;
        }
        if let Some(ref cf) = cand_db_fam {
            if !m.family.is_empty() && m.family.eq_ignore_ascii_case(cf) {
                return true;
            }
            if !pdb.is_empty() {
                let (mf, _, _) = pdb.lookup_mod_meta_with_tier(
                    slot_key,
                    &m.side,
                    &m.name,
                    &m.text,
                    m.desecrated,
                );
                if !mf.is_empty() && mf.eq_ignore_ascii_case(cf) {
                    return true;
                }
            }
        }
    }
    false
}

/// Compute single-draw probability of hitting the specific T1 `chase_line` target (used by
/// `2-Frac Side Cycle` so `p_hit_cycle` reflects realistic 3-choice unveil odds `<= 0.25` rather
/// than summing every chase mod in the entire pool).
fn single_draw_prob_for_specific_chase(
    parsed: &ParsedItem,
    side: &str,
    replacing_idx: Option<usize>,
    chase_line: &str,
    pdb: &Poe2Db,
) -> f64 {
    if pdb.is_empty() {
        return 0.07;
    }
    let existing_fams: HashSet<String> = parsed
        .mods
        .iter()
        .enumerate()
        .filter(|&(i, m)| replacing_idx != Some(i) && m.side == side && !m.family.is_empty())
        .map(|(_, m)| m.family.clone())
        .collect();
    let (tiers, _) = pdb.build_mod_pool(
        &parsed.slot_key,
        side,
        0,
        parsed.ilvl.max(1),
        &existing_fams,
    );
    let core_tot: f64 = tiers.iter().map(|t| t.weight as f64).sum();
    if core_tot <= 0.0 {
        return 0.07;
    }
    let (cand_fam, _, _) =
        pdb.lookup_mod_meta_with_tier(&parsed.slot_key, side, "", chase_line, false);
    let cand_struct = structural_mod_group(chase_line);
    let target_w: f64 = tiers
        .iter()
        .filter(|t| {
            t.tier <= 1
                && ((!cand_fam.is_empty() && t.family.eq_ignore_ascii_case(&cand_fam))
                    || (cand_struct.is_some() && structural_mod_group(&t.text) == cand_struct))
        })
        .map(|t| t.weight as f64)
        .sum();
    if target_w > 0.0 {
        (target_w / core_tot).clamp(0.015, 0.09)
    } else {
        0.06
    }
}

/// Representative `(chase_hit_line, mid_hit_line, miss_line, single_hit_prob, single_mid_prob)`
/// for open-slot / Forgemark / Whittle / 2-Frac Cycle pools, computed from `poe2db` when loaded
/// with accurate PoE2 1.0 slot defaults when `pdb` is empty.
///
/// `replacing_idx`: index of the mod being replaced (excluded from kept-mod family conflicts so
/// replacing T3 `+70 ES` on Focus still allows targeting T1 `+85 ES`!).
fn representative_pool_outcomes(
    parsed: &ParsedItem,
    side: &str,
    min_ilvl: u8,
    is_desecrated_pool: bool,
    lord_filter: Option<&str>,
    replacing_idx: Option<usize>,
    pdb: &Poe2Db,
) -> (String, String, String, f64, f64) {
    let slot_id = slot_key_to_id(&parsed.slot_key);
    let kept_mods: Vec<&ParsedMod> = parsed
        .mods
        .iter()
        .enumerate()
        .filter(|&(i, _)| replacing_idx != Some(i))
        .map(|(_, m)| m)
        .collect();
    let existing_fams: HashSet<String> = kept_mods
        .iter()
        .filter(|m| m.side == side && !m.family.is_empty())
        .map(|m| m.family.clone())
        .collect();

    // Pick concrete representative hit/mid/miss lines first so `p_chase_single` reflects the
    // realistic probability of hitting the T1 chase pool (capped <= 0.14 so 3-choice unveil odds
    // stay honest <= 36% instead of attributing ALL T1+T2 mod weights to a single best T1 mod!).
    let (chase_line, mid_line, miss_line) = default_representative_lines(
        slot_id,
        side,
        lord_filter,
        is_desecrated_pool,
        parsed,
        &kept_mods,
        pdb,
    );

    // Try real `poe2db` pool weights when available
    let (p_chase_single, p_mid_single) = if !pdb.is_empty() {
        let (tiers, _) = pdb.build_mod_pool(
            &parsed.slot_key,
            side,
            min_ilvl,
            parsed.ilvl.max(1),
            &existing_fams,
        );
        let core_tot: f64 = tiers.iter().map(|t| t.weight as f64).sum();
        if core_tot > 0.0 {
            let t1_chase_w: f64 = tiers
                .iter()
                .filter(|t| t.tier <= 1 && is_chase_pool_text(&t.text, slot_id))
                .map(|t| t.weight as f64)
                .sum();
            let mid_w: f64 = tiers
                .iter()
                .filter(|t| t.tier <= 3 && is_mid_pool_text(&t.text, slot_id))
                .map(|t| t.weight as f64)
                .sum();
            let mut pc = (t1_chase_w / core_tot).clamp(0.025, 0.13);
            let mut pm = ((mid_w - t1_chase_w).max(0.0) / core_tot).clamp(0.08, 0.30);
            if lord_filter == Some("amanamu") {
                // Omen of the Liege guarantees 1 of the 3 Well options comes from the 3-mod
                // Amanamu Ring prefix pool (Remnants / conditional Minion Dmg / Ignite).
                pc = 0.11;
                pm = 0.22;
            } else if is_desecrated_pool {
                pc = pc.clamp(0.03, 0.14);
            }
            (pc, pm)
        } else {
            default_pool_probs(lord_filter, is_desecrated_pool)
        }
    } else {
        default_pool_probs(lord_filter, is_desecrated_pool)
    };

    (chase_line, mid_line, miss_line, p_chase_single, p_mid_single)
}

fn default_pool_probs(lord_filter: Option<&str>, is_desecrated_pool: bool) -> (f64, f64) {
    if lord_filter == Some("amanamu") {
        (0.11, 0.22)
    } else if is_desecrated_pool {
        (0.07, 0.18)
    } else {
        (0.08, 0.20)
    }
}

fn is_chase_pool_text(text: &str, slot_id: u8) -> bool {
    let low = text.to_ascii_lowercase();
    if low.contains("level of all ") && low.contains(" skills") {
        return true;
    }
    if low.contains("to spirit") || low.contains("movement speed") || low.contains("minion") {
        return true;
    }
    if matches!(
        slot_id,
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_BODY | SLOT_FOCUS
    ) && low.contains("energy shield")
        && !low.contains("recharge")
    {
        return true;
    }
    low.contains("chaos resistance")
        || low.contains("rarity of items found")
        || low.contains("critical damage bonus")
        || low.contains("spell damage")
}

fn is_mid_pool_text(text: &str, _slot_id: u8) -> bool {
    let low = text.to_ascii_lowercase();
    low.contains("resistance")
        || low.contains("maximum life")
        || low.contains("maximum energy shield")
        || low.contains("intelligence")
        || low.contains("all attributes")
        || low.contains("cast speed")
        || low.contains("attack speed")
        || low.contains("rarity")
}

#[allow(clippy::too_many_arguments)]
fn pick_non_conflicting(
    candidates: &[&str],
    kept_mods: &[&ParsedMod],
    slot_key: &str,
    side: &str,
    is_desecrated_pool: bool,
    pdb: &Poe2Db,
    exclude: Option<&str>,
    fallback: &str,
) -> String {
    for &cand in candidates {
        if exclude.is_some_and(|ex| ex == cand) {
            continue;
        }
        if !candidate_conflicts_with_kept(cand, kept_mods, slot_key, side, is_desecrated_pool, pdb)
        {
            return cand.to_string();
        }
    }
    fallback.to_string()
}

fn default_representative_lines(
    slot_id: u8,
    side: &str,
    lord_filter: Option<&str>,
    is_desecrated_pool: bool,
    parsed: &ParsedItem,
    kept_mods: &[&ParsedMod],
    pdb: &Poe2Db,
) -> (String, String, String) {
    let sk = parsed.slot_key.as_str();

    if side == "prefix" {
        if lord_filter == Some("amanamu") && slot_id == SLOT_RING {
            // PoE2 1.0 verified Amanamu Ring Prefix pool has ONLY conditional Minion Damage
            // ("if you've Hit Recently"), Remnant effect, and Ignite magnitude — NEVER core
            // unconditional `Minions deal 22% increased Damage`.
            let chase = pick_non_conflicting(
                &[
                    "Minions deal 20% increased Damage if you've Hit Recently",
                    "+82 to maximum Life",
                    "+44 to maximum Energy Shield",
                ],
                kept_mods,
                sk,
                side,
                is_desecrated_pool,
                pdb,
                None,
                "+72 to maximum Life",
            );
            let mid = pick_non_conflicting(
                &[
                    "+72 to maximum Life",
                    "+44 to maximum Energy Shield",
                    "16% increased Rarity of Items found",
                ],
                kept_mods,
                sk,
                side,
                is_desecrated_pool,
                pdb,
                Some(&chase),
                "+72 to maximum Life",
            );
            return (
                chase,
                mid,
                "Remnants you create have 11% increased effect".to_string(),
            );
        }
        match slot_id {
            SLOT_RING => {
                let chase_cands: &[&str] = if count_minion_mods(parsed) >= 1 {
                    &[
                        "Minions deal 20% increased Damage",
                        "+82 to maximum Life",
                        "+44 to maximum Energy Shield",
                        "18% increased Rarity of Items found",
                    ]
                } else {
                    &[
                        "+82 to maximum Life",
                        "+44 to maximum Energy Shield",
                        "18% increased Rarity of Items found",
                    ]
                };
                let chase = pick_non_conflicting(
                    chase_cands,
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    None,
                    "+72 to maximum Life",
                );
                let mid = pick_non_conflicting(
                    &[
                        "+72 to maximum Life",
                        "+44 to maximum Energy Shield",
                        "16% increased Rarity of Items found",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    Some(&chase),
                    "+44 to maximum Energy Shield",
                );
                (chase, mid, "+24 to Accuracy Rating".to_string())
            }
            SLOT_AMULET => {
                let chase = pick_non_conflicting(
                    &[
                        "+44 to Spirit",
                        "+78 to maximum Energy Shield",
                        "+85 to maximum Life",
                        "18% increased Rarity of Items found",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    None,
                    "+44 to Spirit",
                );
                let mid = pick_non_conflicting(
                    &[
                        "+78 to maximum Energy Shield",
                        "+85 to maximum Life",
                        "18% increased Rarity of Items found",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    Some(&chase),
                    "+78 to maximum Energy Shield",
                );
                (chase, mid, "+28 to Accuracy Rating".to_string())
            }
            SLOT_FOCUS => {
                // Enforce family mutual exclusion (e.g. `+1 Spell Skills` and `+1 Minion Skills`
                // both belong to `IncreaseSocketedGemLevel` on Focus!). When `%ES` and `+1 Spell`
                // are already fractured/kept, `T1 +85 to maximum Energy Shield` is selected cleanly.
                let chase_cands: &[&str] = if is_desecrated_pool {
                    &[
                        "+85 to maximum Energy Shield",
                        "96% increased Energy Shield",
                        "+1 to Level of all Minion Skills",
                        "82% increased Spell Damage",
                        "38% increased Energy Shield + +95 to Stun Threshold",
                    ]
                } else {
                    &[
                        "+85 to maximum Energy Shield",
                        "96% increased Energy Shield",
                        "82% increased Spell Damage",
                        "38% increased Energy Shield + +95 to Stun Threshold",
                    ]
                };
                let chase = pick_non_conflicting(
                    chase_cands,
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    None,
                    "82% increased Spell Damage",
                );
                let mid = pick_non_conflicting(
                    &[
                        "82% increased Spell Damage",
                        "+85 to maximum Energy Shield",
                        "96% increased Energy Shield",
                        "38% increased Energy Shield + +95 to Stun Threshold",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    Some(&chase),
                    "82% increased Spell Damage",
                );
                let miss = pick_non_conflicting(
                    &["+26 to maximum Mana", "+14 to Accuracy Rating"],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    Some(&chase),
                    "+26 to maximum Mana",
                );
                (chase, mid, miss)
            }
            SLOT_BOOTS => {
                let chase_cands: &[&str] = if parsed.ilvl >= 82 {
                    &[
                        "35% increased Movement Speed",
                        "+58 to maximum Energy Shield",
                        "86% increased Energy Shield",
                        "38% increased Energy Shield + +95 to Stun Threshold",
                    ]
                } else {
                    &[
                        "+58 to maximum Energy Shield",
                        "86% increased Energy Shield",
                        "38% increased Energy Shield + +95 to Stun Threshold",
                    ]
                };
                let chase = pick_non_conflicting(
                    chase_cands,
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    None,
                    "+58 to maximum Energy Shield",
                );
                let mid = pick_non_conflicting(
                    &[
                        "+58 to maximum Energy Shield",
                        "74% increased Energy Shield",
                        "+75 to maximum Life",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    Some(&chase),
                    "+75 to maximum Life",
                );
                (chase, mid, "+22 to maximum Mana".to_string())
            }
            SLOT_GLOVES | SLOT_HELMET | SLOT_BODY => {
                let chase = pick_non_conflicting(
                    &[
                        "+78 to maximum Energy Shield",
                        "84% increased Energy Shield",
                        "38% increased Energy Shield + +95 to Stun Threshold",
                        "+85 to maximum Life",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    None,
                    "+85 to maximum Life",
                );
                let mid = pick_non_conflicting(
                    &[
                        "+85 to maximum Life",
                        "+78 to maximum Energy Shield",
                        "84% increased Energy Shield",
                    ],
                    kept_mods,
                    sk,
                    side,
                    is_desecrated_pool,
                    pdb,
                    Some(&chase),
                    "+85 to maximum Life",
                );
                (chase, mid, "+24 to maximum Mana".to_string())
            }
            _ => (
                "+75 to maximum Life".to_string(),
                "16% increased Rarity of Items found".to_string(),
                "+22 to maximum Mana".to_string(),
            ),
        }
    } else {
        // Suffixes
        let (chase_cands, mid_cands, miss_line): (&[&str], &[&str], &str) = match slot_id {
            SLOT_RING | SLOT_AMULET | SLOT_BELT => (
                &[
                    "+25% to Chaos Resistance",
                    "+42% to Cold Resistance",
                    "+42% to Fire Resistance",
                    "+42% to Lightning Resistance",
                    "+28 to Intelligence",
                ],
                &[
                    "+38% to Fire Resistance",
                    "+38% to Cold Resistance",
                    "+38% to Lightning Resistance",
                    "+28 to Intelligence",
                ],
                "14% reduced Ignite Duration on you",
            ),
            SLOT_FOCUS => (
                &[
                    "+25% to Chaos Resistance",
                    "22% increased Cast Speed",
                    "+42% to Cold Resistance",
                    "+42% to Fire Resistance",
                    "+28 to Intelligence",
                ],
                &[
                    "22% increased Cast Speed",
                    "+38% to Fire Resistance",
                    "+38% to Lightning Resistance",
                    "+28 to Intelligence",
                ],
                "14% reduced Ignite Duration on you",
            ),
            _ => (
                &[
                    "+25% to Chaos Resistance",
                    "+42% to Cold Resistance",
                    "+42% to Fire Resistance",
                    "+42% to Lightning Resistance",
                    "+28 to Intelligence",
                ],
                &[
                    "+39% to Lightning Resistance",
                    "+39% to Fire Resistance",
                    "+39% to Cold Resistance",
                    "+28 to Intelligence",
                ],
                "14% reduced Chill Duration on you",
            ),
        };
        let chase = pick_non_conflicting(
            chase_cands,
            kept_mods,
            sk,
            side,
            is_desecrated_pool,
            pdb,
            None,
            "+28 to Intelligence",
        );
        let mid = pick_non_conflicting(
            mid_cands,
            kept_mods,
            sk,
            side,
            is_desecrated_pool,
            pdb,
            Some(&chase),
            "+28 to Intelligence",
        );
        (chase, mid, miss_line.to_string())
    }
}

/// Replace `poe2db` range tokens like `(15—25)` or `(13-17)` with their integer midpoint (`20`, `15`)
/// so synthesized mod lines match real in-game clipboard text cleanly.
fn render_poe2db_midroll_text(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'('
            && let Some(rel_end) = raw[i + 1..].find(')')
        {
            let inner = &raw[i + 1..i + 1 + rel_end];
            let sep = inner
                .find('—')
                .map(|p| (p, '—'.len_utf8()))
                .or_else(|| inner.find('–').map(|p| (p, '–'.len_utf8())))
                .or_else(|| inner.find('-').map(|p| (p, 1)));
            if let Some((pos, sep_len)) = sep
                && let Ok(lo) = inner[..pos].trim().parse::<f64>()
                && let Ok(hi) = inner[pos + sep_len..].trim().parse::<f64>()
            {
                let mid = (lo + hi) * 0.5;
                if (lo.fract().abs() < 1e-6) && (hi.fract().abs() < 1e-6) {
                    out.push_str(&format!("{}", mid.floor() as i64));
                } else {
                    out.push_str(&format!("{mid:.1}"));
                }
                i += rel_end + 2;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Compute exact 3-without-replacement Well of Souls probability for a target modifier in an
/// `N`-mod Abyssal Lord pool forced by `Omen of the Liege` / `Omen of the Blackblooded` /
/// `Omen of the Sovereign`:
/// - `N <= 3` -> **`1.0` (`100%` guaranteed — all `N` options are shown at the Well!)**
/// - `N > 3`  -> **`(3.0 / N).min(1.0)`** (e.g. `N = 4 -> 75%`, `N = 5 -> 60%`).
pub fn lord_omen_target_prob(pool_size: usize) -> f64 {
    if pool_size == 0 {
        return 0.0;
    }
    if pool_size <= 3 {
        1.0
    } else {
        (3.0 / (pool_size as f64)).clamp(0.05, 1.0)
    }
}

/// Emit a deterministic/exact-odds Lord Omen open-slot Desecration move backed directly by
/// `Poe2Db::lord_desecrated_pool` (with verified PoE2 1.0 fallback pools when `pdb.is_empty()`).
#[allow(clippy::too_many_arguments)]
fn build_exact_lord_open_desecrate_move(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    side: &str,
    lord_key: &str,
    omen_name: &str,
    lord_display: &str,
    bone_name: &str,
    total_cost: f64,
    need_side_necro: bool,
    side_necro_name: &str,
    target_slot: String,
    move_id: &str,
    preferred_substrings: &[&str],
    fallback_pool: &[&str],
) -> Option<CandidateMove> {
    let existing_fams: HashSet<String> = parsed
        .mods
        .iter()
        .filter(|m| m.side == side && !m.family.is_empty())
        .map(|m| m.family.clone())
        .collect();
    let kept_mods: Vec<&ParsedMod> = parsed.mods.iter().collect();

    // Read real Lord pool directly from poe2db_1_0.json when loaded, otherwise use verified 1.0 fallback.
    let pool_lines: Vec<String> = if !pdb.is_empty() {
        let raw_pool = pdb.lord_desecrated_pool(
            &parsed.slot_key,
            side,
            lord_key,
            parsed.ilvl.max(1),
            &existing_fams,
        );
        raw_pool
            .into_iter()
            .map(|m| render_poe2db_midroll_text(&m.text))
            .filter(|t| {
                !t.trim().is_empty()
                    && !candidate_conflicts_with_kept(t, &kept_mods, &parsed.slot_key, side, true, pdb)
            })
            .collect()
    } else {
        fallback_pool
            .iter()
            .map(|s| (*s).to_string())
            .filter(|t| {
                !candidate_conflicts_with_kept(t, &kept_mods, &parsed.slot_key, side, true, pdb)
            })
            .collect()
    };

    if pool_lines.is_empty() {
        return None;
    }

    // Pick the preferred target mod present in the eligible Lord pool.
    let target_idx = preferred_substrings
        .iter()
        .find_map(|needle| {
            let nl = needle.to_ascii_lowercase();
            pool_lines
                .iter()
                .position(|l| l.to_ascii_lowercase().contains(&nl))
        })?;
    let target_line = pool_lines[target_idx].clone();
    let pool_n = pool_lines.len();
    let p_target = lord_omen_target_prob(pool_n);

    let omen_prefix = if need_side_necro {
        format!("{side_necro_name} + {omen_name} + ")
    } else {
        format!("{omen_name} + ")
    };
    let short_omen = omen_name.strip_prefix("Omen of the ").unwrap_or(omen_name);
    let side_title = if side == "prefix" { "Prefix" } else { "Suffix" };

    let mut outcomes = vec![CandidateOutcome {
        label: if pool_n <= 3 {
            format!(
                "Guaranteed ({pool_n}/{pool_n} {lord_display}): {}",
                short_mod_snippet(&target_line)
            )
        } else {
            format!(
                "Unveil (3/{pool_n} {lord_display}): {}",
                short_mod_snippet(&target_line)
            )
        },
        prob: p_target,
        is_hit: true,
        synthesized_text: Some(remove_mod_and_add(
            item_text,
            parsed,
            None,
            Some(&target_line),
            false,
            false,
            true,
        )),
        extra_cost_div: 0.0,
        fixed_value_div: None,
        algebra: None,
    }];

    if p_target < 0.999 {
        let miss_line = pool_lines
            .iter()
            .enumerate()
            .find(|&(i, _)| i != target_idx)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| target_line.clone());
        outcomes.push(CandidateOutcome {
            label: format!(
                "Miss {lord_display} ({}/{pool_n}): {}",
                pool_n.saturating_sub(3),
                short_mod_snippet(&miss_line)
            ),
            prob: (1.0 - p_target).max(0.0),
            is_hit: false,
            synthesized_text: Some(remove_mod_and_add(
                item_text,
                parsed,
                None,
                Some(&miss_line),
                false,
                false,
                true,
            )),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: Some(OutcomeAlgebra::RemoveModFactor {
                removed_factor: 1.0,
            }),
        });
    }

    let pool_summary = pool_lines
        .iter()
        .map(|l| short_mod_snippet(l))
        .collect::<Vec<_>>()
        .join(" | ");
    let step2 = if pool_n <= 3 {
        format!(
            "100% guaranteed at Well of Souls ({pool_n} {lord_display} options total — all {pool_n} shown): {pool_summary}"
        )
    } else {
        format!(
            "Unveil at Well of Souls ({:.0}% = 3/{pool_n} {lord_display} options): {pool_summary}",
            p_target * 100.0
        )
    };

    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: format!("{short_omen} + {bone_name}"),
        action_label: format!("{omen_prefix}{bone_name} (Open {side_title})"),
        badge: "DESECRATE".to_string(),
        target_slot: target_slot.clone(),
        target_mod: if pool_n <= 3 {
            format!(
                "100% ({pool_n}/{pool_n} {lord_display}): {}",
                short_mod_snippet(&target_line)
            )
        } else {
            format!(
                "{:.0}% (3/{pool_n} {lord_display}): {}",
                p_target * 100.0,
                short_mod_snippet(&target_line)
            )
        },
        cost_div: total_cost,
        is_zero_risk: true,
        outcomes,
        plan_steps: vec![
            format!("Activate {omen_prefix}apply {bone_name} to fill open {target_slot}"),
            step2,
        ],
    })
}

/// Convert single-draw `(p_chase, p_mid)` into 3-choice Well of Souls / Forgemark pick
/// probabilities `(p_chase_3, p_mid_3, p_miss_3)` summing to `1.0`.
fn three_choice_probs(p_chase: f64, p_mid: f64) -> (f64, f64, f64) {
    let pc = p_chase.clamp(0.01, 0.85);
    let pm = p_mid.clamp(0.01, (0.98 - pc).max(0.01));
    let p_hit = 1.0 - (1.0 - pc).powi(3);
    let p_any_good = 1.0 - (1.0 - (pc + pm).min(0.99)).powi(3);
    let p_mid_only = (p_any_good - p_hit).max(0.0);
    let p_miss = (1.0 - p_hit - p_mid_only).max(0.0);
    (p_hit, p_mid_only, p_miss)
}

/// Generate all curated, trap-guarded candidate crafting moves for `parsed`.
/// Returns `(candidates, warnings)`.
pub fn generate_candidate_moves(
    parsed: &ParsedItem,
    item_text: &str,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    pricing: &V3PriceVerdict,
) -> (Vec<CandidateMove>, Vec<String>) {
    let mut moves: Vec<CandidateMove> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mod_factors: &[Poe2PriceModFactor] = pricing
        .ml_estimate
        .as_ref()
        .map(|e| e.mod_factors.as_slice())
        .unwrap_or(&[]);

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
        });
        warnings.push("Item holds an unrevealed modifier — unveil at the Well of Souls / Reforging Bench before crafting.".to_string());
    }

    let combined_es_trap = is_combined_hybrid_es_trap(parsed);
    if combined_es_trap {
        warnings.push("Combined Hybrid %ES (>100% / >110% chest) detected — Incurable Hide blocked to prevent bricking merged %ES.".to_string());
    }

    // -----------------------------------------------------------------------
    // 1. Zero-risk Finish: Q20 + Greater Iron Runes
    // -----------------------------------------------------------------------
    if let Some(proj_text) = project_unfinished_defences_for_poe2price(item_text, parsed) {
        let fin = compute_finishing_cost(&meta, prices);
        let cost_div = if fin.total_div > 0.0 {
            round_4dp(fin.total_div)
        } else {
            let missing_q = 20u8.saturating_sub(parsed.quality) as f64;
            let missing_r = meta
                .sockets
                .saturating_sub(parsed.filled_iron_rune_sockets) as f64;
            round_4dp((missing_q * 0.15 + missing_r * 0.81) / prices.effective_cpd())
        };
        let should_emit = pricing
            .projected_ml_div
            .is_none_or(|proj_ml| proj_ml > pricing.as_is_ml_div + cost_div)
            || pricing.as_is_ml_div <= 0.0;
        if should_emit {
            let obs = parsed.energy_shield.max(parsed.evasion).max(parsed.armour);
            let proj_es = pricing.projected_es.unwrap_or(obs);
            let label = if proj_es > parsed.energy_shield && parsed.energy_shield > 0 {
                format!("Q20 + Greater Iron Runes ({} -> {} ES)", parsed.energy_shield, proj_es)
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
            });
        }
    }

    // -----------------------------------------------------------------------
    // 2. Zero-risk Finish: Catalyse & List (Amulets & Rings)
    // -----------------------------------------------------------------------
    if is_rare && !has_veiled {
        let cat_plan: Option<(&'static str, &'static str, u8, String)> = if slot_id == SLOT_AMULET
            && has_max_quality_mod(parsed)
        {
            amulet_scalable_plus3_skill(parsed).and_then(|(cat_nm, cat_kind, tgt_lbl)| {
                (parsed.quality < 34).then(|| {
                    (
                        cat_nm,
                        cat_kind,
                        34u8,
                        format!("Q34% {cat_nm} ({tgt_lbl})"),
                    )
                })
            })
        } else if slot_id == SLOT_RING {
            let m_cnt = count_minion_mods(parsed);
            let breach_base = is_breach_ring(parsed);
            let max_q20 = has_max_quality_mod(parsed);
            if m_cnt >= 2 {
                let target_q = if breach_base && max_q20 {
                    60u8
                } else if breach_base || max_q20 {
                    40u8
                } else {
                    20u8
                };
                (parsed.quality < target_q).then(|| {
                    (
                        "Necrotic Catalyst",
                        "Minion Modifiers",
                        target_q,
                        format!("Q{target_q}% Necrotic Catalyst (Minion Ring)"),
                    )
                })
            } else if max_q20 {
                let target_q = if breach_base { 60u8 } else { 40u8 };
                (parsed.quality < target_q).then(|| {
                    (
                        "Flesh Catalyst",
                        "Life Modifiers",
                        target_q,
                        format!("Q{target_q}% Catalysts"),
                    )
                })
            } else {
                None
            }
        } else {
            None
        };

        if let Some((cat_name, cat_kind, target_q, label)) = cat_plan {
            let missing_q = target_q.saturating_sub(parsed.quality) as f64;
            let unit_div = price_div_or(prices, cat_name, 0.77);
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
            });
        }
    }

    // Remaining moves require Rare uncorrupted non-veiled state
    if !is_rare || has_veiled {
        return (moves, warnings);
    }

    // -----------------------------------------------------------------------
    // 3. Zero-risk Open-Slot Desecration (+ Omen of the Liege on Minion Rings)
    // -----------------------------------------------------------------------
    if !is_desecrated && (open_p > 0 || open_s > 0) {
        let bone_name = slot_bone_name(cat);
        let bone_div = price_div_or(prices, bone_name, 1.5);
        let allows_lord_omens = matches!(cat, CAT_JEWELLERY | CAT_WEAPON | CAT_QUIVER);

        // Open Prefix Desecration
        if open_p > 0 {
            let need_sin_necro = open_s > 0;
            let necro_div = if need_sin_necro {
                price_div_or(prices, "Omen of Sinistral Necromancy", 8.5)
            } else {
                0.0
            };

            // Exact poe2db-backed Lord Omen Prefix snipes (NEVER on Rib/Cranium!):
            // 1. Ring Prefix + Omen of the Liege (Amanamu): ONLY 3 Amanamu Ring Prefix mods exist,
            //    so forcing Amanamu guarantees ALL 3 are shown at the Well -> 100% deterministic!
            if allows_lord_omens && slot_id == SLOT_RING && count_minion_mods(parsed) >= 1 {
                let liege_div = price_div_or(prices, "Omen of the Liege", 0.08);
                let total_cost = round_4dp(liege_div + bone_div + necro_div);
                if let Some(mv) = build_exact_lord_open_desecrate_move(
                    parsed,
                    item_text,
                    pdb,
                    "prefix",
                    "amanamu",
                    "Omen of the Liege",
                    "Amanamu",
                    bone_name,
                    total_cost,
                    need_sin_necro,
                    "Omen of Sinistral Necromancy",
                    format!("P{}", p_cnt + 1),
                    "desecrate_liege_open_p",
                    &["minions deal", "hit recently"],
                    &[
                        "Remnants you create have 11% increased effect",
                        "Minions deal 20% increased Damage if you've Hit Recently",
                        "25% increased Magnitude of Ignite if you've consumed an Endurance Charge Recently",
                    ],
                ) {
                    moves.push(mv);
                }
            }

            // 2. Amulet Prefix + Omen of the Blackblooded (Kurgal): ONLY 3 Kurgal Amulet Prefix
            //    mods exist -> 100% deterministic `(35-50)% increased ES from Equipped Body Armour`!
            if allows_lord_omens && slot_id == SLOT_AMULET {
                let black_div = price_div_or(prices, "Omen of the Blackblooded", 0.25);
                let total_cost = round_4dp(black_div + bone_div + necro_div);
                if let Some(mv) = build_exact_lord_open_desecrate_move(
                    parsed,
                    item_text,
                    pdb,
                    "prefix",
                    "kurgal",
                    "Omen of the Blackblooded",
                    "Kurgal",
                    bone_name,
                    total_cost,
                    need_sin_necro,
                    "Omen of Sinistral Necromancy",
                    format!("P{}", p_cnt + 1),
                    "desecrate_kurgal_open_p",
                    &["energy shield from equipped body armour"],
                    &[
                        "Invocated Spells have 15% chance to consume half as much Energy",
                        "42% increased Energy Shield from Equipped Body Armour",
                        "20% increased Spell Damage while on Full Energy Shield",
                    ],
                ) {
                    moves.push(mv);
                }
            }

            // Standard Open Prefix Desecration
            let total_cost = round_4dp(bone_div + necro_div);
            let (chase, mid, miss, pc, pm) =
                representative_pool_outcomes(parsed, "prefix", 0, true, None, None, pdb);
            let (p_hit, p_mid, p_miss) = three_choice_probs(pc, pm);
            let action_lbl = if need_sin_necro {
                format!("Omen of Sinistral Necromancy + {bone_name} (Open Prefix)")
            } else {
                format!("{bone_name} (0 Omen — Open Prefix)")
            };
            moves.push(CandidateMove {
                move_id: "desecrate_open_p".to_string(),
                short_name: bone_name.to_string(),
                action_label: action_lbl,
                badge: "DESECRATE".to_string(),
                target_slot: format!("P{}", p_cnt + 1),
                target_mod: "Open Prefix".to_string(),
                cost_div: total_cost,
                is_zero_risk: true,
                outcomes: vec![
                    CandidateOutcome {
                        label: format!("Unveil {}", short_mod_snippet(&chase)),
                        prob: p_hit,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&chase),
                            false,
                            false,
                            true,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Unveil {}", short_mod_snippet(&mid)),
                        prob: p_mid,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&mid),
                            false,
                            false,
                            true,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Miss: {}", short_mod_snippet(&miss)),
                        prob: p_miss,
                        is_hit: false,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&miss),
                            false,
                            false,
                            true,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: Some(OutcomeAlgebra::RemoveModFactor {
                            removed_factor: 1.0,
                        }),
                    },
                ],
                plan_steps: vec![
                    format!("Apply {bone_name} into open P{} (0% risk to existing mods)", p_cnt + 1),
                    "Unveil best of 3 options at Well of Souls".to_string(),
                ],
            });
        }

        // Open Suffix Desecration
        if open_s > 0 {
            let need_dex_necro = open_p > 0;
            let necro_div = if need_dex_necro {
                price_div_or(prices, "Omen of Dextral Necromancy", 2.14)
            } else {
                0.0
            };
            let total_cost = round_4dp(bone_div + necro_div);
            let (chase, mid, miss, pc, pm) =
                representative_pool_outcomes(parsed, "suffix", 0, true, None, None, pdb);
            let (p_hit, p_mid, p_miss) = three_choice_probs(pc, pm);
            let action_lbl = if need_dex_necro {
                format!("Omen of Dextral Necromancy + {bone_name} (Open Suffix)")
            } else {
                format!("{bone_name} (0 Omen — Open Suffix)")
            };
            moves.push(CandidateMove {
                move_id: "desecrate_open_s".to_string(),
                short_name: format!("{bone_name} (S)"),
                action_label: action_lbl,
                badge: "DESECRATE".to_string(),
                target_slot: format!("S{}", s_cnt + 1),
                target_mod: "Open Suffix".to_string(),
                cost_div: total_cost,
                is_zero_risk: true,
                outcomes: vec![
                    CandidateOutcome {
                        label: format!("Unveil {}", short_mod_snippet(&chase)),
                        prob: p_hit,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&chase),
                            false,
                            false,
                            true,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Unveil {}", short_mod_snippet(&mid)),
                        prob: p_mid,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&mid),
                            false,
                            false,
                            true,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Miss: {}", short_mod_snippet(&miss)),
                        prob: p_miss,
                        is_hit: false,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&miss),
                            false,
                            false,
                            true,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: Some(OutcomeAlgebra::RemoveModFactor {
                            removed_factor: 1.0,
                        }),
                    },
                ],
                plan_steps: vec![
                    format!("Apply {bone_name} into open S{} (0% risk to existing mods)", s_cnt + 1),
                    "Unveil best of 3 options at Well of Souls".to_string(),
                ],
            });
        }
    }

    // -----------------------------------------------------------------------
    // 4. Zero-risk Open-Slot Greater Exalt
    // -----------------------------------------------------------------------
    if parsed.ilvl >= 35 && (open_p > 0 || open_s > 0) {
        let g_ex_div = price_div_or(prices, "Greater Exalted Orb", 1.70);
        for &(side, open_same, open_other, omen_name, omen_fb, id_tag, slot_prefix, cur_cnt) in &[
            (
                "prefix",
                open_p,
                open_s,
                "Omen of Sinistral Exaltation",
                0.90,
                "exalt_open_p",
                "P",
                p_cnt,
            ),
            (
                "suffix",
                open_s,
                open_p,
                "Omen of Dextral Exaltation",
                1.70,
                "exalt_open_s",
                "S",
                s_cnt,
            ),
        ] {
            if open_same == 0 {
                continue;
            }
            let omen_div = if open_other > 0 {
                price_div_or(prices, omen_name, omen_fb)
            } else {
                0.0
            };
            let total_cost = round_4dp(g_ex_div + omen_div);
            let (chase, mid, miss, pc, pm) =
                representative_pool_outcomes(parsed, side, 35, false, None, None, pdb);
            let p_miss = (1.0 - pc - pm).max(0.0);
            let action_lbl = if open_other > 0 {
                format!("{omen_name} + Greater Exalted Orb ({slot_prefix}{})", cur_cnt + 1)
            } else {
                format!("Greater Exalted Orb (0 Omen — {slot_prefix}{})", cur_cnt + 1)
            };
            moves.push(CandidateMove {
                move_id: id_tag.to_string(),
                short_name: format!("Gr. Exalt {slot_prefix}"),
                action_label: action_lbl,
                badge: "EXALT".to_string(),
                target_slot: format!("{slot_prefix}{}", cur_cnt + 1),
                target_mod: format!("Open {}", if side == "prefix" { "Prefix" } else { "Suffix" }),
                cost_div: total_cost,
                is_zero_risk: true,
                outcomes: vec![
                    CandidateOutcome {
                        label: format!("Hit {}", short_mod_snippet(&chase)),
                        prob: pc,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&chase),
                            false,
                            false,
                            false,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Mid {}", short_mod_snippet(&mid)),
                        prob: pm,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&mid),
                            false,
                            false,
                            false,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Miss {}", short_mod_snippet(&miss)),
                        prob: p_miss,
                        is_hit: false,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            None,
                            Some(&miss),
                            false,
                            false,
                            false,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: Some(OutcomeAlgebra::RemoveModFactor {
                            removed_factor: 1.0,
                        }),
                    },
                ],
                plan_steps: vec![format!(
                    "Slam Greater Exalted Orb into open {slot_prefix}{} (min ilvl 35)",
                    cur_cnt + 1
                )],
            });
        }
    }

    // -----------------------------------------------------------------------
    // 5. Void Flux (Ele Res -> same-tier Chaos Res when explicit_chaos_res == 0)
    // -----------------------------------------------------------------------
    if !has_explicit_chaos_res(parsed) {
        let ele_res_indices: Vec<usize> = parsed
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| is_single_ele_res_suffix(m))
            .map(|(i, _)| i)
            .collect();
        if !ele_res_indices.is_empty() {
            let flux_div = price_div_or(prices, "Void Flux", 3.15);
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
                is_zero_risk: true,
                outcomes,
                plan_steps: vec![
                    "Apply Void Flux to convert an explicit Elemental Resistance to same-tier Chaos Resistance".to_string(),
                ],
            });
        }
    }

    // -----------------------------------------------------------------------
    // 6. Essence of the Breach (+ Sinistral Crystallisation ONLY if prefixes < max_p)
    //    Verified live in PoE2 1.0 (`Pain Grasp`): Essence of the Breach IS legal on already-
    //    Fractured items as long as at least 1 unfractured prefix exists (cannot remove existing
    //    Fractured mods and stamps itself as `{ Fractured Crafted }`).
    // -----------------------------------------------------------------------
    if !is_crafted_full && !has_max_quality_mod(parsed) && !unfrac_p.is_empty() {
        let breach_plan: Option<(&'static str, &'static str, u8, &'static str)> =
            if slot_id == SLOT_AMULET {
                amulet_scalable_plus3_skill(parsed)
                    .map(|(cat_nm, cat_kind, tgt_lbl)| (cat_nm, cat_kind, 34u8, tgt_lbl))
            } else if slot_id == SLOT_RING && (is_breach_ring(parsed) || count_minion_mods(parsed) >= 2)
            {
                if count_minion_mods(parsed) >= 2 {
                    let tgt_q = if is_breach_ring(parsed) { 60u8 } else { 40u8 };
                    Some(("Necrotic Catalyst", "Minion Modifiers", tgt_q, "Q60/Q40 Minion"))
                } else {
                    None
                }
            } else {
                None
            };

        if let Some((cat_name, cat_kind, target_q, tgt_lbl)) = breach_plan {
            let need_sin_cryst = p_cnt < max_p && !unfrac_s.is_empty();
            let breach_div = price_div_or(prices, "Essence of the Breach", 32.0);
            let omen_div = if need_sin_cryst {
                price_div_or(prices, "Omen of Sinistral Crystallisation", 5.20)
            } else {
                0.0
            };
            let cat_unit_div = price_div_or(prices, cat_name, 0.77);
            let missing_q = target_q.saturating_sub(parsed.quality) as f64;
            let cat_cost_div = round_4dp(missing_q * cat_unit_div);
            let k = unfrac_p.len() as f64;

            // When Stage A `mod_factors` are present and >= 2 unfractured prefixes exist, send
            // ONLY 1 single anchor outcome (removing the weakest/lowest-factor prefix!) to
            // `poe2price -m` and derive the other k-1 removal branches in 0.001ms via
            // `anchor_gross * (factor(weakest) / factor(removed_i))`!
            let p_factors: Vec<f64> = unfrac_p
                .iter()
                .map(|&pi| lookup_mod_factor(&parsed.mods[pi].text, mod_factors).unwrap_or(1.0))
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
                // Re-parse and apply final Catalyst quality (Q34 -> +4 Minion / Q60 Breach Ring)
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
                let is_hit = !is_keeper_mod(removed, slot_id);
                let label = if kept_desc.is_empty() {
                    format!(
                        "Breach deletes {} -> Q{target_q} {tgt_lbl}",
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
                    "Apply Essence of the Breach directly (3/3 Prefixes full -> 0 Omen needed)".to_string(),
                )
            };

            moves.push(CandidateMove {
                move_id: "essence_breach".to_string(),
                short_name,
                action_label,
                badge: "BREACH".to_string(),
                target_slot: "RAND_P".to_string(),
                target_mod: format!("Removes 1 of {} Prefixes -> +20% Max Quality", unfrac_p.len()),
                cost_div: round_4dp(breach_div + omen_div),
                is_zero_risk: false,
                outcomes,
                plan_steps: vec![
                    step1_txt,
                    format!(
                        "Apply ~{}x {cat_name} to reach Q{target_q}% ({tgt_lbl})",
                        missing_q as u32
                    ),
                ],
            });
        }
    }

    // -----------------------------------------------------------------------
    // 7. Essence of Horror (+ Dextral Crystallisation ONLY if suffixes < max_s)
    // -----------------------------------------------------------------------
    if !is_crafted_full
        && !has_horror_mod(parsed)
        && parsed.sockets >= 2
        && matches!(slot_id, SLOT_GLOVES | SLOT_BOOTS | SLOT_HELMET)
        && !unfrac_s.is_empty()
    {
        let need_dex_cryst = s_cnt < max_s && !unfrac_p.is_empty();
        let horror_div = price_div_or(prices, "Essence of Horror", 5.50);
        let omen_div = if need_dex_cryst {
            price_div_or(prices, "Omen of Dextral Crystallisation", 8.90)
        } else {
            0.0
        };
        let fin = compute_finishing_cost(&meta, prices);
        let rune_finish_div = round_4dp(fin.total_div);
        let k = unfrac_s.len() as f64;

        // Single-anchor `mod_factors` algebra on >= 2 unfractured suffixes: send ONLY the
        // weakest-suffix removal to `poe2price -m` and derive the other k-1 branches in 0.001ms!
        let s_factors: Vec<f64> = unfrac_s
            .iter()
            .map(|&si| lookup_mod_factor(&parsed.mods[si].text, mod_factors).unwrap_or(1.0))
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
            let is_hit = !is_keeper_mod(removed, slot_id);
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
                "Activate Omen of Dextral Crystallisation so Horror removes a Suffix (protects ES/MS Prefixes)".to_string(),
            )
        } else {
            (
                "Essence of Horror".to_string(),
                "Essence of Horror (0 Omen — 3/3 Suffixes full)".to_string(),
                "Apply Essence of Horror directly (3/3 Suffixes full -> 0 Omen needed)".to_string(),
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
            is_zero_risk: false,
            outcomes,
            plan_steps: vec![
                step1_txt,
                "Quality to Q20% and socket 2x Greater Iron Runes (58% ES/AR/EV)".to_string(),
            ],
        });
    }

    // -----------------------------------------------------------------------
    // 8. 2-Fractured Side Essence + Necromancy Cycle ("Free Omen of Light" Loop)
    // -----------------------------------------------------------------------
    for &(side, side_indices, unfrac_side, max_side, necro_omen, necro_fb, id_tag) in &[
        (
            "prefix",
            &p_indices,
            &unfrac_p,
            max_p,
            "Omen of Sinistral Necromancy",
            8.59,
            "cycle_2frac_p",
        ),
        (
            "suffix",
            &s_indices,
            &unfrac_s,
            max_s,
            "Omen of Dextral Necromancy",
            2.14,
            "cycle_2frac_s",
        ),
    ] {
        let frac_cnt = side_indices.len().saturating_sub(unfrac_side.len()) as u8;
        if side_indices.len() as u8 != max_side || frac_cnt != max_side.saturating_sub(1) || unfrac_side.len() != 1 {
            continue;
        }
        let lone_idx = unfrac_side[0];
        let lone_mod = &parsed.mods[lone_idx];
        // Don't cycle if another side already consumes the crafted cap
        let other_side_crafted = parsed
            .mods
            .iter()
            .enumerate()
            .any(|(i, m)| i != lone_idx && m.crafted);
        if other_side_crafted && crafted_cap <= 1 {
            continue;
        }
        // Skip if lone mod is already T1 chase/best-in-slot
        if lone_mod.tier == 1 && is_keeper_mod(lone_mod, slot_id) {
            continue;
        }

        let bone_name = slot_bone_name(cat);
        let bone_div = price_div_or(prices, bone_name, 1.50);
        let necro_div = price_div_or(prices, necro_omen, necro_fb);
        let cheap_ess_div = price_div_or(prices, "Perfect Essence of Sorcery", 1.10);
        let step_cost_div = round_4dp(cheap_ess_div + necro_div + bone_div);

        let (chase_line, _, _, _, _) =
            representative_pool_outcomes(parsed, side, 0, true, None, Some(lone_idx), pdb);
        let p_single_target =
            single_draw_prob_for_specific_chase(parsed, side, Some(lone_idx), &chase_line, pdb);
        let p_hit_cycle = (1.0 - (1.0 - p_single_target).powi(3)).clamp(0.04, 0.25);
        let exp_cycles = 1.0 / p_hit_cycle;
        let expected_total_cost = round_4dp(step_cost_div * exp_cycles);

        let synth_hit = remove_mod_and_add(
            item_text,
            parsed,
            Some(lone_idx),
            Some(&chase_line),
            false,
            false,
            true,
        );
        let target_slot = slot_num_label(parsed, lone_idx);
        moves.push(CandidateMove {
            move_id: id_tag.to_string(),
            short_name: format!("2-Frac {target_slot} Cycle"),
            action_label: format!(
                "2-Fractured Side Cycle on {target_slot} (Essence -> {necro_omen} + {bone_name})"
            ),
            badge: "CYCLE".to_string(),
            target_slot: target_slot.clone(),
            target_mod: short_mod_snippet(&lone_mod.text),
            cost_div: expected_total_cost,
            is_zero_risk: false,
            outcomes: vec![CandidateOutcome {
                label: format!(
                    "Hit {} (~{exp_cycles:.1} cycles @ {step_cost_div:.2}d/cyc)",
                    short_mod_snippet(&chase_line)
                ),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some(synth_hit),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![
                format!(
                    "Apply cheapest same-side Perfect Essence/Alloy to clear {target_slot} (2 Fractured mods 100% locked)"
                ),
                format!(
                    "Apply {necro_omen} + {bone_name} -> unveil 3 choices (~{:.0}% hit/cycle, ~{exp_cycles:.1} avg cycles)",
                    p_hit_cycle * 100.0
                ),
                "Repeat cycle on miss without needing Omen of Light!".to_string(),
            ],
        });
    }

    // -----------------------------------------------------------------------
    // 9. 1x / 2x Incurable Hide / Auric Gold / Sanguine Iron
    // -----------------------------------------------------------------------
    if !is_fractured && !combined_es_trap && parsed.ilvl >= 65 {
        let mut weak_mods: Vec<usize> = parsed
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.fractured && !is_keeper_mod(m, slot_id))
            .map(|(i, _)| i)
            .collect();
        let keeper_count = parsed
            .mods
            .iter()
            .filter(|m| is_keeper_mod(m, slot_id))
            .count();

        // Sort weak mods worst-first (higher tier number / lower ilvl first)
        weak_mods.sort_by(|&a, &b| {
            let ma = &parsed.mods[a];
            let mb = &parsed.mods[b];
            mb.tier
                .cmp(&ma.tier)
                .then_with(|| ma.ilvl.cmp(&mb.ilvl))
        });

        if !weak_mods.is_empty() && keeper_count >= 1 {
            let fm_name = slot_forgemark_name(slot_id, prices);
            let fm_div = price_div_or(prices, fm_name, 7.90);

            // 1x Forgemark on weakest mod
            let w0 = weak_mods[0];
            let m0 = &parsed.mods[w0];
            let (chase, mid, miss, pc, pm) =
                representative_pool_outcomes(parsed, &m0.side, 35, false, None, Some(w0), pdb);
            let (p_hit, p_mid, p_miss) = three_choice_probs(pc, pm);
            let slot0 = slot_num_label(parsed, w0);

            let w0_factor = lookup_mod_factor(&m0.text, mod_factors).unwrap_or(1.0);
            moves.push(CandidateMove {
                move_id: "forgemark_1x".to_string(),
                short_name: format!("1x {fm_name}"),
                action_label: format!("{fm_name} on {slot0} ({})", short_mod_snippet(&m0.text)),
                badge: "HIDE".to_string(),
                target_slot: slot0.clone(),
                target_mod: short_mod_snippet(&m0.text),
                cost_div: fm_div,
                is_zero_risk: false,
                outcomes: vec![
                    CandidateOutcome {
                        label: format!("Reveal {}", short_mod_snippet(&chase)),
                        prob: p_hit,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            Some(w0),
                            Some(&chase),
                            false,
                            true,
                            false,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Reveal {}", short_mod_snippet(&mid)),
                        prob: p_mid,
                        is_hit: true,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            Some(w0),
                            Some(&mid),
                            false,
                            true,
                            false,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: None,
                    },
                    CandidateOutcome {
                        label: format!("Miss {}", short_mod_snippet(&miss)),
                        prob: p_miss,
                        is_hit: false,
                        synthesized_text: Some(remove_mod_and_add(
                            item_text,
                            parsed,
                            Some(w0),
                            Some(&miss),
                            false,
                            true,
                            false,
                        )),
                        extra_cost_div: 0.0,
                        fixed_value_div: None,
                        algebra: Some(OutcomeAlgebra::RemoveModFactor {
                            removed_factor: w0_factor,
                        }),
                    },
                ],
                plan_steps: vec![
                    format!("Apply {fm_name} targeting {slot0} ({}) — 0% risk to kept mods", short_mod_snippet(&m0.text)),
                    "Click Reveal at Reforging Bench (locks revealed mod as Fractured)".to_string(),
                ],
            });

            // 2x Stacked Forgemark before Single Reveal when >= 2 weak mods exist
            if weak_mods.len() >= 2 {
                let w1 = weak_mods[1];
                let m1 = &parsed.mods[w1];
                let slot1 = slot_num_label(parsed, w1);
                let (chase1, mid1, miss1, pc1, pm1) =
                    representative_pool_outcomes(parsed, &m1.side, 35, false, None, Some(w1), pdb);
                let (p_hit1, p_mid1, _) = three_choice_probs(pc1, pm1);

                // Synthesize stacked double-replacement via two chained `remove_mod_and_add`
                let synth_both = |line0: &str, line1: &str| -> String {
                    let s1 = remove_mod_and_add(
                        item_text,
                        parsed,
                        Some(w0),
                        Some(line0),
                        false,
                        true,
                        false,
                    );
                    if let Ok(p1) = poe2_craft_solver::parse_poe2_item(&s1, pdb) {
                        // Find w1's mod text in p1 to replace it cleanly
                        let rem1 = p1
                            .mods
                            .iter()
                            .position(|pm| pm.text == m1.text && !pm.fractured);
                        remove_mod_and_add(&s1, &p1, rem1, Some(line1), false, true, false)
                    } else {
                        s1
                    }
                };

                let p_double_hit = (p_hit * (p_hit1 + p_mid1)).clamp(0.03, 0.55);
                let p_partial = ((p_hit + p_hit1).min(0.85) - p_double_hit).max(0.05);
                let p_double_miss = (1.0 - p_double_hit - p_partial).max(0.0);

                let w1_factor = lookup_mod_factor(&m1.text, mod_factors).unwrap_or(1.0);
                let both_removed_factor = (w0_factor * w1_factor).clamp(0.5, 25.0);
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
                    outcomes: vec![
                        CandidateOutcome {
                            label: format!(
                                "Double hit ({} + {})",
                                short_mod_snippet(&chase),
                                short_mod_snippet(&chase1)
                            ),
                            prob: p_double_hit,
                            is_hit: true,
                            synthesized_text: Some(synth_both(&chase, &chase1)),
                            extra_cost_div: 0.0,
                            fixed_value_div: None,
                            algebra: None,
                        },
                        CandidateOutcome {
                            label: format!("Partial hit ({} + {})", short_mod_snippet(&mid), short_mod_snippet(&mid1)),
                            prob: p_partial,
                            is_hit: true,
                            synthesized_text: Some(synth_both(&mid, &mid1)),
                            extra_cost_div: 0.0,
                            fixed_value_div: None,
                            algebra: None,
                        },
                        CandidateOutcome {
                            label: format!("Miss ({} + {})", short_mod_snippet(&miss), short_mod_snippet(&miss1)),
                            prob: p_double_miss,
                            is_hit: false,
                            synthesized_text: Some(synth_both(&miss, &miss1)),
                            extra_cost_div: 0.0,
                            fixed_value_div: None,
                            algebra: Some(OutcomeAlgebra::RemoveModFactor {
                                removed_factor: both_removed_factor,
                            }),
                        },
                    ],
                    plan_steps: vec![
                        format!("Apply 1st {fm_name} onto {slot0} (DO NOT reveal yet!)"),
                        format!("Apply 2nd {fm_name} onto {slot1} before clicking Reveal"),
                        "Click Reveal once to unveil & fracture both simultaneously".to_string(),
                    ],
                });
            }
        }
    }

    // -----------------------------------------------------------------------
    // 10. Omen of Whittling + Greater Chaos (strictly >= 2.0d + junk lowest-ilvl)
    // -----------------------------------------------------------------------
    if pricing.fair_div >= 2.0 {
        let unfrac_mods: Vec<(usize, &ParsedMod)> = parsed
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.fractured && m.ilvl > 0)
            .collect();
        if let Some(min_ilvl) = unfrac_mods.iter().map(|(_, m)| m.ilvl).min() {
            let lowest: Vec<(usize, &ParsedMod)> = unfrac_mods
                .into_iter()
                .filter(|(_, m)| m.ilvl == min_ilvl)
                .collect();
            // ONLY emit Whittling if EVERY tied lowest-ilvl mod is clearly junk (NEVER a keeper or crafted chase!)
            let all_lowest_junk = !lowest.is_empty()
                && lowest
                    .iter()
                    .all(|(_, m)| !is_keeper_mod(m, slot_id) && !m.crafted);
            if all_lowest_junk {
                let (wi, wm) = lowest[0];
                let whittle_div = price_div_or(prices, "Omen of Whittling", 61.0);
                let g_chaos_div = price_div_or(prices, "Greater Chaos Orb", 2.65);
                let (chase, mid, miss, pc, pm) =
                    representative_pool_outcomes(parsed, &wm.side, 35, false, None, Some(wi), pdb);
                let p_miss = (1.0 - pc - pm).max(0.0);
                let w_slot = slot_num_label(parsed, wi);

                let wm_factor = lookup_mod_factor(&wm.text, mod_factors).unwrap_or(1.0);
                moves.push(CandidateMove {
                    move_id: "whittle_greater_chaos".to_string(),
                    short_name: "Whittle + Gr. Chaos".to_string(),
                    action_label: format!(
                        "Omen of Whittling + Greater Chaos on {w_slot} (ilvl {min_ilvl}: {})",
                        short_mod_snippet(&wm.text)
                    ),
                    badge: "WHITTLE".to_string(),
                    target_slot: w_slot.clone(),
                    target_mod: short_mod_snippet(&wm.text),
                    cost_div: round_4dp(whittle_div + g_chaos_div),
                    is_zero_risk: false,
                    outcomes: vec![
                        CandidateOutcome {
                            label: format!("Hit {}", short_mod_snippet(&chase)),
                            prob: pc,
                            is_hit: true,
                            synthesized_text: Some(remove_mod_and_add(
                                item_text,
                                parsed,
                                Some(wi),
                                Some(&chase),
                                false,
                                false,
                                false,
                            )),
                            extra_cost_div: 0.0,
                            fixed_value_div: None,
                            algebra: None,
                        },
                        CandidateOutcome {
                            label: format!("Mid {}", short_mod_snippet(&mid)),
                            prob: pm,
                            is_hit: true,
                            synthesized_text: Some(remove_mod_and_add(
                                item_text,
                                parsed,
                                Some(wi),
                                Some(&mid),
                                false,
                                false,
                                false,
                            )),
                            extra_cost_div: 0.0,
                            fixed_value_div: None,
                            algebra: None,
                        },
                        CandidateOutcome {
                            label: format!("Miss {}", short_mod_snippet(&miss)),
                            prob: p_miss,
                            is_hit: false,
                            synthesized_text: Some(remove_mod_and_add(
                                item_text,
                                parsed,
                                Some(wi),
                                Some(&miss),
                                false,
                                false,
                                false,
                            )),
                            extra_cost_div: 0.0,
                            fixed_value_div: None,
                            algebra: Some(OutcomeAlgebra::RemoveModFactor {
                                removed_factor: wm_factor,
                            }),
                        },
                    ],
                    plan_steps: vec![
                        format!(
                            "Verify in-game Whittling highlight targets {w_slot} (ilvl {min_ilvl} {})",
                            short_mod_snippet(&wm.text)
                        ),
                        "Apply Omen of Whittling + Greater Chaos Orb (min ilvl 35)".to_string(),
                    ],
                });
            }
        }
    }

    (moves, warnings)
}
