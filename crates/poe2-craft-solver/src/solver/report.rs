//! Solver output types, outcome summarization, action labels, unveil pick hints, and `compute_legal_moves`.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::*;
use super::capabilities::unveil_desirability;
use crate::gbdt::GbdtBank;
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
    /// Exact solver-targeted modifier token(s) from `CraftState::mods` (e.g. the 2 mods targeted
    /// by `ACT_HIDE_2X_P/S`, or the 1 mod targeted by Forgemark/Bloodvial/Upgrade/Cycle).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_mods: Vec<u64>,
    /// Top 2–3 dynamically ranked target mod families for `UNVEIL_*` / `UNVEIL_FM` moves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unveil_picks: Vec<UnveilPickTarget>,
    /// Concise `<72`-char target pick banner (`"PICK: Flat ES (~31d) > %ES (~22d) · Reroll if miss"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unveil_pick_hint: Option<String>,
}

/// Depth-N Expectimax solver output.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExpectimaxOutput {
    pub engine: String,
    pub current_value_d: f64,
    pub current_floor_q30_d: f64,
    pub current_median_q50_d: f64,
    pub depth: u8,
    pub states_evaluated: usize,
    pub elapsed_ms: f64,
    pub ranked_lines: Vec<RawRankedLine>,
}

/// Monte Carlo risk distribution over the infinite-horizon optimal MDP policy.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RiskRollout {
    pub p10_net_d: f64,
    pub p50_net_d: f64,
    pub p90_net_d: f64,
    pub p50_spend_d: f64,
    pub p90_spend_d: f64,
    pub p90_exit_d: f64,
    pub pct_hit_30d: f64,
}

/// Risk/EV Pareto frontier entry from the infinite-horizon MDP.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParetoMove {
    pub action: String,
    pub kind: String,
    pub ev_d: f64,
    pub floor_ev_d: f64,
    pub std_d: f64,
    pub exp_total_spend_d: f64,
}

/// Infinite-Horizon Howard Policy Iteration MDP summary with risk rollouts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MdpSummary {
    pub engine: String,
    pub current_value_d: f64,
    pub current_floor_q30_d: f64,
    pub optimal_ev_d: f64,
    pub optimal_floor_ev_d: f64,
    pub optimal_exp_spend_d: f64,
    pub optimal_std_d: f64,
    pub states_in_mdp: usize,
    pub policy_iterations: usize,
    pub elapsed_ms: f64,
    pub rollout: RiskRollout,
    pub pareto_frontier: Vec<ParetoMove>,
    pub ranked_lines: Vec<RawRankedLine>,
}


/// Optimal closed-form Pandora's Box solution for the Double-Fracture Essence-Desecration Cycle
/// ("Free Omen of Light" Loop) on a full target side with `max_side - 1` fractured mods.
#[derive(Clone, Debug)]
pub(super) struct EssenceDesecCyclePlan {
    pub(super) side: u8,
    pub(super) lone_idx: usize,
    pub(super) essence_name: String,
    pub(super) bone_name: &'static str,
    pub(super) lord_idx: Option<usize>,
    pub(super) first_step_needs_essence: bool,
    pub(super) first_cycle_cost_d: f64,
    pub(super) v_loop_d: f64,
    #[allow(dead_code)]
    pub(super) optimal_ev_d: f64,
    pub(super) p_hit: f64,
    pub(super) miss_prob: f64,
    pub(super) expected_cycles: f64,
    pub(super) expected_total_spend_d: f64,
    pub(super) std_spend_d: f64,
    pub(super) ce_ev_d: f64,
    /// Optimal Keep-List outcomes sorted descending by `V_i`: `(prob, mod_tok, v_i, es_proj)`.
    pub(super) keep_outcomes: Vec<(f64, u64, f64, i32)>,
}

pub(super) fn format_essence_desec_cycle_label(plan: &EssenceDesecCyclePlan, cpd: f64) -> String {
    let side_upper = if plan.side == 0 { "PREFIX" } else { "SUFFIX" };
    let necro_short = if plan.side == 0 {
        "Sinistral Necromancy"
    } else {
        "Dextral Necromancy"
    };
    let lord_tag = plan
        .lord_idx
        .and_then(|li| crate::orbs::ABYSSAL_LORD_OMENS.get(li))
        .map(|&(omen_nm, _)| format!(" + {omen_nm}"))
        .unwrap_or_default();
    let spend_str = if plan.expected_total_spend_d >= 0.85 {
        format!("{:.1}d avg", plan.expected_total_spend_d)
    } else {
        format!("{:.0}c avg", (plan.expected_total_spend_d * cpd).round().max(1.0))
    };
    if plan.first_step_needs_essence {
        format!(
            "Essence Cycle [{side_upper}]: {} -> {necro_short}{lord_tag} + {} (~{:.1} cyc, {spend_str})",
            plan.essence_name, plan.bone_name, plan.expected_cycles
        )
    } else {
        format!(
            "Essence Cycle [{side_upper}]: {necro_short}{lord_tag} + {} (repeat w/ {}, ~{:.1} cyc, {spend_str})",
            plan.bone_name, plan.essence_name, plan.expected_cycles
        )
    }
}

