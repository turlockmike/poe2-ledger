//! Solver output types, action labels, and deterministic `compute_legal_moves`.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use super::*;
use crate::state::*;

/// Immediate stochastic outcome branch of a crafting action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub prob: f64,
    pub label: String,
    pub es_proj: i32,
    pub ev_from_here_d: f64,
    pub next_best: String,
    /// Concise 1-to-2 step continuation plan for this branch (e.g. `["Greater Exalt", "Void Flux"]`).
    #[serde(default)]
    pub next_steps: Vec<String>,
    /// Packed `ModToken` removed from the root item in this branch (when a single mod was removed/replaced).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_mod: Option<u64>,
    /// Packed `ModToken` added to the root item in this branch (when a single mod was added/replaced).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_mod: Option<u64>,
}

/// One dynamically ranked target mod family to pick on an Unveil or Forgemark/Bloodmark Reveal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnveilPickTarget {
    pub label: String,
    pub ev_d: f64,
    pub prob: f64,
}

/// Raw solver-ranked crafting move prior to visual slot annotation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawRankedLine {
    pub action: String,
    pub kind: String,
    pub cost_d: f64,
    pub ev_d: f64,
    pub floor_ev_d: Option<f64>,
    pub gain_d: f64,
    pub exp_total_spend_d: Option<f64>,
    pub std_d: Option<f64>,
    pub outcomes: Vec<ActionOutcome>,
    /// Exact solver-targeted modifier token(s) from `CraftState::mods`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_mods: Vec<u64>,
    /// Top 2–3 dynamically ranked target mod families for `UNVEIL_*` / `UNVEIL_FM` moves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unveil_picks: Vec<UnveilPickTarget>,
    /// Concise `<72`-char target pick banner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unveil_pick_hint: Option<String>,
}

pub fn action_label(st: &CraftState, act: &Action, meta: &ItemMeta, pr: &SolverPrices) -> String {
    action_label_with_pools(st, act, meta, pr, None)
}

pub fn action_label_with_pools(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: Option<&ModPools>,
) -> String {
    crate::orbs::describe_orb_move(st, act, meta, pr, pools).label
}

/// Concise, human-scannable crafting step name preserving critical Omen requirements
/// (used in per-branch next_steps continuations).
pub fn concise_action_label(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: Option<&ModPools>,
) -> String {
    let pr = SolverPrices::empty(22.5, 250.0);
    concise_action_label_with_prices(st, act, meta, &pr, pools)
}

/// Price-aware variant of [`concise_action_label`] so dynamic moves like `ACT_ESSENCE_DESEC_CYCLE_P/S`
/// display the actual cheapest live-priced scrubber Essence/Alloy instead of alphabetical fallback.
pub fn concise_action_label_with_prices(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: Option<&ModPools>,
) -> String {
    crate::orbs::describe_orb_move(st, act, meta, pr, pools).concise
}

/// Derive the short local-defence label (`"AR"`, `"EV"`, `"ES"`, `"AR/EV"`, `"AR/ES"`, `"EV/ES"`,
/// `"AR/EV/ES"`) for an item from `meta`'s base defences (falling back to canonical slot key).
fn defence_label_for_meta(meta: &ItemMeta) -> &'static str {
    let (mut has_ar, mut has_ev, mut has_es) = (meta.base_ar > 0, meta.base_ev > 0, meta.base_es > 0);
    if !has_ar && !has_ev && !has_es
        && let Some(sk) = meta.canonical_slot_key()
    {
        has_ar = sk.contains("STR") || matches!(sk, "Tower Shield" | "Targe" | "Crest Shield");
        has_ev = sk.contains("DEX") || matches!(sk, "Buckler" | "Targe");
        has_es = sk.contains("INT") || matches!(sk, "Focus" | "Crest Shield");
    }
    match (has_ar, has_ev, has_es) {
        (true, true, true) => "AR/EV/ES",
        (true, true, false) => "AR/EV",
        (true, false, true) => "AR/ES",
        (false, true, true) => "EV/ES",
        (true, false, false) => "AR",
        (false, true, false) => "EV",
        _ => "ES",
    }
}

