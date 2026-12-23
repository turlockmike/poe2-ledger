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
    use crate::live_surface::{
        LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, LiveSurfaceValuator, SurfaceListing,
    };
    use poe2_craft_solver::{ActionOutcome, CraftSolverEngine, Poe2Db, RankedMove, SolverPrices};

    const WOE_CHANT: &str = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Woe Chant\n",
        "Sacred Focus\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 414 (augmented)\n",
        "--------\n",
        "Requires: Level 75, 107 Int\n",
        "--------\n",
        "Sockets: S\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
        "--------\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }\n",
        "99(92-100)% increased Energy Shield\n",
        "{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }\n",
        "+78(74-80) to maximum Energy Shield\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Minion, Gem }\n",
        "+1 to Level of all Minion Skills\n",
        "{ Fractured Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }\n",
        "+33(31-33) to Intelligence\n",
        "{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }\n",
        "27(24-27)% increased Energy Shield Recharge Rate\n",
        "{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }\n",
        "22(22-24)% increased Cast Speed\n",
        "--------\n",
        "Fractured Item\n",
    );

    const WOE_CHANT_BRANCH_A: &str = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Woe Chant\n",
        "Sacred Focus\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 414 (augmented)\n",
        "--------\n",
        "Requires: Level 75, 107 Int\n",
        "--------\n",
        "Sockets: S\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
        "--------\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }\n",
        "99(92-100)% increased Energy Shield\n",
        "{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }\n",
        "+78(74-80) to maximum Energy Shield\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Minion, Gem }\n",
        "+1 to Level of all Minion Skills\n",
        "{ Fractured Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }\n",
        "+33(31-33) to Intelligence\n",
        "{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }\n",
        "27(24-27)% increased Energy Shield Recharge Rate\n",
        "--------\n",
        "Fractured Item\n",
    );

    const BLOOD_ANTHEM: &str = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Blood Anthem\n",
        "Sacred Focus\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 392 (augmented)\n",
        "--------\n",
        "Requires: Level 75, 74 (augmented) Int\n",
        "--------\n",
        "Sockets: S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
        "--------\n",
        "{ Prefix Modifier \"Indomitable\" (Tier: 2) — Energy Shield }\n",
        "90(80-91)% increased Energy Shield\n",
        "{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }\n",
        "+76(74-80) to maximum Energy Shield\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Minion, Gem }\n",
        "+1 to Level of all Minion Skills\n",
        "{ Suffix Modifier \"of the Thunderhead\" (Tier: 5) — Elemental, Lightning, Resistance }\n",
        "+23(21-25)% to Lightning Resistance\n",
        "{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }\n",
        "24(24-27)% increased Energy Shield Recharge Rate\n",
        "{ Suffix Modifier \"of the Skilled\" (Tier: 2) }\n",
        "30% reduced Attribute Requirements\n",
    );

    fn synthetic_focus_poe2db() -> Poe2Db {
        let json = r#"{
          "Focus": {
            "prefix": [
              {
                "family": "DefencesPercent",
                "tags": ["defences", "energy_shield"],
                "tiers": [
                  {"ilvl": 72, "weight": 1000, "str": "(92-100)% increased Energy Shield"},
                  {"ilvl": 60, "weight": 1000, "str": "(80-91)% increased Energy Shield"}
                ]
              },
              {
                "family": "BaseLocalDefences",
                "tags": ["defences", "energy_shield"],
                "tiers": [
                  {"ilvl": 74, "weight": 1000, "str": "+(81-88) to maximum Energy Shield"},
                  {"ilvl": 62, "weight": 1000, "str": "+(74-80) to maximum Energy Shield"}
                ]
              }
            ],
            "suffix": [
              {
                "family": "FireResistance",
                "tags": ["elemental", "fire", "resistance"],
                "tiers": [
                  {"ilvl": 74, "weight": 1200, "str": "+(41-45)% to Fire Resistance"},
                  {"ilvl": 62, "weight": 1200, "str": "+(36-40)% to Fire Resistance"},
                  {"ilvl": 48, "weight": 1200, "str": "+(31-35)% to Fire Resistance"},
                  {"ilvl": 35, "weight": 1200, "str": "+(26-30)% to Fire Resistance"},
                  {"ilvl": 22, "weight": 3500, "str": "+(21-25)% to Fire Resistance"},
                  {"ilvl": 10, "weight": 3500, "str": "+(12-16)% to Fire Resistance"}
                ]
              },
              {
                "family": "ColdResistance",
                "tags": ["elemental", "cold", "resistance"],
                "tiers": [
                  {"ilvl": 74, "weight": 1200, "str": "+(41-45)% to Cold Resistance"},
                  {"ilvl": 62, "weight": 1200, "str": "+(36-40)% to Cold Resistance"},
                  {"ilvl": 48, "weight": 1200, "str": "+(31-35)% to Cold Resistance"},
                  {"ilvl": 12, "weight": 3500, "str": "+(12-16)% to Cold Resistance"}
                ]
              },
              {
                "family": "LightningResistance",
                "tags": ["elemental", "lightning", "resistance"],
                "tiers": [
                  {"ilvl": 74, "weight": 1200, "str": "+(41-45)% to Lightning Resistance"},
                  {"ilvl": 62, "weight": 1200, "str": "+(36-40)% to Lightning Resistance"},
                  {"ilvl": 22, "weight": 3500, "str": "+(21-25)% to Lightning Resistance"},
                  {"ilvl": 10, "weight": 3500, "str": "+(12-16)% to Lightning Resistance"}
                ]
              },
              {
                "family": "ChaosResistance",
                "tags": ["chaos", "resistance"],
                "tiers": [
                  {"ilvl": 75, "weight": 600, "str": "+(23-25)% to Chaos Resistance"},
                  {"ilvl": 60, "weight": 600, "str": "+(19-22)% to Chaos Resistance"}
                ]
              },
              {
                "family": "Intelligence",
                "tags": ["attribute"],
                "tiers": [
                  {"ilvl": 74, "weight": 1000, "str": "+(31-33) to Intelligence"},
                  {"ilvl": 58, "weight": 1000, "str": "+(26-30) to Intelligence"},
                  {"ilvl": 15, "weight": 3500, "str": "+(9-12) to Intelligence"}
                ]
              },
              {
                "family": "EnergyShieldRechargeRate",
                "tags": ["defences", "energy_shield"],
                "tiers": [
                  {"ilvl": 72, "weight": 900, "str": "(24-27)% increased Energy Shield Recharge Rate"},
                  {"ilvl": 55, "weight": 900, "str": "(20-23)% increased Energy Shield Recharge Rate"}
                ]
              },
              {
                "family": "CastSpeed",
                "tags": ["caster", "speed"],
                "tiers": [
                  {"ilvl": 74, "weight": 800, "str": "(25-28)% increased Cast Speed"},
                  {"ilvl": 58, "weight": 800, "str": "(22-24)% increased Cast Speed"}
                ]
              },
              {
                "family": "SpellCriticalChance",
                "tags": ["caster", "critical"],
                "tiers": [
                  {"ilvl": 72, "weight": 700, "str": "(45-55)% increased Critical Hit Chance for Spells"},
                  {"ilvl": 42, "weight": 700, "str": "(25-34)% increased Critical Hit Chance for Spells"}
                ]
              },
              {
                "family": "LifeRegeneration",
                "tags": ["life"],
                "tiers": [
                  {"ilvl": 40, "weight": 600, "str": "20 Life Regeneration per second"},
                  {"ilvl": 16, "weight": 4000, "str": "10 Life Regeneration per second"},
                  {"ilvl": 1, "weight": 4000, "str": "5 Life Regeneration per second"}
                ]
              },
              {
                "family": "StunThreshold",
                "tags": [],
                "tiers": [
                  {"ilvl": 40, "weight": 600, "str": "+80 to Stun Threshold"},
                  {"ilvl": 20, "weight": 4000, "str": "+40 to Stun Threshold"},
                  {"ilvl": 1, "weight": 4000, "str": "+20 to Stun Threshold"}
                ]
              },
              {
                "family": "ReducedAttributeRequirements",
                "tags": [],
                "tiers": [
                  {"ilvl": 36, "weight": 500, "str": "30% reduced Attribute Requirements"}
                ]
              }
            ],
            "perfect_essence": [
              {
                "gen": "Suffix",
                "ilvl": 65,
                "name": "Essence of Hysteria",
                "family": "EnergyShieldRechargeRate",
                "is_alloy": false,
                "tags": ["defences", "energy_shield"],
                "str": "(24-27)% increased Energy Shield Recharge Rate"
              }
            ]
          }
        }"#;
        Poe2Db::load_from_str(json).expect("valid synthetic Focus poe2db")
    }

    fn make_focus_listing(
        id: &str,
        proj_es: f64,
        minion_skills: u8,
        eff_res_score: f64,
        es_recharge: f64,
        int_attr: f64,
        price_div: f64,
    ) -> SurfaceListing {
        SurfaceListing {
            id: id.into(),
            name: format!("Focus {id}"),
            base_type: "Sacred Focus".into(),
            ilvl: 81,
            sockets: 1,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: proj_es,
            proj_es,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr,
            rarity: 0.0,
            minion_skills,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score,
            fractured: false,
            crafted: false,
            desecrated: true,
            corrupted: false,
            price_amount: price_div,
            price_currency: "divine".into(),
            price_div,
            price_label: format!("{price_div:.0}d"),
            indexed_utc: String::new(),
            key_stats: format!("{proj_es:.0} ES · +{minion_skills} Minion"),
            source_query: "test_focus".into(),
            ..Default::default()
        }
    }

    fn synthetic_focus_surface() -> LiveSlotSurface {
        // Monotonic Focus market surface across 385..420 ES +1 Minion Foci by suffix score
        let mut listings = Vec::new();
        let grid: &[(f64, f64, f64)] = &[
            (390.0, 40.0, 7.0),
            (390.0, 55.0, 9.5),
            (390.0, 70.0, 12.0),
            (390.0, 88.0, 17.5),
            (390.0, 105.0, 26.0),
            (390.0, 125.0, 34.0),
            (414.0, 40.0, 10.0),
            (414.0, 55.0, 13.0),
            (414.0, 68.0, 16.5),
            (414.0, 85.0, 22.0),
            (414.0, 105.0, 30.0),
            (414.0, 125.0, 38.0),
        ];
        for (i, &(es, score, price)) in grid.iter().enumerate() {
            // Add 4 listings per grid point so local quantile strata are well-populated
            for rep in 0..4 {
                listings.push(make_focus_listing(
                    &format!("f_{i}_{rep}"),
                    es + (rep as f64) * 0.5,
                    1,
                    score,
                    25.0,
                    30.0,
                    price + (rep as f64) * 0.1,
                ));
            }
        }
        LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Test League".into(),
            slot_key: "Focus".into(),
            slot_id: poe2_craft_solver::state::SLOT_FOCUS,
            fetched_at_utc: "2026-12-19T00:00:00Z".into(),
            fetched_at_epoch_s: 1_700_000_000,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings,
            clean_base_floor_by_base: Default::default(),
            ..Default::default()
        }
    }

    fn focus_test_prices() -> SolverPrices {
        SolverPrices::test_fixture()
            .with_price("Essence of Hysteria", 18.0)
            .with_price("Omen of Dextral Annulment", 80.0)
            .with_price("Omen of Dextral Crystallisation", 8.0)
            .with_price("Greater Exalted Orb", 0.9)
            .with_price("Void Flux", 2.8)
            .with_price("Incurable Hide", 6.6)
    }

    #[test]
    fn test_woe_chant_dextral_annul_50_50_branches_and_recovery() {
        let pdb = synthetic_focus_poe2db();
        let prices = focus_test_prices();
        let mut engine = CraftSolverEngine::from_parts(None, pdb, prices.clone());
        let valuator = LiveSurfaceValuator::from_surface(synthetic_focus_surface());

        let report = engine
            .solve_item_with_valuator(WOE_CHANT, 3, &valuator)
            .expect("Woe Chant solve should succeed");

        let annul_mv = report
            .ranked_lines
            .iter()
            .find(|m| m.kind == "ANNUL_S")
            .expect("Dextral Annul (ANNUL_S) must be evaluated on Woe Chant");

        let summary = summarize_move_outcomes(annul_mv, report.current_value_d, prices.cpd, 1);

        // 1) Must expose BOTH 50/50 branches explicitly
        assert_eq!(
            summary.branches.len(),
            2,
            "Dextral Annul on 2 unfractured suffixes must produce 2 exact branches, got: {:?}",
            summary.branches
        );

        // 2) One branch names Cast Speed removal with Greater Exalt next step
        let cast_branch = summary
            .branches
            .iter()
            .find(|b| {
                b.outcome.contains("Removes")
                    && b.outcome.contains("22%")
                    && b.outcome.contains("Cast Speed")
            })
            .unwrap_or_else(|| {
                panic!(
                    "Expected branch naming 22% Cast Speed removal, got: {:?}",
                    summary.branches
                )
            });
        assert!(
            cast_branch
                .next_steps
                .iter()
                .any(|s| s.contains("Greater Exalt") || s.contains("Perfect Exalt")),
            "Cast Speed removal branch should continue with Exalt, got: {:?}",
            cast_branch.next_steps
        );

        // 3) One branch names ES Recharge removal with Dextral Crystallisation + Essence of Hysteria
        let recharge_branch = summary
            .branches
            .iter()
            .find(|b| {
                b.outcome.contains("Removes")
                    && b.outcome.contains("27%")
                    && b.outcome.contains("ES Recharge")
            })
            .unwrap_or_else(|| {
                panic!(
                    "Expected branch naming 27% ES Recharge removal, got: {:?}",
                    summary.branches
                )
            });
        assert!(
            recharge_branch
                .next_steps
                .iter()
                .any(|s| s.contains("Dextral Crystallisation") && s.contains("Essence of Hysteria")),
            "ES Recharge removal branch should recover via Dextral Crystallisation + Essence of Hysteria, got: {:?}",
            recharge_branch.next_steps
        );

        // 4) miss_summary MUST NEVER falsely say "Deterministic / zero-brick step" for 50/50 annul!
        assert!(
            !summary.miss_summary.contains("Deterministic"),
            "50/50 random Dextral Annul must NOT claim Deterministic, got: {:?}",
            summary.miss_summary
        );

        // 5) Probabilities sum to ~1.0 and weighted sum(prob * ev_d) matches ev_d + cost_d closely
        let prob_sum: f64 = summary.branches.iter().map(|b| b.prob).sum();
        assert!(
            (prob_sum - 1.0).abs() < 0.02,
            "Branch probabilities must sum to ~1.0, got {prob_sum}"
        );
        let weighted_ev: f64 = summary.branches.iter().map(|b| b.prob * b.ev_d).sum();
        let expected_gross = annul_mv.ev_d + annul_mv.cost_d;
        assert!(
            (weighted_ev - expected_gross).abs() < 0.15,
            "Weighted branch EV ({weighted_ev:.2}d) must match ev_d + cost_d ({expected_gross:.2}d)"
        );
    }

    #[test]
    fn test_exalt_large_pool_groups_into_crisp_buckets_preserving_prob_and_ev() {
        let pdb = synthetic_focus_poe2db();
        let prices = focus_test_prices();
        let mut engine = CraftSolverEngine::from_parts(None, pdb, prices.clone());
        let valuator = LiveSurfaceValuator::from_surface(synthetic_focus_surface());

        let report = engine
            .solve_item_with_valuator(WOE_CHANT_BRANCH_A, 3, &valuator)
            .expect("Branch A solve should succeed");

        let exalt_mv = report
            .ranked_lines
            .iter()
            .find(|m| m.kind == "EXALT_S")
            .expect("Greater Exalt (EXALT_S) must be evaluated on Branch A");

        let summary = summarize_move_outcomes(exalt_mv, report.current_value_d, prices.cpd, 1);

        assert!(
            (2..=5).contains(&summary.branches.len()),
            "Grouped Exalt outcomes should produce 2..=5 crisp buckets, got {}: {:?}",
            summary.branches.len(),
            summary.branches
        );
        assert!(
            !summary.miss_summary.contains("Deterministic"),
            "Multi-branch Exalt must NEVER say Deterministic, got: {:?}",
            summary.miss_summary
        );
        let prob_sum: f64 = summary.branches.iter().map(|b| b.prob).sum();
        assert!(
            (prob_sum - 1.0).abs() < 0.02,
            "Grouped Exalt probabilities must sum to ~1.0 (never drop tail mass!), got {prob_sum}"
        );
        let weighted_ev: f64 = summary.branches.iter().map(|b| b.prob * b.ev_d).sum();
        let expected_gross = exalt_mv.ev_d + exalt_mv.cost_d;
        assert!(
            (weighted_ev - expected_gross).abs() < 0.15,
            "Grouped Exalt weighted EV ({weighted_ev:.2}d) must match ev_d + cost_d ({expected_gross:.2}d)"
        );
    }

    #[test]
    fn test_blood_anthem_plans_two_stacked_incurable_hides_before_reveal() {
        let pdb = synthetic_focus_poe2db();
        let prices = focus_test_prices();
        let mut engine = CraftSolverEngine::from_parts(None, pdb, prices.clone());
        let valuator = LiveSurfaceValuator::from_surface(synthetic_focus_surface());

        let report = engine
            .solve_item_with_valuator(BLOOD_ANTHEM, 3, &valuator)
            .expect("Blood Anthem solve should succeed");

        let top = report
            .ranked_lines
            .first()
            .expect("Blood Anthem must return a #1 move");
        assert_eq!(
            top.kind, "HIDE_S_35",
            "Blood Anthem #1 must be Incurable Hide (HIDE_S_35), got: {:?}",
            top.short_name
        );
        assert!(
            top.target_mod_text.contains("Attribute Requirements"),
            "1st Incurable Hide must target dead 30% Attribute Requirements, got: {:?}",
            top.target_mod_text
        );

        let summary = summarize_move_outcomes(top, report.current_value_d, prices.cpd, 1);
        let plan_joined = summary.plan_steps.join(" -> ");
        assert!(
            summary
                .plan_steps
                .iter()
                .skip(1)
                .any(|s| s.contains("Incurable Hide") && s.contains("Light Res")),
            "Plan must stack 2nd Incurable Hide onto T5 +23% Light Res before Reveal, got: {plan_joined}"
        );
        assert!(
            summary
                .plan_steps
                .iter()
                .any(|s| s.contains("Reveal Forgemark")),
            "Plan must finish with Reveal Forgemark after stacking both Hides, got: {plan_joined}"
        );
    }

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