pub(super) fn build_essence_desec_cycle_outcomes(
    root: &CraftState,
    meta: &ItemMeta,
    plan: &EssenceDesecCyclePlan,
) -> Vec<ActionOutcome> {
    let mut outs: Vec<ActionOutcome> = Vec::with_capacity(5);
    let rem_tok = (plan.lone_idx < (root.len as usize)).then(|| root.mods[plan.lone_idx]);
    let direct_cnt = if plan.keep_outcomes.len() <= 4 {
        plan.keep_outcomes.len()
    } else {
        3
    };
    for &(p_i, tok_i, v_i, es_p) in plan.keep_outcomes.iter().take(direct_cnt) {
        outs.push(ActionOutcome {
            prob: (p_i * 10000.0).round() * 0.0001,
            label: format!("Keep: {}", describe_mod_token(tok_i, meta.slot_id)),
            es_proj: es_p,
            ev_from_here_d: (v_i * 100.0).round() * 0.01,
            next_best: "STOP".to_string(),
            next_steps: vec!["Sell As-Is".to_string()],
            removed_mod: rem_tok,
            added_mod: Some(tok_i),
        });
    }
    if plan.keep_outcomes.len() > direct_cnt {
        let mut p_rest = 0.0f64;
        let mut ev_w = 0.0f64;
        let mut es_w = 0.0f64;
        let mut names: Vec<String> = Vec::new();
        for &(p_i, tok_i, v_i, es_p) in plan.keep_outcomes.iter().skip(direct_cnt) {
            p_rest += p_i;
            ev_w += p_i * v_i;
            es_w += p_i * (es_p as f64);
            if names.len() < 2 {
                let d = describe_mod_token(tok_i, meta.slot_id);
                if !names.contains(&d) {
                    names.push(d);
                }
            }
        }
        if p_rest > 1e-4 {
            let tail_lbl = if names.is_empty() {
                "Keep: Other Target(s)".to_string()
            } else {
                format!("Keep: {}", names.join(" / "))
            };
            outs.push(ActionOutcome {
                prob: (p_rest * 10000.0).round() * 0.0001,
                label: tail_lbl,
                es_proj: (es_w / p_rest).round() as i32,
                ev_from_here_d: ((ev_w / p_rest) * 100.0).round() * 0.01,
                next_best: "STOP".to_string(),
                next_steps: vec!["Sell As-Is".to_string()],
                removed_mod: rem_tok,
                added_mod: None,
            });
        }
    }
    if plan.miss_prob > 0.001 {
        let necro_abbr = if plan.side == 0 { "S.Necro" } else { "D.Necro" };
        let ess_abbr = abbreviate_cycle_essence(&plan.essence_name);
        let repeat_step = format!("Repeat: {ess_abbr} -> {necro_abbr} + {}", plan.bone_name);
        outs.push(ActionOutcome {
            prob: (plan.miss_prob * 10000.0).round() * 0.0001,
            label: format!("Miss -> Repeat Cycle (~{:.1} cyc avg)", plan.expected_cycles),
            es_proj: projected_es(root, meta, false),
            ev_from_here_d: (plan.v_loop_d * 100.0).round() * 0.01,
            next_best: repeat_step.clone(),
            next_steps: vec![repeat_step],
            removed_mod: None,
            added_mod: None,
        });
    }
    outs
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

/// Family-level category name (without rolled numbers) for grouped stochastic outcome buckets.
fn mod_group_name(tok: u64, slot_id: u8) -> Option<&'static str> {
    match mod_fam(tok) {
        FAM_MS => Some("Move Speed"),
        FAM_FLAT_ES => Some("Flat ES"),
        FAM_PCT_ES => Some("% ES"),
        FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA | FAM_HYB_ES_FLAT => Some("Hybrid ES"),
        FAM_MINION => Some("+Minion"),
        FAM_HORROR => Some("Horror"),
        FAM_CRAFTED_CHASE => Some("Crafted Chase"),
        FAM_ELDRA_S => Some(if slot_id == SLOT_BOOTS { "Cannot be Frozen" } else { "Bloodmark" }),
        FAM_DESEC_CB | FAM_DESEC_RES_T1 => Some("T1 Desecrated"),
        FAM_DESEC_S => Some("Mid Desecrated"),
        FAM_GOOD_RES_T1 | FAM_GOOD_RES => Some("Ele Res"),
        FAM_GOOD_CHAOS_RES => Some("Chaos Res"),
        FAM_GOOD_INT => Some("Int"),
        FAM_FLAT_EV | FAM_PCT_EV => Some("Evasion"),
        FAM_FLAT_AR | FAM_PCT_AR => Some("Armour"),
        FAM_GOOD_LIFE => Some("Life"),
        FAM_GOOD_MANA => Some("Mana"),
        FAM_GOOD_SPIRIT => Some("Spirit"),
        FAM_CHARM_SLOTS => Some("+Charm"),
        FAM_SPELL_LVL => Some("+Spell"),
        FAM_PROJ_LVL => Some("+Proj"),
        FAM_MELEE_LVL => Some("+Melee"),
        FAM_SPELL_DMG => Some("Spell Dmg"),
        FAM_PHYS_PCT | FAM_FLAT_ATK => Some("Phys Dmg"),
        FAM_BOW_PROJ_DMG => Some("Proj Dmg"),
        FAM_ATK_SPEED => Some("Atk Speed"),
        FAM_CAST_SPEED => Some("Cast Speed"),
        FAM_CRIT_CHANCE | FAM_CRIT_MULTI => Some("Crit"),
        FAM_GOOD_RARITY => Some("Rarity"),
        FAM_FLAT_ELE => Some("Flat Ele"),
        FAM_PCT_AR_ES | FAM_PCT_EV_ES | FAM_PCT_AR_EV | FAM_PCT_AR_EV_ES => Some("Hybrid Def"),
        FAM_ES_RECHARGE => Some("ES Recharge"),
        FAM_ALL_RES => Some("All Res"),
        _ => None,
    }
}