/// Derive the short attribute label (`"Str"`, `"Dex"`, `"Int"`, `"All Attr"`, or `"Attr"`)
/// for a packed `FAM_GOOD_INT` token from `meta.root_mod_fam_hashes` (falling back to slot profile).
fn attr_label_for_meta(tok: u64, meta: &ItemMeta) -> &'static str {
    let strip_frac = !(FLG_FRAC as u64);
    let m_key = tok & strip_frac;
    let h_str = fnv1a_lower_hash("strength");
    let h_dex = fnv1a_lower_hash("dexterity");
    let h_int = fnv1a_lower_hash("intelligence");
    let h_all = fnv1a_lower_hash("allattributes");
    for &(rt, rh) in &meta.root_mod_fam_hashes {
        if rh != 0 && rt != 0 && (rt & strip_frac) == m_key {
            if rh == h_str {
                return "Str";
            }
            if rh == h_dex {
                return "Dex";
            }
            if rh == h_int {
                return "Int";
            }
            if rh == h_all {
                return "All Attr";
            }
        }
    }
    if meta.base_ar > 0 && meta.base_es == 0 && meta.base_ev == 0 {
        "Str"
    } else if meta.base_ev > 0 && meta.base_es == 0 && meta.base_ar == 0 {
        "Dex"
    } else if meta.base_es > 0 && meta.base_ar == 0 && meta.base_ev == 0 {
        "Int"
    } else if let Some(sk) = meta.canonical_slot_key() {
        if sk.ends_with("(STR)") {
            "Str"
        } else if sk.ends_with("(DEX)") {
            "Dex"
        } else if sk.ends_with("(INT)") || sk == "Focus" {
            "Int"
        } else {
            "Attr"
        }
    } else {
        "Int"
    }
}

/// Human-readable, base- and attribute-aware description of a packed solver `ModToken`
/// (e.g. `42% Hybrid AR/Life` on STR Gloves, `+31 Str` for Strength instead of `+31 Int`).
pub fn describe_mod_token_for_meta(tok: u64, meta: &ItemMeta) -> String {
    let f = mod_fam(tok);
    let v = mod_val(tok);
    match f {
        FAM_HYB_STUN => {
            let def = defence_label_for_meta(meta);
            if v > 0 { format!("{v}% Hybrid {def}/Stun") } else { format!("Hybrid {def}/Stun") }
        }
        FAM_HYB_LIFE => {
            let def = defence_label_for_meta(meta);
            if v > 0 { format!("{v}% Hybrid {def}/Life") } else { format!("Hybrid {def}/Life") }
        }
        FAM_HYB_MANA => {
            let def = defence_label_for_meta(meta);
            if v > 0 { format!("{v}% Hybrid {def}/Mana") } else { format!("Hybrid {def}/Mana") }
        }
        FAM_HYB_ES_FLAT => {
            let def = defence_label_for_meta(meta);
            if v > 0 { format!("{v}% Hybrid {def}") } else { format!("Hybrid {def}") }
        }
        FAM_GOOD_INT => {
            let attr = attr_label_for_meta(tok, meta);
            if v > 0 { format!("+{v} {attr}") } else { format!("{attr}/Attr") }
        }
        _ => describe_mod_token(tok, meta.slot_id),
    }
}

