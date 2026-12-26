//! Shared stochastic outcome-branch summaries for crafting advice (CLI, JSON, GPUI, HUD).

use poe2_craft_solver::RankedMove;
use serde::{Deserialize, Serialize};

/// Single human-readable outcome branch for a crafting move (e.g. each 50/50 Annul result
/// or each grouped Exalt/Chaos/Desecrate outcome bucket).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutcomeBranch {
    /// Branch probability in `0.0..=1.0`.
    pub prob: f64,
    /// Human-readable description of what happened in this branch (e.g. `"Removes 22% Cast Speed"`).
    pub outcome: String,
    /// Expected value in Divines of this branch after optimal continuation.
    pub ev_d: f64,
    /// Concise 1-to-2 step optimal continuation for THIS branch.
    #[serde(default)]
    pub next_steps: Vec<String>,
    /// Whether this branch's post-continuation EV meets or beats baseline `sell_as_is_d`.
    pub is_hit: bool,
}

/// Complete branch breakdown + top-line plan/hit/miss strings for a [`RankedMove`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoveOutcomeSummary {
    pub plan_steps: Vec<String>,
    pub branches: Vec<OutcomeBranch>,
    pub hit_summary: String,
    pub miss_summary: String,
}

fn fmt_val(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd > 0.0 { cpd } else { 22.5 };
    if div.abs() < 0.85 {
        let c = div * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else {
        format!("{div:.2}d")
    }
}

/// Convert a solver [`RankedMove`]'s `outcomes` into sorted [`OutcomeBranch`] rows.
pub fn build_outcome_branches(mv: &RankedMove, sell_as_is_d: f64) -> Vec<OutcomeBranch> {
    if mv.kind == "STOP" || mv.outcomes.is_empty() {
        return Vec::new();
    }
    let mut sorted = mv.outcomes.clone();
    sorted.sort_by(|a, b| b.ev_from_here_d.total_cmp(&a.ev_from_here_d));

    sorted
        .into_iter()
        .map(|o| {
            let next_steps = if !o.next_steps.is_empty() {
                o.next_steps
            } else if !o.next_best.is_empty() && !o.next_best.eq_ignore_ascii_case("STOP") {
                vec![o.next_best]
            } else {
                vec!["Sell As-Is".to_string()]
            };
            let outcome = if o.label.is_empty() {
                "Outcome".to_string()
            } else {
                o.label
            };
            OutcomeBranch {
                prob: o.prob,
                outcome,
                ev_d: o.ev_from_here_d,
                next_steps,
                is_hit: o.ev_from_here_d >= sell_as_is_d - 0.05,
            }
        })
        .collect()
}

/// Build structured [`OutcomeBranch`] rows alongside concise `plan_steps`, `hit_summary`,
/// and `miss_summary` strings for `pcb advise` and the GPUI Crafting Bench advisor.
pub fn summarize_move_outcomes(
    mv: &RankedMove,
    sell_as_is_d: f64,
    cpd: f64,
    sockets: u8,
) -> MoveOutcomeSummary {
    summarize_move_outcomes_for_slot(mv, sell_as_is_d, cpd, sockets, "")
}

/// True when `slot_key` supports Quality + Rune Sockets (false for Jewellery, Quiver, Jewels, Flasks, Charms).
fn slot_supports_quality_and_iron_runes(slot_key: &str) -> bool {
    let low = slot_key.trim().to_ascii_lowercase();
    if low.contains("flask") || low.contains("charm") {
        return false;
    }
    let sid = poe2_craft_solver::slot_key_to_id(slot_key);
    !matches!(
        sid,
        poe2_craft_solver::state::SLOT_RING
            | poe2_craft_solver::state::SLOT_AMULET
            | poe2_craft_solver::state::SLOT_BELT
            | poe2_craft_solver::state::SLOT_QUIVER
            | poe2_craft_solver::state::SLOT_JEWEL
    )
}

/// Slot-aware variant of [`summarize_move_outcomes`] that labels weapon projections in `DPS`
/// instead of `ES` (e.g. `(~539 DPS)` on Crossbows / Two-Hand Swords / Bows).
pub fn summarize_move_outcomes_for_slot(
    mv: &RankedMove,
    sell_as_is_d: f64,
    cpd: f64,
    sockets: u8,
    slot_key: &str,
) -> MoveOutcomeSummary {
    let metric_unit = if poe2_craft_solver::is_attack_weapon_slot(
        poe2_craft_solver::slot_key_to_id(slot_key),
    ) {
        "DPS"
    } else {
        "ES"
    };
    let mut plan_steps = vec![if mv.target_mod_text.is_empty() {
        format!("{} [{}]", mv.short_name, mv.badge)
    } else {
        format!("{} -> {}", mv.short_name, mv.target_mod_text)
    }];

    if mv.kind == "STOP" || mv.outcomes.is_empty() {
        return MoveOutcomeSummary {
            plan_steps,
            branches: Vec::new(),
            hit_summary: String::new(),
            miss_summary: String::new(),
        };
    }

    let mut sorted = mv.outcomes.clone();
    sorted.sort_by(|a, b| b.ev_from_here_d.total_cmp(&a.ev_from_here_d));
    let branches = build_outcome_branches(mv, sell_as_is_d);

    // Closed-form Double-Fracture Essence-Desecration Cycle ("Free Omen of Light" Loop):
    // clearly separate Keep-List hits (per-cycle hit chance + avg Keep EV) from the 0%-brick Repeat branch.
    if matches!(
        mv.kind.as_str(),
        "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S"
    ) {
        let mut keep_p = 0.0f64;
        let mut keep_ev_sum = 0.0f64;
        let mut keep_es_max = 0i32;
        let mut miss_p = 0.0f64;
        let mut miss_ev = mv.ev_d;
        let mut miss_next = String::new();
        for o in &sorted {
            if o.label.starts_with("Miss") {
                miss_p += o.prob;
                miss_ev = o.ev_from_here_d;
                if miss_next.is_empty() {
                    miss_next = o
                        .next_steps
                        .first()
                        .cloned()
                        .unwrap_or_else(|| o.next_best.clone());
                }
            } else {
                keep_p += o.prob;
                keep_ev_sum += o.prob * o.ev_from_here_d;
                keep_es_max = keep_es_max.max(o.es_proj);
            }
        }
        let avg_keep = if keep_p > 0.0 {
            keep_ev_sum / keep_p
        } else {
            mv.ev_d
        };
        let es_part = if keep_es_max > 0 {
            format!(" (~{keep_es_max} {metric_unit})")
        } else {
            String::new()
        };
        let spend_part = mv
            .exp_total_spend_d
            .map(|s| format!(", ~{} avg spend", fmt_val(s, cpd)))
            .unwrap_or_default();
        let hit_summary = format!(
            "{:.0}%/cycle -> Keep EV {}{}{} | next: Sell As-Is",
            (keep_p * 100.0).clamp(1.0, 100.0),
            fmt_val(avg_keep, cpd),
            es_part,
            spend_part
        );
        let miss_summary = if miss_p > 0.005 {
            format!(
                "{:.0}% miss -> {} (EV {} loop, 0% brick)",
                (miss_p * 100.0).min(100.0),
                if miss_next.is_empty() {
                    "Repeat Cycle"
                } else {
                    &miss_next
                },
                fmt_val(miss_ev, cpd)
            )
        } else {
            "0% brick loop (see OUTCOMES)".to_string()
        };
        if plan_steps.len() < 3 {
            plan_steps.push("Repeat on miss until Keep-List -> Sell As-Is".to_string());
        }
        return MoveOutcomeSummary {
            plan_steps,
            branches,
            hit_summary,
            miss_summary,
        };
    }

    let best = &sorted[0];
    if !best.next_steps.is_empty() {
        for step in &best.next_steps {
            if !step.is_empty()
                && !step.eq_ignore_ascii_case("STOP")
                && !step.eq_ignore_ascii_case("Sell As-Is")
            {
                plan_steps.push(step.clone());
            }
        }
    } else if !best.next_best.is_empty() && !best.next_best.eq_ignore_ascii_case("STOP") {
        plan_steps.push(best.next_best.clone());
    } else if !mv.next_step_short.is_empty() {
        plan_steps.push(mv.next_step_short.clone());
    }
    if plan_steps.len() < 3 {
        if slot_supports_quality_and_iron_runes(slot_key) {
            plan_steps.push(format!(
                "STOP & LIST (Q20 + {}× Greater Iron)",
                sockets.max(1)
            ));
        } else {
            plan_steps.push("STOP & LIST".to_string());
        }
    }

    // Single deterministic outcome branch (e.g. Veil placement, Omen of Light, 1-target Essence).
    if branches.len() == 1 {
        let b = &branches[0];
        let next_lbl = if b.next_steps.is_empty() {
            "STOP".to_string()
        } else {
            b.next_steps.join(" -> ")
        };
        let es_part = if sorted[0].es_proj > 0 {
            format!(" (~{} {metric_unit})", sorted[0].es_proj)
        } else {
            String::new()
        };
        let hit_summary = format!(
            "{:.0}% -> EV {}{} | next: {}",
            (b.prob * 100.0).min(100.0),
            fmt_val(b.ev_d, cpd),
            es_part,
            next_lbl
        );
        let miss_summary = "Deterministic / zero-brick step".to_string();
        return MoveOutcomeSummary {
            plan_steps,
            branches,
            hit_summary,
            miss_summary,
        };
    }

    // Multi-branch stochastic step: partition around break-even gross EV (`sell_as_is_d + cost_d`)
    // so recovery/lower branches are NEVER falsely collapsed into "Deterministic / zero-brick step"!
    let break_even_gross = sell_as_is_d + mv.cost_d;
    let mut hit_p = 0.0f64;
    let mut hit_ev_sum = 0.0f64;
    let mut hit_es_max = 0i32;
    let mut hit_next = String::new();

    let mut miss_p = 0.0f64;
    let mut miss_ev_sum = 0.0f64;
    let mut miss_next = String::new();

    for (o, b) in sorted.iter().zip(branches.iter()) {
        let next_str = if b.next_steps.is_empty() {
            "Sell As-Is".to_string()
        } else {
            b.next_steps.join(" -> ")
        };
        if o.ev_from_here_d >= break_even_gross - 0.05 {
            hit_p += o.prob;
            hit_ev_sum += o.prob * o.ev_from_here_d;
            hit_es_max = hit_es_max.max(o.es_proj);
            if hit_next.is_empty() {
                hit_next = next_str;
            }
        } else {
            miss_p += o.prob;
            miss_ev_sum += o.prob * o.ev_from_here_d;
            if miss_next.is_empty() {
                miss_next = next_str;
            }
        }
    }

    // If every branch beats break-even gross EV (0% brick, all random branches profitable),
    // report the multi-branch win range transparently — NEVER "Deterministic / zero-brick step"!
    if miss_p <= 0.005 {
        let max_ev = branches.first().map_or(0.0, |b| b.ev_d);
        let min_ev = branches.last().map_or(max_ev, |b| b.ev_d);
        let hit_summary = format!(
            "100% win across {} random branches (EV {}..{})",
            branches.len(),
            fmt_val(min_ev, cpd),
            fmt_val(max_ev, cpd)
        );
        let miss_summary = format!(
            "0% brick across {} random outcomes (see OUTCOMES)",
            branches.len()
        );
        return MoveOutcomeSummary {
            plan_steps,
            branches,
            hit_summary,
            miss_summary,
        };
    }

    // If NO branch beat break-even (e.g. negative-EV alternative), show top branch vs rest.
    if hit_p <= 0.005 {
        let top = &sorted[0];
        let top_b = &branches[0];
        hit_p = top.prob;
        hit_ev_sum = top.prob * top.ev_from_here_d;
        hit_es_max = top.es_proj;
        hit_next = top_b.next_steps.join(" -> ");
        miss_p = 0.0;
        miss_ev_sum = 0.0;
        miss_next.clear();
        for (o, b) in sorted.iter().zip(branches.iter()).skip(1) {
            miss_p += o.prob;
            miss_ev_sum += o.prob * o.ev_from_here_d;
            if miss_next.is_empty() {
                miss_next = b.next_steps.join(" -> ");
            }
        }
    }

    let hit_summary = if hit_p > 0.0 {
        let avg_hit = hit_ev_sum / hit_p;
        let es_part = if hit_es_max > 0 {
            format!(" (~{hit_es_max} {metric_unit})")
        } else {
            String::new()
        };
        format!(
            "{:.0}% -> EV {}{} | next: {}",
            (hit_p * 100.0).min(100.0),
            fmt_val(avg_hit, cpd),
            es_part,
            if hit_next.is_empty() { "STOP" } else { &hit_next }
        )
    } else {
        String::new()
    };

    let miss_summary = if miss_p > 0.005 {
        let avg_miss = miss_ev_sum / miss_p;
        format!(
            "{:.0}% -> EV {} | next: {}",
            (miss_p * 100.0).min(100.0),
            fmt_val(avg_miss, cpd),
            if miss_next.is_empty() { "STOP" } else { &miss_next }
        )
    } else {
        format!(
            "0% brick across {} random outcomes (see OUTCOMES)",
            branches.len()
        )
    };

    MoveOutcomeSummary {
        plan_steps,
        branches,
        hit_summary,
        miss_summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::{ActionOutcome, RankedMove};

    #[test]
    fn test_multi_branch_all_profitable_never_says_deterministic() {
        let mv = RankedMove {
            action: "Omen of Dextral Annulment + Orb of Annulment".into(),
            kind: "ANNUL_S".into(),
            short_name: "Dextral Annul".into(),
            badge: "SUFFIX".into(),
            cost_d: 2.0,
            ev_d: 20.5,
            floor_ev_d: None,
            gain_d: 4.5,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "RAND_S".into(),
            target_mod_text: "1 random Suffix".into(),
            target_mode: "random".into(),
            next_step_short: "Greater Exalt".into(),
            outcomes: vec![
                ActionOutcome {
                    prob: 0.5,
                    label: "Removes 22% Cast Speed".into(),
                    es_proj: 414,
                    ev_from_here_d: 24.0,
                    next_best: "Greater Exalt".into(),
                    next_steps: vec!["Greater Exalt".into(), "Void Flux".into()],
                    removed_mod: None,
                    added_mod: None,
                },
                ActionOutcome {
                    prob: 0.5,
                    label: "Removes 27% ES Recharge".into(),
                    es_proj: 414,
                    ev_from_here_d: 21.0,
                    next_best: "Dextral Crystallisation + Essence of Hysteria".into(),
                    next_steps: vec![
                        "Dextral Crystallisation + Essence of Hysteria".into(),
                        "Greater Exalt".into(),
                    ],
                    removed_mod: None,
                    added_mod: None,
                },
            ],
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let summary = summarize_move_outcomes(&mv, 16.0, 22.5, 1);
        assert_eq!(summary.branches.len(), 2);
        assert!(summary.branches.iter().all(|b| b.is_hit));
        assert!(
            !summary.miss_summary.contains("Deterministic"),
            "Even when 100% of random branches beat break-even, miss_summary must NEVER say Deterministic, got: {}",
            summary.miss_summary
        );
    }

    #[test]
    fn test_jewellery_quiver_jewel_never_recommend_q20_or_greater_iron() {
        let mv = RankedMove {
            action: "Greater Exalted Orb".into(),
            kind: "EXALT_S".into(),
            short_name: "Greater Exalt".into(),
            badge: "SUFFIX".into(),
            cost_d: 0.05,
            ev_d: 4.5,
            floor_ev_d: None,
            gain_d: 0.8,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "OPEN_S".into(),
            target_mod_text: "Open Suffix".into(),
            target_mode: "open".into(),
            next_step_short: String::new(),
            outcomes: vec![ActionOutcome {
                prob: 1.0,
                label: "Rolls Suffix".into(),
                es_proj: 0,
                ev_from_here_d: 4.55,
                next_best: "STOP".into(),
                next_steps: vec!["Sell As-Is".into()],
                removed_mod: None,
                added_mod: None,
            }],
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };

        for slot in [
            "Belt",
            "Ring",
            "Amulet",
            "Quiver",
            "Sapphire Jewel",
            "Ruby Jewel",
            "Emerald Jewel",
            "Jewel",
            "Flask",
            "Charm",
        ] {
            let summary = summarize_move_outcomes_for_slot(&mv, 3.7, 22.5, 0, slot);
            let joined = summary.plan_steps.join(" -> ");
            assert!(
                !joined.contains("Greater Iron") && !joined.contains("Q20"),
                "Slot '{slot}' plan steps MUST NEVER mention Q20 or Greater Iron, got: {joined}"
            );
            assert!(
                summary.plan_steps.iter().any(|s| s == "STOP & LIST"),
                "Slot '{slot}' should end with plain 'STOP & LIST', got: {:?}",
                summary.plan_steps
            );
        }

        for slot in ["Boots (INT)", "Focus"] {
            let summary = summarize_move_outcomes_for_slot(&mv, 3.7, 22.5, 2, slot);
            let joined = summary.plan_steps.join(" -> ");
            assert!(
                joined.contains("Q20") && joined.contains("Greater Iron"),
                "Slot '{slot}' plan steps MUST still include Q20 + Greater Iron, got: {joined}"
            );
        }
    }
}