/// Crisp family label for Unveil / Forgemark Reveal pick hints (skips dead/placeholder families).
fn unveil_pick_family_label(tok: u64, slot_id: u8) -> Option<&'static str> {
    match mod_fam(tok) {
        FAM_MS => Some("Move Speed"),
        FAM_FLAT_ES => Some("Flat ES"),
        FAM_PCT_ES => Some("%ES"),
        FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA | FAM_HYB_ES_FLAT => Some("Hybrid ES"),
        FAM_MINION => Some("+Minion"),
        FAM_ELDRA_S => Some(if slot_id == SLOT_BOOTS { "No Freeze" } else { "Bloodmark" }),
        FAM_DESEC_CB => Some("T1 Desec"),
        FAM_DESEC_RES_T1 => Some("Desec Res"),
        FAM_DESEC_S => Some("Desec Mod"),
        FAM_ALL_RES => Some("All Res"),
        FAM_GOOD_RES_T1 | FAM_GOOD_RES => Some("Ele Res"),
        FAM_GOOD_CHAOS_RES => Some("Chaos Res"),
        FAM_GOOD_INT => Some("Int"),
        FAM_FLAT_EV | FAM_PCT_EV => Some("Evasion"),
        FAM_FLAT_AR | FAM_PCT_AR => Some("Armour"),
        FAM_GOOD_LIFE => Some("Life"),
        FAM_GOOD_MANA => Some("Mana"),
        FAM_GOOD_SPIRIT => Some("Spirit"),
        FAM_CHARM_SLOTS => Some("+Charm"),
        FAM_SPELL_LVL => Some("+Spell"),
        FAM_PROJ_LVL => Some("+Proj"),
        FAM_MELEE_LVL => Some("+Melee"),
        FAM_SPELL_DMG => Some("Spell Dmg"),
        FAM_PHYS_PCT | FAM_FLAT_ATK => Some("Phys Dmg"),
        FAM_BOW_PROJ_DMG => Some("Proj Dmg"),
        FAM_ATK_SPEED => Some("Atk Speed"),
        FAM_CAST_SPEED => Some("Cast Speed"),
        FAM_CRIT_CHANCE | FAM_CRIT_MULTI => Some("Crit"),
        FAM_GOOD_RARITY => Some("Rarity"),
        FAM_FLAT_ELE => Some("Flat Ele"),
        FAM_PCT_AR_ES | FAM_PCT_EV_ES | FAM_PCT_AR_EV | FAM_PCT_AR_EV_ES => Some("Hybrid Def"),
        FAM_ES_RECHARGE => Some("ES Recharge"),
        _ => None,
    }
}

fn fmt_unveil_pick_ev(ev_d: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
    if !ev_d.is_finite() || ev_d <= 0.0 {
        return "~0c".to_string();
    }
    if ev_d >= 0.85 {
        if ev_d >= 10.0 || (ev_d - ev_d.round()).abs() < 0.05 {
            format!("~{:.0}d", ev_d)
        } else {
            format!("~{:.1}d", ev_d)
        }
    } else {
        format!("~{:.0}c", (ev_d * eff_cpd).round().max(1.0))
    }
}

/// Format top 2–3 ranked unveil/reveal target mod families into a concise `< 72`-char hint string
/// (e.g. `"PICK: Flat ES (~31d) > %ES (~22d) · Reroll if miss"`).
pub fn format_unveil_pick_hint(
    picks: &[UnveilPickTarget],
    is_echo: bool,
    cpd: f64,
) -> Option<String> {
    if picks.is_empty() {
        return None;
    }
    const MAX_CHARS: usize = 71;
    let tail = if is_echo { " · Reroll if miss" } else { "" };

    for n in (1..=picks.len().min(3)).rev() {
        let joined = picks[..n]
            .iter()
            .map(|p| format!("{} ({})", p.label, fmt_unveil_pick_ev(p.ev_d, cpd)))
            .collect::<Vec<_>>()
            .join(" > ");
        let cand = format!("PICK: {joined}{tail}");
        if cand.chars().count() <= MAX_CHARS {
            return Some(cand);
        }
    }
    if picks.len() >= 2 {
        let compact = format!("PICK: {} > {}{tail}", picks[0].label, picks[1].label);
        if compact.chars().count() <= MAX_CHARS {
            return Some(compact);
        }
    }
    let fallback = format!(
        "PICK: {} ({}){tail}",
        picks[0].label,
        fmt_unveil_pick_ev(picks[0].ev_d, cpd)
    );
    Some(fallback.chars().take(MAX_CHARS).collect())
}