/// Human-readable description of a packed solver `ModToken` (including its rolled value when known).
pub fn describe_mod_token(tok: u64, slot_id: u8) -> String {
    let f = mod_fam(tok);
    let v = mod_val(tok);
    let side = mod_side(tok);
    match f {
        FAM_MS => if v > 0 { format!("{v}% Move Speed") } else { "Move Speed".into() },
        FAM_FLAT_ES => if v > 0 { format!("+{v} Max ES") } else { "Flat ES".into() },
        FAM_PCT_ES => if v > 0 { format!("{v}% ES") } else { "% ES".into() },
        FAM_HYB_STUN => if v > 0 { format!("{v}% Hybrid ES/Stun") } else { "Hybrid ES/Stun".into() },
        FAM_HYB_LIFE => if v > 0 { format!("+{v} Hybrid ES/Life") } else { "Hybrid ES/Life".into() },
        FAM_HYB_MANA => if v > 0 { format!("+{v} Hybrid ES/Mana") } else { "Hybrid ES/Mana".into() },
        FAM_HYB_ES_FLAT => if v > 0 { format!("{v}% Hybrid ES") } else { "Hybrid ES".into() },
        FAM_MINION => if v > 0 { format!("+{v} Minion Skills") } else { "+Minion Skills".into() },
        FAM_HORROR => "60% Socket Effect (Horror)".into(),
        FAM_CRAFTED_CHASE => "Crafted Chase Mod".into(),
        FAM_ELDRA_S => {
            if slot_id == SLOT_BOOTS {
                "Cannot be Frozen (Eldra)".into()
            } else {
                "Premium Bloodmark".into()
            }
        }
        FAM_ELDRA_DECOMP => "Off-stat Bloodmark".into(),
        FAM_DESEC_CB => "T1 Desecrated".into(),
        FAM_DESEC_RES_T1 => if v > 0 { format!("+{v}% Desecrated Res") } else { "T1 Desecrated Res".into() },
        FAM_ALL_RES => if v > 0 { format!("+{}% All Ele Res", v / 3) } else { "All Ele Res".into() },
        FAM_DESEC_S => "Mid Desecrated".into(),
        FAM_GOOD_RES_T1 => if v > 0 { format!("+{v}% Ele Res") } else { "T1 Ele Res".into() },
        FAM_GOOD_RES => if v > 0 { format!("+{v}% Ele Res") } else { "Ele Res".into() },
        FAM_GOOD_INT => if v > 0 { format!("+{v} Int") } else { "Int/Attr".into() },
        FAM_DESEC_VEIL => "Veiled Desecrated Suffix".into(),
        FAM_DESEC_VEIL_P => "Veiled Desecrated Prefix".into(),
        FAM_DESEC_VEIL_ANC_S => "Ancient Desecrated Suffix".into(),
        FAM_DESEC_VEIL_ANC_P => "Ancient Desecrated Prefix".into(),
        FAM_ELDRA_VEIL => "Veiled Bloodmark".into(),
        FAM_SEVIRA_VEIL => "Veiled Sevira Bloodmark".into(),
        FAM_HIDE1_VEIL => "Veiled Forgemark (i1+)".into(),
        FAM_HIDE35_VEIL => "Veiled Forgemark (i35+)".into(),
        FAM_HIDE50_VEIL => "Veiled Forgemark (i50+)".into(),
        FAM_LORD_ULAMAN_VEIL => "Ulaman Desecrated Veil".into(),
        FAM_LORD_AMANAMU_VEIL => "Amanamu Desecrated Veil".into(),
        FAM_LORD_KURGAL_VEIL => "Kurgal Desecrated Veil".into(),
        FAM_FLAT_EV => if v > 0 { format!("+{v} Flat EV") } else { "Flat EV".into() },
        FAM_PCT_EV => if v > 0 { format!("{v}% EV") } else { "% EV".into() },
        FAM_FLAT_AR => if v > 0 { format!("+{v} Flat AR") } else { "Flat AR".into() },
        FAM_PCT_AR => if v > 0 { format!("{v}% AR") } else { "% AR".into() },
        FAM_GOOD_LIFE => if v > 0 { format!("+{v} Max Life") } else { "Max Life".into() },
        FAM_GOOD_MANA => if v > 0 { format!("+{v} Max Mana") } else { "Max Mana".into() },
        FAM_GOOD_SPIRIT => if v > 0 { format!("+{v} Spirit") } else { "Spirit".into() },
        FAM_CHARM_SLOTS => if v > 0 { format!("+{v} Charm Slot") } else { "+Charm Slot".into() },
        FAM_SPELL_LVL => if v > 0 { format!("+{v} Spell Skills") } else { "+Spell Skills".into() },
        FAM_PROJ_LVL => if v > 0 { format!("+{v} Proj Skills") } else { "+Proj Skills".into() },
        FAM_MELEE_LVL => if v > 0 { format!("+{v} Melee Skills") } else { "+Melee Skills".into() },
        FAM_SPELL_DMG => if v > 0 { format!("{v}% Spell Dmg") } else { "Spell Dmg".into() },
        FAM_PHYS_PCT => if v > 0 { format!("{v}% Phys Dmg") } else { "% Phys Dmg".into() },
        FAM_FLAT_ATK => if v > 0 { format!("+{v} Flat Atk") } else { "Flat Attack".into() },
        FAM_BOW_PROJ_DMG => if v > 0 { format!("{v}% Proj Dmg") } else { "Proj Dmg".into() },
        FAM_ATK_SPEED => if v > 0 { format!("{v}% Attack Speed") } else { "Attack Speed".into() },
        FAM_CAST_SPEED => if v > 0 { format!("{v}% Cast Speed") } else { "Cast Speed".into() },
        FAM_CRIT_CHANCE => if v > 0 { format!("{v}% Crit Chance") } else { "Crit Chance".into() },
        FAM_CRIT_MULTI => if v > 0 { format!("{v}% Crit Bonus") } else { "Crit Bonus".into() },
        FAM_GOOD_CHAOS_RES => if v > 0 { format!("+{v}% Chaos Res") } else { "Chaos Res".into() },
        FAM_GOOD_RARITY => if v > 0 { format!("{v}% Rarity") } else { "Rarity".into() },
        FAM_FLAT_ELE => if v > 0 { format!("+{v} Flat Ele") } else { "Flat Ele Dmg".into() },
        FAM_PCT_AR_ES => if v > 0 { format!("{v}% AR/ES") } else { "% AR/ES".into() },
        FAM_PCT_EV_ES => if v > 0 { format!("{v}% EV/ES") } else { "% EV/ES".into() },
        FAM_PCT_AR_EV => if v > 0 { format!("{v}% AR/EV") } else { "% AR/EV".into() },
        FAM_PCT_AR_EV_ES => if v > 0 { format!("{v}% AR/EV/ES") } else { "% AR/EV/ES".into() },
        FAM_ES_RECHARGE => if v > 0 { format!("{v}% ES Recharge") } else { "ES Recharge".into() },
        FAM_DEAD_P => "Low-tier Prefix".into(),
        FAM_DEAD_S => "Low-tier Suffix".into(),
        _ => if side == 0 { "Off-stat Prefix".into() } else { "Off-stat Suffix".into() },
    }
}

/// One deterministic legal crafting move emitted by [`compute_legal_moves`] (`pcb legal-moves`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LegalMoveInfo {
    pub kind: String,
    pub name: String,
    pub omen: String,
    pub outcome_summary: String,
    pub step_cost_d: f64,
    pub step_cost_c: f64,
    pub ev_1step_d: f64,
    pub net_gain_d: f64,
}

/// Deterministic explanation of why a major crafting category is illegal for an item.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IllegalMoveReason {
    pub category: String,
    pub reason: String,
}

/// Full deterministic legal-moves audit for a PoE2 1.0 item (`pcb legal-moves`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LegalMovesReport {
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub slot_id: u8,
    pub rarity: String,
    pub ilvl: u8,
    pub quality: u8,
    pub sockets: u8,
    pub corrupted: bool,
    pub prefixes: u8,
    pub suffixes: u8,
    pub max_prefixes: u8,
    pub max_suffixes: u8,
    pub has_crafted: bool,
    pub has_fractured: bool,
    pub has_desecrated: bool,
    pub chaos_per_div: f64,
    pub finishing_cost: FinishingCost,
    pub legal_moves: Vec<LegalMoveInfo>,
    pub illegal_reasons: Vec<IllegalMoveReason>,
}

/// Deterministically enumerate EVERY legal crafting move (with Omen, exact `poe2db_1_0.json`
/// outcome summary, and live step cost) AND explain every blocked move category for an item.
pub fn compute_legal_moves(
    parsed: &crate::parser::ParsedItem,
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
) -> LegalMovesReport {
    let cpd = pr.effective_cpd();
    let (p_cnt, s_cnt) = st.count_ps();
    let (max_p, max_s) = st.max_ps_for(meta);
    let flg = st.flags_union();
    let crafted_cap = meta.crafted_mod_cap.max(1);
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    let has_crafted = crafted_cnt > 0;
    let crafted_at_cap = crafted_cnt >= crafted_cap;
    let has_fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
    let has_desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;
    let has_veiled = (flg & FLG_VEILED) != 0;
    let finishing_cost = compute_finishing_cost_for_state(st, meta, pr);

    let mut acts = Vec::with_capacity(64);
    legal_actions_with_pools(st, meta, pr, Some(pools), &mut acts);

    let mut legal_moves = Vec::with_capacity(acts.len());
    for act in &acts {
        let desc = crate::orbs::describe_orb_move(st, act, meta, pr, Some(pools));
        let kind = action_kind_str(act.kind).to_string();
        let step_cost_d = if act.cost_d > 0.0 {
            ((act.cost_d * 10_000.0).round() / 10_000.0).max(0.0001)
        } else {
            0.0
        };
        let step_cost_c = (act.cost_d * cpd * 10.0).round() / 10.0;

        legal_moves.push(LegalMoveInfo {
            kind,
            name: desc.label,
            omen: desc.omen,
            outcome_summary: desc.outcome_summary,
            step_cost_d,
            step_cost_c,
            ev_1step_d: 0.0,
            net_gain_d: 0.0,
        });
    }

    legal_moves.sort_by(|a, b| {
        let a_stop = a.kind == "STOP";
        let b_stop = b.kind == "STOP";
        b_stop
            .cmp(&a_stop)
            .then_with(|| a.step_cost_d.partial_cmp(&b.step_cost_d).unwrap_or(Ordering::Equal))
            .then_with(|| a.name.cmp(&b.name))
    });

    // Deterministic illegal-move explanations so neither humans nor agents hallucinate illegal steps.
    let mut illegal_reasons: Vec<IllegalMoveReason> = Vec::new();
    let mut push_reason = |cat: &str, reason: String| {
        illegal_reasons.push(IllegalMoveReason {
            category: cat.to_string(),
            reason,
        });
    };

    if meta.corrupted || st.is_unique() {
        push_reason(
            "All Crafting Currency",
            if st.is_unique() {
                "Unique items cannot be modified with rare/magic crafting currency".into()
            } else {
                "Item is Corrupted — no crafting currency, quality, or runes allowed".into()
            },
        );
    } else if st.is_normal() {
        push_reason(
            "Augmentation / Regal / Greater Essences",
            "Requires a Magic item (use Transmutation first)".into(),
        );
        push_reason(
            "Exalts / Perfect Essences / Forgemarks / Desecration / Bloodvial / Void Flux",
            "Requires a Rare item (use Alchemy or Transmute -> Regal/Greater Essence first)".into(),
        );
    } else if st.is_magic() {
        if p_cnt + s_cnt >= 2 {
            push_reason(
                "Orb of Augmentation",
                format!(
                    "Magic items cap at 2 explicit mods (1P + 1S); item already has {}P + {}S",
                    p_cnt, s_cnt
                ),
            );
        }
        if crafted_at_cap {
            push_reason(
                "Greater Essences",
                format!(
                    "Crafted cap {crafted_cnt}/{crafted_cap} reached — item already has maximum Crafted/Essence modifiers"
                ),
            );
        }
        push_reason(
            "Orb of Alchemy",
            "Normal-only currency — Orb of Alchemy cannot be used on Magic items (use Regal Orb or Greater Essence instead)".into(),
        );
        if has_fractured {
            push_reason(
                "Forgemarks",
                "Item is Fractured — Forgemarks require Fractured: No".into(),
            );
        }
        push_reason(
            "Exalts / Perfect Essences / Desecration / Bloodvial / Void Flux",
            "Rare-only crafting currency — upgrade Magic -> Rare via Regal or Greater Essence first".into(),
        );
    } else {
        // Rare item checks
        push_reason(
            "Transmute / Augment / Regal / Alchemy",
            "Normal/Magic-only currency (item is Rare)".into(),
        );
        push_reason(
            "Greater Essences",
            "Greater Essences are Magic -> Rare ONLY (never legal on Rare items)".into(),
        );
        if crafted_at_cap {
            push_reason(
                "Perfect Essences / Corrupted Essences / Alloys",
                format!(
                    "Crafted cap {crafted_cnt}/{crafted_cap} reached (requires Crafted: No unless Astrid's Creativity is socketed)"
                ),
            );
        }
        let fracturable_cnt = (0..(st.len as usize))
            .filter(|&i| crate::state::is_mod_flags_fracturable(mod_flags(st.mods[i])))
            .count();
        if has_fractured {
            push_reason(
                "Forgemarks & Upgrading Forgemarks",
                "Item is Fractured — Forgemarks require Fractured: No".into(),
            );
            push_reason(
                "Bloodvials",
                "Item is Fractured — Bloodvials add a fractured Bloodmark and require Fractured: No".into(),
            );
            push_reason(
                "Fracturing Orb",
                "Item already has a Fractured modifier".into(),
            );
        } else if fracturable_cnt < 4 {
            push_reason(
                "Fracturing Orb",
                format!(
                    "Requires >= 4 fracturable modifiers (Desecrated/Veiled/Mark of the Abyssal Lord mods cannot be fractured; item has {fracturable_cnt})"
                ),
            );
        }
        if !matches!(
            slot_category(meta.slot_id),
            CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY
        ) {
            push_reason(
                "Abyssal Lord Omens (Sovereign / Liege / Blackblooded)",
                format!(
                    "Strictly Weapons, Quivers & Jewellery ONLY — NEVER legal on {}",
                    parsed.slot_key
                ),
            );
        }
        let unfrac_p = (0..(st.len as usize))
            .filter(|&i| {
                let m = st.mods[i];
                mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) == 0
            })
            .count();
        let unfrac_s = (0..(st.len as usize))
            .filter(|&i| {
                let m = st.mods[i];
                mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0
            })
            .count();
        if p_cnt >= max_p {
            push_reason(
                "Prefix Exaltation",
                format!("{p_cnt}/{max_p} Prefixes full — no open Prefix slot"),
            );
            if unfrac_p == 0 && !crafted_at_cap {
                push_reason(
                    "Prefix Essences",
                    format!(
                        "{max_p}/{max_p} Prefixes Fractured — zero removable or open prefixes"
                    ),
                );
            }
        }
        if s_cnt >= max_s {
            push_reason(
                "Suffix Exaltation",
                format!("{s_cnt}/{max_s} Suffixes full — no open Suffix slot"),
            );
            if unfrac_s == 0 && !crafted_at_cap {
                push_reason(
                    "Suffix Essences / Essence of Horror",
                    format!(
                        "{max_s}/{max_s} Suffixes Fractured — zero removable or open suffixes"
                    ),
                );
            }
        }
        if has_desecrated {
            push_reason(
                "Abyssal Desecration",
                if has_veiled {
                    "Item already has an unrevealed Desecrated modifier — unveil at the Well of Souls first".into()
                } else {
                    "Item already has a Desecrated modifier (cap 1/1)".into()
                },
            );
        }
        let has_explicit_chaos = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            let f = mod_fam(m);
            (mod_flags(m) & FLG_CRAFTED) == 0
                && (f == FAM_GOOD_CHAOS_RES || (f == FAM_DESEC_S && mod_val(m) > 0))
        });
        let has_explicit_ele = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            let f = mod_fam(m);
            (mod_flags(m) & FLG_CRAFTED) == 0
                && (f == FAM_GOOD_RES || f == FAM_GOOD_RES_T1 || f == FAM_DESEC_RES_T1)
        });
        if has_explicit_chaos {
            push_reason(
                "Void Flux",
                "Explicit Chaos Resistance > 0 — Void Flux requires 0 explicit Chaos Res".into(),
            );
        } else if !has_explicit_ele {
            push_reason(
                "Void Flux",
                "No explicit Elemental Resistance modifier to convert into Chaos Res".into(),
            );
        }
        if !has_fractured {
            if slot_category(meta.slot_id) != CAT_JEWEL && meta.ilvl > 64 {
                push_reason(
                    "Base Forgemarks (Crimson Iron / Scarlet Hide / Vermilion Gold)",
                    format!(
                        "Item Level {} exceeds Maximum Item Level 64 — use Greater (min mod i35) or Perfect (min mod i50) Forgemarks instead",
                        meta.ilvl
                    ),
                );
            }
            if slot_category(meta.slot_id) != CAT_JEWEL && meta.ilvl > 35 {
                push_reason(
                    "Upgrading Forgemarks (Sanguar Thread / Oil / Resin)",
                    format!(
                        "Item Level {} exceeds Maximum Item Level 35 — Upgrading Forgemarks only apply to items up to ilvl 35",
                        meta.ilvl
                    ),
                );
            }
            if slot_category(meta.slot_id) == CAT_JEWEL {
                // Bloodstone of Sevira IS legal on Jewels (no ilvl 65 gate); gear Bloodvials are not.
                push_reason(
                    "Gear Bloodvials (Eldra / Rithva / Sevira / Komaki)",
                    format!(
                        "Gear Bloodvials are not legal on {} — use Bloodstone of Sevira instead",
                        parsed.slot_key
                    ),
                );
            } else if pools.caps.bloodmark_count == 0 {
                if matches!(meta.slot_id, SLOT_FOCUS | SLOT_SHIELD) {
                    if meta.ilvl < 65 {
                        push_reason(
                            "Bloodvials",
                            format!(
                                "Item Level {} < required Bloodmark min ilvl 65",
                                meta.ilvl
                            ),
                        );
                    } else {
                        push_reason(
                            "Bloodvials",
                            format!(
                                "Bloodvial of Eldra is legal on {} (PoE2 1.0.1, ilvl >= 65), but the loaded poe2db_1_0.json has no synced Bloodmark mod pool for this slot yet — re-sync poe2db to evaluate EV",
                                parsed.slot_key
                            ),
                        );
                    }
                } else {
                    push_reason(
                        "Bloodvials",
                        format!("No Bloodmark pool exists for slot {}", parsed.slot_key),
                    );
                }
            } else if meta.ilvl < pools.caps.bloodmark_min_ilvl {
                push_reason(
                    "Bloodvials",
                    format!(
                        "Item Level {} < required Bloodmark min ilvl {}",
                        meta.ilvl, pools.caps.bloodmark_min_ilvl
                    ),
                );
            }
        }
        if !has_desecrated && slot_category(meta.slot_id) != CAT_JEWEL && meta.ilvl > 64 {
            push_reason(
                "Gnawed Abyssal Bones (Gnawed Rib / Collarbone / Jawbone)",
                format!(
                    "Item Level {} exceeds Maximum Item Level 64 — use Preserved or Ancient Bones instead",
                    meta.ilvl
                ),
            );
        }
    }

    LegalMovesReport {
        item_name: parsed.name.clone(),
        base_type: parsed.base_type.clone(),
        slot_key: parsed.slot_key.clone(),
        slot_id: meta.slot_id,
        rarity: parsed.rarity.clone(),
        ilvl: meta.ilvl,
        quality: meta.actual_quality,
        sockets: meta.actual_sockets,
        corrupted: meta.corrupted,
        prefixes: p_cnt,
        suffixes: s_cnt,
        max_prefixes: max_p,
        max_suffixes: max_s,
        has_crafted,
        has_fractured,
        has_desecrated,
        chaos_per_div: (cpd * 100.0).round() * 0.01,
        finishing_cost,
        legal_moves,
        illegal_reasons,
    }
}