/// Dynamically derive top 2–3 ranked target mod families directly from the solver's evaluated
/// unveil/reveal outcome branches (`ACT_UNVEIL_NO_ECHO`, `ACT_UNVEIL_ECHO`, `ACT_UNVEIL_FM`).
pub(super) fn compute_unveil_pick_targets(
    act_kind: u8,
    meta: &ItemMeta,
    raw: &[RawOutcomeEntry],
    cpd: f64,
) -> (Vec<UnveilPickTarget>, Option<String>) {
    if !matches!(
        act_kind,
        ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO | ACT_UNVEIL_FM
    ) || raw.is_empty()
    {
        return (Vec::new(), None);
    }

    struct FamAgg {
        label: &'static str,
        max_ev_d: f64,
        ev_wsum: f64,
        prob_sum: f64,
        max_desir: u32,
    }
    impl FamAgg {
        fn mean_ev(&self) -> f64 {
            if self.prob_sum > 0.0 {
                self.ev_wsum / self.prob_sum
            } else {
                self.max_ev_d
            }
        }
    }

    let mut fams: Vec<FamAgg> = Vec::with_capacity(12);
    for r in raw {
        if !r.ev_from_here_d.is_finite() || r.added.is_empty() {
            continue;
        }
        let mut seen_in_entry: [Option<&'static str>; 6] = [None; 6];
        let mut seen_n = 0usize;
        for &tok in &r.added {
            let Some(lbl) = unveil_pick_family_label(tok, meta.slot_id) else {
                continue;
            };
            let desir = unveil_desirability(tok, meta);
            let already = seen_in_entry[..seen_n].contains(&Some(lbl));
            if let Some(agg) = fams.iter_mut().find(|f| f.label == lbl) {
                if r.ev_from_here_d > agg.max_ev_d {
                    agg.max_ev_d = r.ev_from_here_d;
                }
                if desir > agg.max_desir {
                    agg.max_desir = desir;
                }
                if !already {
                    agg.ev_wsum += r.prob * r.ev_from_here_d;
                    agg.prob_sum += r.prob;
                }
            } else {
                fams.push(FamAgg {
                    label: lbl,
                    max_ev_d: r.ev_from_here_d,
                    ev_wsum: r.prob * r.ev_from_here_d,
                    prob_sum: r.prob,
                    max_desir: desir,
                });
            }
            if !already && seen_n < seen_in_entry.len() {
                seen_in_entry[seen_n] = Some(lbl);
                seen_n += 1;
            }
        }
    }

    if fams.is_empty() {
        return (Vec::new(), None);
    }

    fams.sort_by(|a, b| {
        if (b.max_ev_d - a.max_ev_d).abs() > 0.05 {
            return b.max_ev_d.total_cmp(&a.max_ev_d);
        }
        let ma = a.mean_ev();
        let mb = b.mean_ev();
        if (mb - ma).abs() > 0.05 {
            return mb.total_cmp(&ma);
        }
        b.max_desir
            .cmp(&a.max_desir)
            .then_with(|| b.prob_sum.total_cmp(&a.prob_sum))
            .then_with(|| a.label.cmp(b.label))
    });

    let picks: Vec<UnveilPickTarget> = fams
        .into_iter()
        .take(3)
        .map(|f| UnveilPickTarget {
            label: f.label.to_string(),
            ev_d: (f.max_ev_d * 100.0).round() * 0.01,
            prob: (f.prob_sum.clamp(0.0, 1.0) * 10_000.0).round() * 0.0001,
        })
        .collect();
    let hint = format_unveil_pick_hint(&picks, act_kind == ACT_UNVEIL_ECHO, cpd);
    (picks, hint)
}

/// Multiset diff of packed mod tokens between `before` and `after`.
pub(super) fn diff_craft_states(before: &CraftState, after: &CraftState) -> (Vec<u64>, Vec<u64>) {
    let mut matched_after = [false; 6];
    let mut removed = Vec::new();
    for i in 0..(before.len as usize) {
        let bm = before.mods[i];
        let mut found = false;
        for (j, ma) in matched_after.iter_mut().enumerate().take(after.len as usize) {
            if !*ma && after.mods[j] == bm {
                *ma = true;
                found = true;
                break;
            }
        }
        if !found {
            removed.push(bm);
        }
    }
    let mut added = Vec::new();
    for (j, &ma) in matched_after.iter().enumerate().take(after.len as usize) {
        if !ma {
            added.push(after.mods[j]);
        }
    }
    (removed, added)
}

fn describe_single_transition(
    act: &Action,
    removed: &[u64],
    added: &[u64],
    meta: &ItemMeta,
) -> String {
    match act.kind {
        ACT_ANNUL | ACT_ANNUL_P | ACT_ANNUL_S | ACT_OMEN_LIGHT => {
            if let Some(&rem) = removed.first() {
                format!("Removes {}", describe_mod_token(rem, meta.slot_id))
            } else {
                "Removes 1 mod".into()
            }
        }
        ACT_FRACTURE => {
            if let Some(&tok) = added.first().or_else(|| removed.first()) {
                format!("Fractures {}", describe_mod_token(tok, meta.slot_id))
            } else {
                "Fractures 1 mod".into()
            }
        }
        ACT_VOID_FLUX | ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX => {
            match (removed.first(), added.first()) {
                (Some(&rem), Some(&add)) => format!(
                    "Converts {} -> {}",
                    describe_mod_token(rem, meta.slot_id),
                    describe_mod_token(add, meta.slot_id)
                ),
                _ => "Converts Resistance".into(),
            }
        }
        ACT_UPGRADE_FM => match (removed.first(), added.first()) {
            (Some(&rem), Some(&add)) => format!(
                "Upgrades {} -> {}",
                describe_mod_token(rem, meta.slot_id),
                describe_mod_token(add, meta.slot_id)
            ),
            _ => "Upgrades 1 mod +1 tier".into(),
        },
        ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S => {
            match (removed.first(), added.first()) {
                (Some(&rem), Some(&add)) => format!(
                    "Removes {} -> Adds {}",
                    describe_mod_token(rem, meta.slot_id),
                    describe_mod_token(add, meta.slot_id)
                ),
                (None, Some(&add)) => format!("Adds {}", describe_mod_token(add, meta.slot_id)),
                _ => "Applies Essence".into(),
            }
        }
        ACT_SOCKET_ASTRID => {
            "Sockets Astrid's Creativity (1 rune socket consumed; Crafted cap 1 -> 2)".into()
        }
        ACT_RIB_P | ACT_RIB_S | ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S | ACT_GNAWED_RIB_P
        | ACT_GNAWED_RIB_S | ACT_LORD_DESEC => {
            if let Some(&rem) = removed.first() {
                format!(
                    "Removes {} -> Veils Desecrated",
                    describe_mod_token(rem, meta.slot_id)
                )
            } else if let Some(&add) = added.first() {
                format!("Adds {}", describe_mod_token(add, meta.slot_id))
            } else {
                "Adds Desecrated Veil".into()
            }
        }
        ACT_HIDE_1 | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_1 | ACT_HIDE_S_35 | ACT_HIDE_S_50
        | ACT_ELDRA => {
            if let Some(&rem) = removed.first() {
                format!("Veils {}", describe_mod_token(rem, meta.slot_id))
            } else {
                "Applies Forgemark Veil".into()
            }
        }
        ACT_HIDE_2X_P | ACT_HIDE_2X_S => {
            if !added.is_empty() {
                let names: Vec<String> = added
                    .iter()
                    .take(2)
                    .map(|&m| describe_mod_token(m, meta.slot_id))
                    .collect();
                format!("Reveals {} (Frac)", names.join(" + "))
            } else {
                "Reveals 2x Forgemark (Frac)".into()
            }
        }
        _ => {
            if removed.is_empty() && !added.is_empty() {
                let names: Vec<String> = added
                    .iter()
                    .take(2)
                    .map(|&m| describe_mod_token(m, meta.slot_id))
                    .collect();
                format!("Hits {}", names.join(" + "))
            } else if !removed.is_empty() && !added.is_empty() {
                format!(
                    "Rerolls {} -> {}",
                    describe_mod_token(removed[0], meta.slot_id),
                    describe_mod_token(added[0], meta.slot_id)
                )
            } else if !removed.is_empty() {
                format!("Removes {}", describe_mod_token(removed[0], meta.slot_id))
            } else {
                "Unchanged".into()
            }
        }
    }
}

pub(super) struct RawOutcomeEntry {
    pub(super) prob: f64,
    pub(super) es_proj: i32,
    pub(super) ev_from_here_d: f64,
    pub(super) next_best: String,
    pub(super) next_steps: Vec<String>,
    pub(super) removed: Vec<u64>,
    pub(super) added: Vec<u64>,
}

#[inline]
pub(super) fn add_weighted_key<K: PartialEq>(weights: &mut Vec<(K, f64)>, key: K, w: f64) {
    if let Some(entry) = weights.iter_mut().find(|(k, _)| *k == key) {
        entry.1 += w;
    } else {
        weights.push((key, w));
    }
}

/// Extract exact packed `CraftState::mods` target token(s) for targeted actions so visual
/// slot highlighting always matches the exact target(s) evaluated by Expectimax / MDP.
pub(super) fn action_target_mods(st: &CraftState, act: &Action, meta: &ItemMeta) -> Vec<u64> {
    let mut out = Vec::new();
    match crate::orbs::decode_orb_op(act, meta) {
        crate::orbs::OrbOp::ForgemarkStacked2 {
            target_idx1,
            target_idx2,
            ..
        } => {
            if target_idx1 >= 0 && (target_idx1 as usize) < (st.len as usize) {
                out.push(st.mods[target_idx1 as usize]);
            }
            if target_idx2 >= 0
                && target_idx2 != target_idx1
                && (target_idx2 as usize) < (st.len as usize)
            {
                out.push(st.mods[target_idx2 as usize]);
            }
        }
        crate::orbs::OrbOp::Forgemark { target_idx, .. }
        | crate::orbs::OrbOp::EssenceDesecCycle { target_idx, .. }
            if target_idx >= 0 && (target_idx as usize) < (st.len as usize) =>
        {
            out.push(st.mods[target_idx as usize]);
        }
        _ => {}
    }
    out
}

/// When Expectimax evaluates multiple target pairs for the same stacked 2x Forgemark action
/// (`HIDE_2X_P` / `HIDE_2X_S` — e.g. Keeper Pair vs Cycle-Blocker Pair), retain ONLY the
/// strictly highest unrounded-EV pair per `(kind, cost_d)` so suboptimal duplicate target pairs
/// never clutter alternative lines.
pub(super) fn dedup_stacked_forgemark_pairs(
    ranked: &mut Vec<RawRankedLine>,
    raw_evs: &HashMap<(String, String), f64>,
    downsides: &HashMap<(String, String), f64>,
) {
    let mut best_by_kind_cost: HashMap<(String, i64), (usize, f64, f64)> = HashMap::new();
    let mut keep = vec![true; ranked.len()];
    for (i, line) in ranked.iter().enumerate() {
        if !matches!(line.kind.as_str(), "HIDE_2X_P" | "HIDE_2X_S") {
            continue;
        }
        let key = (line.kind.clone(), line.action.clone());
        let ev = raw_evs.get(&key).copied().unwrap_or(line.ev_d);
        let ds = downsides.get(&key).copied().unwrap_or(0.0);
        let gkey = (line.kind.clone(), (line.cost_d * 100.0).round() as i64);
        if let Some((prev_i, prev_ev, prev_ds)) = best_by_kind_cost.get_mut(&gkey) {
            if ev > *prev_ev + 1e-9 || ((ev - *prev_ev).abs() <= 1e-9 && ds < *prev_ds) {
                keep[*prev_i] = false;
                *prev_i = i;
                *prev_ev = ev;
                *prev_ds = ds;
            } else {
                keep[i] = false;
            }
        } else {
            best_by_kind_cost.insert(gkey, (i, ev, ds));
        }
    }
    let mut idx = 0usize;
    ranked.retain(|_| {
        let k = keep[idx];
        idx += 1;
        k
    });
}

#[inline]
pub(super) fn stop_ranked_line(
    label: String,
    st: &CraftState,
    meta: &ItemMeta,
    cur_val: f64,
    cur_floor: f64,
    include_mdp_stats: bool,
) -> RawRankedLine {
    RawRankedLine {
        action: label,
        kind: "STOP".into(),
        cost_d: 0.0,
        ev_d: cur_val,
        floor_ev_d: Some(cur_floor),
        gain_d: 0.0,
        exp_total_spend_d: include_mdp_stats.then_some(0.0),
        std_d: include_mdp_stats.then_some(0.0),
        outcomes: vec![ActionOutcome {
            prob: 1.0,
            label: "Sell As-Is".into(),
            es_proj: projected_es(st, meta, false),
            ev_from_here_d: cur_val,
            next_best: "STOP".into(),
            next_steps: Vec::new(),
            removed_mod: None,
            added_mod: None,
        }],
        target_mods: Vec::new(),
        unveil_picks: Vec::new(),
        unveil_pick_hint: None,
    }
}

pub(super) fn summarize_raw_outcomes(
    act: &Action,
    cur_val: f64,
    meta: &ItemMeta,
    mut raw: Vec<RawOutcomeEntry>,
) -> Vec<ActionOutcome> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by(|a, b| b.ev_from_here_d.total_cmp(&a.ev_from_here_d));

    // Small discrete branching (Annuls, Essences, Fractures, Flux, Bloodvials, Forgemarks):
    // preserve every individual outcome branch verbatim!
    if raw.len() <= 6 {
        return raw
            .into_iter()
            .map(|r| {
                let label = describe_single_transition(act, &r.removed, &r.added, meta);
                ActionOutcome {
                    prob: (r.prob * 10000.0).round() * 0.0001,
                    label,
                    es_proj: r.es_proj,
                    ev_from_here_d: (r.ev_from_here_d * 100.0).round() * 0.01,
                    next_best: r.next_best,
                    next_steps: r.next_steps,
                    removed_mod: (r.removed.len() == 1).then(|| r.removed[0]),
                    added_mod: (r.added.len() == 1).then(|| r.added[0]),
                }
            })
            .collect();
    }

    // Large stochastic pool (Exalts, Chaos, Whittling, Erasure, Augment, Regal, Unveil):
    // partition ALL transitions by `(is_hit_vs_baseline, is_dead_add, primary_next_step)` so 100% of
    // probability mass and exact weighted EV are preserved in 2–5 crisp buckets, and junk/dead
    // rerolls NEVER merge into a good-mod `"hit"` bucket (e.g. `"Ele Res / Int"`).
    struct Bucket {
        is_hit: bool,
        is_dead: bool,
        dead_side: Option<u8>,
        primary_next: String,
        prob: f64,
        ev_wsum: f64,
        es_wsum: f64,
        best_next_prob: f64,
        next_best: String,
        next_steps: Vec<String>,
        fam_weights: Vec<(&'static str, f64)>,
        member_count: usize,
        single_removed: Option<u64>,
        same_removed: bool,
        single_added: Option<u64>,
        single_label: Option<String>,
    }

    let mut buckets: Vec<Bucket> = Vec::new();
    let p_tot: f64 = raw.iter().map(|r| r.prob).sum();
    let mean_ev = if p_tot > 0.0 {
        raw.iter().map(|r| r.prob * r.ev_from_here_d).sum::<f64>() / p_tot
    } else {
        cur_val
    };
    let ev_spread =
        raw[0].ev_from_here_d - raw.last().map_or(raw[0].ev_from_here_d, |r| r.ev_from_here_d);
    let first_pnext = raw[0].next_steps.first().map_or("Sell As-Is", String::as_str);
    let single_primary_next = raw
        .iter()
        .all(|r| r.next_steps.first().map_or("Sell As-Is", String::as_str) == first_pnext);
    let first_hit = raw[0].ev_from_here_d >= cur_val - 0.05;
    let all_same_hit_flag = raw
        .iter()
        .all(|r| (r.ev_from_here_d >= cur_val - 0.05) == first_hit);
    // If every transition shares the same `(is_hit, primary_next)` (e.g. an Exalt where every roll
    // stops and sells as-is), split by value/quality tier so random multi-outcome steps never
    // collapse into a single "100% deterministic" bucket!
    let split_by_tier = single_primary_next && all_same_hit_flag && ev_spread > 0.25;

    for r in &raw {
        let has_dead_add = !r.added.is_empty()
            && r.added
                .iter()
                .all(|&m| mod_group_name(m, meta.slot_id).is_none() || !meta.is_good_mod(m));
        let added_side = if !r.added.is_empty() {
            let s0 = mod_side(r.added[0]);
            r.added.iter().all(|&m| mod_side(m) == s0).then_some(s0)
        } else {
            None
        };
        let is_hit = if has_dead_add {
            false
        } else if split_by_tier {
            r.ev_from_here_d >= mean_ev - 0.05
        } else {
            r.ev_from_here_d >= cur_val - 0.05
        };
        let primary_next = if split_by_tier {
            if has_dead_add {
                "__tier_offstat".to_string()
            } else if r.ev_from_here_d >= mean_ev - 0.05 {
                "__tier_high".to_string()
            } else {
                "__tier_mid".to_string()
            }
        } else {
            r.next_steps
                .first()
                .cloned()
                .unwrap_or_else(|| "Sell As-Is".to_string())
        };
        let b_idx = buckets
            .iter()
            .position(|b| {
                b.is_hit == is_hit && b.is_dead == has_dead_add && b.primary_next == primary_next
            })
            .unwrap_or_else(|| {
                buckets.push(Bucket {
                    is_hit,
                    is_dead: has_dead_add,
                    dead_side: if has_dead_add { added_side } else { None },
                    primary_next: primary_next.clone(),
                    prob: 0.0,
                    ev_wsum: 0.0,
                    es_wsum: 0.0,
                    best_next_prob: -1.0,
                    next_best: r.next_best.clone(),
                    next_steps: r.next_steps.clone(),
                    fam_weights: Vec::new(),
                    member_count: 0,
                    single_removed: (r.removed.len() == 1).then(|| r.removed[0]),
                    same_removed: r.removed.len() == 1,
                    single_added: (r.added.len() == 1).then(|| r.added[0]),
                    single_label: None,
                });
                buckets.len() - 1
            });

        let b = &mut buckets[b_idx];
        b.prob += r.prob;
        b.ev_wsum += r.prob * r.ev_from_here_d;
        b.es_wsum += r.prob * (r.es_proj as f64);
        b.member_count += 1;
        if b.is_dead && b.dead_side != added_side {
            b.dead_side = None;
        }
        if b.member_count == 1 && !b.is_dead {
            b.single_label = Some(describe_single_transition(act, &r.removed, &r.added, meta));
        } else {
            b.single_label = None;
            if b.member_count > 1 {
                b.single_added = None;
                if !b.same_removed || r.removed.len() != 1 || b.single_removed != Some(r.removed[0])
                {
                    b.same_removed = false;
                    b.single_removed = None;
                }
            }
        }
        if r.prob > b.best_next_prob {
            b.best_next_prob = r.prob;
            b.next_best = r.next_best.clone();
            b.next_steps = r.next_steps.clone();
        }
        for &m in &r.added {
            if let Some(gn) = mod_group_name(m, meta.slot_id) {
                add_weighted_key(&mut b.fam_weights, gn, r.prob);
            }
        }
    }

    buckets.sort_by(|a, b| {
        let eva = if a.prob > 0.0 { a.ev_wsum / a.prob } else { 0.0 };
        let evb = if b.prob > 0.0 { b.ev_wsum / b.prob } else { 0.0 };
        evb.total_cmp(&eva)
    });

    // Cap at 5 crisp buckets by folding lowest-EV tail buckets together without losing prob/EV mass.
    while buckets.len() > 5 {
        let tail = buckets.pop().unwrap();
        if let Some(last) = buckets.last_mut() {
            last.prob += tail.prob;
            last.ev_wsum += tail.ev_wsum;
            last.es_wsum += tail.es_wsum;
            last.member_count += tail.member_count;
            last.is_dead = last.is_dead && tail.is_dead;
            if last.dead_side != tail.dead_side {
                last.dead_side = None;
            }
            last.single_label = None;
            last.single_added = None;
            if !last.same_removed || !tail.same_removed || last.single_removed != tail.single_removed
            {
                last.same_removed = false;
                last.single_removed = None;
            }
            for (gn, w) in tail.fam_weights {
                add_weighted_key(&mut last.fam_weights, gn, w);
            }
        }
    }

    let is_reroll = matches!(
        act.kind,
        ACT_WHITTLE_G
            | ACT_WHITTLE_P
            | ACT_ERASURE_P
            | ACT_ERASURE_S
            | ACT_WHITTLE_ERASURE_P
            | ACT_WHITTLE_ERASURE_S
            | ACT_CHAOS_1C
    );

    buckets
        .into_iter()
        .filter(|b| b.prob > 1e-6)
        .map(|mut b| {
            let ev_avg = b.ev_wsum / b.prob;
            let es_avg = (b.es_wsum / b.prob).round() as i32;
            let label = b.single_label.unwrap_or_else(|| {
                let rem_prefix = b.same_removed.then_some(b.single_removed).flatten().map(
                    |tok| format!("Rerolls {} -> ", describe_mod_token(tok, meta.slot_id)),
                );
                if b.is_dead {
                    let junk_noun = match b.dead_side {
                        Some(0) => "Miss / Junk Prefix",
                        Some(1) => "Miss / Junk Suffix",
                        _ => "Miss / Junk",
                    };
                    return match rem_prefix {
                        Some(rp) => format!("{rp}{junk_noun}"),
                        None => junk_noun.to_string(),
                    };
                }
                b.fam_weights.sort_by(|x, y| y.1.total_cmp(&x.1));
                let top_fams: Vec<&str> = b
                    .fam_weights
                    .iter()
                    .filter(|(_, w)| *w >= b.prob * 0.12)
                    .take(3)
                    .map(|(nm, _)| *nm)
                    .collect();
                match (rem_prefix, b.is_hit, top_fams.is_empty()) {
                    (Some(rp), false, true) => format!("{rp}low-tier brick"),
                    (Some(rp), true, true) => format!("{rp}off-stat roll"),
                    (Some(rp), false, false) => format!("{rp}{} (low tier)", top_fams.join(" / ")),
                    (Some(rp), true, false) => format!("{rp}{}", top_fams.join(" / ")),
                    (None, false, true) if is_reroll => "Hits low-tier brick reroll".into(),
                    (None, false, true) => "Hits low-tier / off-stat".into(),
                    (None, false, false) => format!("Hits low-tier ({})", top_fams.join(" / ")),
                    (None, true, true) if is_reroll => "Rerolls into off-stat mod".into(),
                    (None, true, true) => "Hits off-stat mod".into(),
                    (None, true, false) if is_reroll => {
                        format!("Rerolls into {}", top_fams.join(" / "))
                    }
                    (None, true, false) => format!("Hits {}", top_fams.join(" / ")),
                }
            });
            ActionOutcome {
                prob: (b.prob * 10000.0).round() * 0.0001,
                label,
                es_proj: es_avg,
                ev_from_here_d: (ev_avg * 100.0).round() * 0.01,
                next_best: b.next_best,
                next_steps: b.next_steps,
                removed_mod: b.same_removed.then_some(b.single_removed).flatten(),
                added_mod: b.single_added,
            }
        })
        .collect()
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

/// Full deterministic "Stockfish" legal-moves audit for a PoE2 1.0 item (`pcb legal-moves`).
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
    pub sell_as_is_ev_d: f64,
    #[serde(default)]
    pub comp_confidence: crate::gbdt::CompConfidence,
    #[serde(default)]
    pub local_k_comps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knn_median_div: Option<f64>,
    pub legal_moves: Vec<LegalMoveInfo>,
    pub illegal_reasons: Vec<IllegalMoveReason>,
}

/// Deterministically enumerate EVERY legal crafting move (with Omen, exact `poe2db_1_0.json`
/// outcome summary, live step cost, and 1-step EV / net gain) AND explain every blocked move
/// category for an item.
pub fn compute_legal_moves(
    parsed: &crate::parser::ParsedItem,
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
) -> LegalMovesReport {
    let cpd = pr.effective_cpd();
    let (p_cnt, s_cnt) = st.count_ps();
    let (max_p, max_s) = meta.max_ps();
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
    let finishing_cost = compute_finishing_cost(meta, pr);
    let (_, sell_ev) = eval_terminal_net(st, meta, bank, pr);

    let mut acts = Vec::with_capacity(64);
    legal_actions_with_pools(st, meta, pr, Some(pools), &mut acts);

    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(64);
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

        let ev_1step_d = if act.kind == ACT_STOP {
            sell_ev
        } else if act.kind == ACT_UNVEIL_ECHO {
            let no_echo_act = Action {
                kind: ACT_UNVEIL_NO_ECHO,
                grade_perfect: false,
                target_idx: -1,
                cost_d: 0.0,
            };
            transitions(st, &no_echo_act, meta, pools, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                sell_ev
            } else {
                let vals: Vec<(f64, f64)> = trans
                    .iter()
                    .map(|&(prob, ns)| (prob, eval_terminal_net(&ns, meta, bank, pr).1))
                    .collect();
                let ev_no_echo: f64 = vals.iter().map(|&(p, v)| p * v).sum();
                let sum_ev: f64 = vals.iter().map(|&(p, v)| p * v.max(ev_no_echo)).sum();
                (sum_ev * 100.0).round() * 0.01
            }
        } else {
            transitions(st, act, meta, pools, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                sell_ev
            } else {
                let sum_ev: f64 = trans
                    .iter()
                    .map(|&(prob, ns)| prob * eval_terminal_net(&ns, meta, bank, pr).1)
                    .sum();
                (sum_ev * 100.0).round() * 0.01
            }
        };
        let net_gain_d = if act.kind == ACT_STOP {
            0.0
        } else {
            ((ev_1step_d - act.cost_d - sell_ev) * 100.0).round() * 0.01
        };

        legal_moves.push(LegalMoveInfo {
            kind,
            name: desc.label,
            omen: desc.omen,
            outcome_summary: desc.outcome_summary,
            step_cost_d,
            step_cost_c,
            ev_1step_d,
            net_gain_d,
        });
    }

    legal_moves.sort_by(|a, b| {
        b.net_gain_d
            .partial_cmp(&a.net_gain_d)
            .unwrap_or(Ordering::Equal)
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
            "Exalts / Perfect Essences / Forgemarks / Desecration / Bloodvial / Void Flux",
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
            .filter(|&i| {
                (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0
            })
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
                    "Requires >= 4 fracturable modifiers (Desecrated/Veiled mods cannot be fractured; item has {fracturable_cnt})"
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
            if pools.caps.bloodmark_count == 0 {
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

    let feat_vec = crate::state::build_feature_vec(st, meta);
    let comp_density = bank
        .map(|b| b.local_comp_density(meta.slot_id as usize, &feat_vec))
        .unwrap_or_default();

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
        sell_as_is_ev_d: sell_ev,
        comp_confidence: comp_density.confidence,
        local_k_comps: comp_density.local_k_comps,
        knn_median_div: comp_density.knn_median_div,
        legal_moves,
        illegal_reasons,
    }
}

