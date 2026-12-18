//! Universal 20-Slot / 54-Class PoE2 1.0 Legal Actions, Transitions, Depth-N Expectimax, and BiCGSTAB Policy Iteration MDP.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use serde::{Deserialize, Serialize};

use crate::gbdt::{GbdtBank, N_FEATURES};
use crate::state::*;

/// Crafting currency prices in Chaos Orbs, plus live Divine/Exalted exchange rates.
#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
pub struct SolverPrices {
    pub sinistral_exalt: f64,
    pub dextral_exalt: f64,
    pub greater_exalt_omen: f64,
    pub greater_exalt: f64,
    pub perfect_exalt: f64,
    pub dextral_cryst: f64,
    pub horror: f64,
    pub eldra: f64,
    pub hide_35: f64,
    pub hide_50: f64,
    pub dextral_necro: f64,
    pub sinistral_necro: f64,
    pub rib: f64,
    pub echoes: f64,
    pub whittling: f64,
    pub greater_chaos: f64,
    pub perfect_chaos: f64,
    pub annul: f64,
    pub cpd: f64,
    pub ex_per_div: f64,
    // Universal PoE2 1.0 Jewellery / Weapon / Fracture currencies
    pub collarbone: f64,
    pub jawbone: f64,
    pub auric_gold: f64,
    pub eternal_gold: f64,
    pub sanguine_iron: f64,
    pub sovereign_iron: f64,
    pub rithva: f64,
    pub komaki: f64,
    pub fracturing_orb: f64,
    // High-end PoE2 1.0 currencies
    pub sevira: f64,
    pub raw_bloodstone: f64,
    pub crimson_copper: f64,
    pub crimson_silver: f64,
    pub crimson_leather: f64,
    pub omen_of_light: f64,
    pub sinistral_erasure: f64,
    pub dextral_erasure: f64,
    pub pe_battle: f64,
    pub sovereign_alloy: f64,
    // Magic-base, Catalysed Exalt & Caster Essence currencies
    pub sinistral_cryst: f64,
    pub catalysing: f64,
    pub catalyst_20: f64,
    pub pe_sorcery: f64,
    pub greater_regal: f64,
    pub perfect_regal: f64,
    pub g_ess_opulence: f64,
    pub g_ess_haste: f64,
    pub g_ess_alacrity: f64,
    // Rune arbitrage reference prices (Chaos)
    pub greater_iron_rune: f64,
    pub masterwork_rune: f64,
    pub perfect_iron_rune: f64,
}

impl Default for SolverPrices {
    fn default() -> Self {
        Self {
            sinistral_exalt: 0.90,
            dextral_exalt: 1.70,
            greater_exalt_omen: 0.87,
            greater_exalt: 1.70,
            perfect_exalt: 36.50,
            dextral_cryst: 8.90,
            horror: 5.50,
            eldra: 5.60,
            hide_35: 7.90,
            hide_50: 78.60,
            dextral_necro: 2.14,
            sinistral_necro: 8.59,
            rib: 1.35,
            echoes: 63.00,
            whittling: 61.00,
            greater_chaos: 2.65,
            perfect_chaos: 33.00,
            annul: 4.90,
            cpd: 22.50,
            ex_per_div: 250.0,
            collarbone: 1.50,
            jawbone: 1.80,
            auric_gold: 35.00,
            eternal_gold: 120.00,
            sanguine_iron: 20.00,
            sovereign_iron: 95.00,
            rithva: 2.60,
            komaki: 8.00,
            fracturing_orb: 85.00,
            sevira: 11.33,
            raw_bloodstone: 3.63,
            crimson_copper: 0.43,
            crimson_silver: 1.54,
            crimson_leather: 0.10,
            omen_of_light: 227.00,
            sinistral_erasure: 60.50,
            dextral_erasure: 80.80,
            pe_battle: 10.10,
            sovereign_alloy: 3.90,
            sinistral_cryst: 5.20,
            catalysing: 2.30,
            catalyst_20: 5.00,
            pe_sorcery: 0.30,
            greater_regal: 0.25,
            perfect_regal: 3.35,
            g_ess_opulence: 3.70,
            g_ess_haste: 0.80,
            g_ess_alacrity: 0.15,
            greater_iron_rune: 0.81,
            masterwork_rune: 8.00,
            perfect_iron_rune: 20.47,
        }
    }
}

impl SolverPrices {
    /// Construct default PoE2 1.0 crafting prices updated with live Divine exchange rates.
    pub fn from_currency_rates(chaos_per_div: f64, ex_per_div: f64) -> Self {
        let mut pr = Self::default();
        if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
            pr.cpd = chaos_per_div;
        }
        if ex_per_div.is_finite() && ex_per_div > 0.0 {
            pr.ex_per_div = ex_per_div;
        }
        pr
    }
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
pub struct PoolEntry {
    pub weight: f64,
    pub mod_u64: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ModPools {
    pub p0: Vec<PoolEntry>,
    pub p35: Vec<PoolEntry>,
    pub p50: Vec<PoolEntry>,
    pub s0: Vec<PoolEntry>,
    pub s35: Vec<PoolEntry>,
    pub s50: Vec<PoolEntry>,
    pub p0_tot_weight: f64,
    pub s0_tot_weight: f64,
}

impl ModPools {
    #[inline]
    fn prefix_slice(&self, min_i: u8) -> &[PoolEntry] {
        match min_i {
            0 => &self.p0,
            35 => &self.p35,
            _ => &self.p50,
        }
    }

    #[inline]
    fn suffix_slice(&self, min_i: u8) -> &[PoolEntry] {
        match min_i {
            0 => &self.s0,
            35 => &self.s35,
            _ => &self.s50,
        }
    }

    #[inline]
    fn prefix_outcomes(
        &self,
        min_i: u8,
        blocked_mask: u64,
        fractured: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        out.clear();
        let src = self.prefix_slice(min_i);
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                tot += e.weight;
            }
        }
        if tot <= 0.0 {
            return;
        }
        let inv = 1.0 / tot;
        let fbit = if fractured { FLG_FRAC as u64 } else { 0u64 };
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                out.push((e.weight * inv, e.mod_u64 | fbit));
            }
        }
    }

    #[inline]
    fn suffix_outcomes(
        &self,
        min_i: u8,
        blocked_mask: u64,
        fractured: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        out.clear();
        let src = self.suffix_slice(min_i);
        if src.is_empty() {
            let fbit = if fractured { FLG_FRAC } else { 0 };
            out.push((1.0, pack_mod(1, FAM_DEAD_S, 4, min_i.max(50), 0, fbit)));
            return;
        }
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_S || (blocked_mask & (1u64 << fam)) == 0 {
                tot += e.weight;
            }
        }
        if tot <= 0.0 {
            return;
        }
        let inv = 1.0 / tot;
        let fbit = if fractured { FLG_FRAC as u64 } else { 0u64 };
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_S || (blocked_mask & (1u64 << fam)) == 0 {
                out.push((e.weight * inv, e.mod_u64 | fbit));
            }
        }
    }

    #[inline]
    fn prefix_outcomes_catalysed(&self, min_i: u8, blocked_mask: u64, out: &mut Vec<(f64, u64)>) {
        out.clear();
        let src = self.prefix_slice(min_i);
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if fam != FAM_DEAD_P && mod_is_good(e.mod_u64) {
                    3.5
                } else {
                    1.0
                };
                tot += e.weight * mult;
            }
        }
        if tot <= 0.0 {
            return;
        }
        let inv = 1.0 / tot;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if fam != FAM_DEAD_P && mod_is_good(e.mod_u64) {
                    3.5
                } else {
                    1.0
                };
                out.push((e.weight * mult * inv, e.mod_u64));
            }
        }
    }

    #[inline]
    fn suffix_outcomes_catalysed(&self, min_i: u8, blocked_mask: u64, out: &mut Vec<(f64, u64)>) {
        out.clear();
        let src = self.suffix_slice(min_i);
        if src.is_empty() {
            out.push((1.0, pack_mod(1, FAM_DEAD_S, 4, min_i.max(50), 0, 0)));
            return;
        }
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_S || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if fam != FAM_DEAD_S && mod_is_good(e.mod_u64) {
                    3.5
                } else {
                    1.0
                };
                tot += e.weight * mult;
            }
        }
        if tot <= 0.0 {
            return;
        }
        let inv = 1.0 / tot;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_S || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if fam != FAM_DEAD_S && mod_is_good(e.mod_u64) {
                    3.5
                } else {
                    1.0
                };
                out.push((e.weight * mult * inv, e.mod_u64));
            }
        }
    }
}

// Action kinds
pub const ACT_STOP: u8 = 0;
pub const ACT_UNVEIL_NO_ECHO: u8 = 1;
pub const ACT_UNVEIL_ECHO: u8 = 2;
pub const ACT_UNVEIL_FM: u8 = 3;
pub const ACT_EXALT_P: u8 = 4;
pub const ACT_EXALT_P2: u8 = 5;
pub const ACT_EXALT_S: u8 = 6;
pub const ACT_EXALT_S2: u8 = 7;
pub const ACT_HORROR: u8 = 8;
pub const ACT_ELDRA: u8 = 9;
pub const ACT_HIDE_35: u8 = 10;
pub const ACT_HIDE_50: u8 = 11;
pub const ACT_HIDE_S_35: u8 = 12;
pub const ACT_RIB_S: u8 = 13;
pub const ACT_RIB_P: u8 = 14;
pub const ACT_WHITTLE_G: u8 = 15;
pub const ACT_WHITTLE_P: u8 = 16;
pub const ACT_ANNUL: u8 = 17;
pub const ACT_CHAOS_LOOP: u8 = 18;
pub const ACT_CHAOS_1C: u8 = 19;
pub const ACT_FRACTURE: u8 = 20;
pub const ACT_OMEN_LIGHT: u8 = 21;
pub const ACT_ERASURE_P: u8 = 22;
pub const ACT_ERASURE_S: u8 = 23;
pub const ACT_PE_BATTLE: u8 = 24;
pub const ACT_SOV_ALLOY: u8 = 25;
pub const ACT_UPGRADE_FM: u8 = 26;
pub const ACT_AUGMENT: u8 = 27;
pub const ACT_REGAL: u8 = 28;
pub const ACT_G_ESSENCE: u8 = 29;
pub const ACT_CATALYSE_P: u8 = 30;
pub const ACT_CATALYSE_S: u8 = 31;
pub const ACT_PE_SORCERY: u8 = 32;

#[derive(Copy, Clone, Debug)]
pub struct Action {
    pub kind: u8,
    pub grade_perfect: bool,
    pub target_idx: i8,
    pub cost_d: f64,
}

impl Action {
    pub const fn stop() -> Self {
        Self {
            kind: ACT_STOP,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 0.0,
        }
    }
}

pub fn action_kind_str(kind: u8) -> &'static str {
    match kind {
        ACT_STOP => "STOP",
        ACT_UNVEIL_NO_ECHO => "UNVEIL_NO_ECHO",
        ACT_UNVEIL_ECHO => "UNVEIL_ECHO",
        ACT_UNVEIL_FM => "UNVEIL_FM",
        ACT_EXALT_P => "EXALT_P",
        ACT_EXALT_P2 => "EXALT_P2",
        ACT_EXALT_S => "EXALT_S",
        ACT_EXALT_S2 => "EXALT_S2",
        ACT_HORROR => "HORROR",
        ACT_ELDRA => "ELDRA",
        ACT_HIDE_35 => "HIDE_35",
        ACT_HIDE_50 => "HIDE_50",
        ACT_HIDE_S_35 => "HIDE_S_35",
        ACT_RIB_S => "RIB_S",
        ACT_RIB_P => "RIB_P",
        ACT_WHITTLE_G => "WHITTLE_G",
        ACT_WHITTLE_P => "WHITTLE_P",
        ACT_ANNUL => "ANNUL",
        ACT_CHAOS_LOOP => "CHAOS_LOOP",
        ACT_CHAOS_1C => "CHAOS_1C",
        ACT_FRACTURE => "FRACTURE",
        ACT_OMEN_LIGHT => "OMEN_LIGHT",
        ACT_ERASURE_P => "ERASURE_P",
        ACT_ERASURE_S => "ERASURE_S",
        ACT_PE_BATTLE => "PE_BATTLE",
        ACT_SOV_ALLOY => "SOV_ALLOY",
        ACT_UPGRADE_FM => "UPGRADE_FM",
        ACT_AUGMENT => "AUGMENT",
        ACT_REGAL => "REGAL",
        ACT_G_ESSENCE => "G_ESSENCE",
        ACT_CATALYSE_P => "CATALYSE_P",
        ACT_CATALYSE_S => "CATALYSE_S",
        ACT_PE_SORCERY => "PE_SORCERY",
        _ => "STOP",
    }
}

/// Immediate stochastic outcome branch of a crafting action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub prob: f64,
    pub label: String,
    pub es_proj: i32,
    pub ev_from_here_d: f64,
    pub next_best: String,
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

fn slot_forgemark_names(slot_id: u8) -> (&'static str, &'static str, &'static str, &'static str) {
    if slot_id == SLOT_BELT {
        return (
            "Incurable Hide",
            "Undying Hide",
            "Bloodvial of Sevira",
            "Preserved Collarbone",
        );
    }
    match slot_category(slot_id) {
        CAT_JEWELLERY => (
            "Auric Gold",
            "Eternal Gold",
            "Bloodvial of Rithva",
            "Preserved Collarbone",
        ),
        CAT_WEAPON => (
            "Sanguine Iron",
            "Sovereign Iron",
            "Bloodvial of Komaki",
            "Preserved Jawbone",
        ),
        CAT_QUIVER => (
            "Sanguine Iron",
            "Sovereign Iron",
            "Bloodvial of Komaki",
            "Preserved Rib",
        ),
        CAT_JEWEL => ("Raw Bloodstone", "Raw Bloodstone", "", ""),
        _ => (
            "Incurable Hide",
            "Undying Hide",
            "Bloodvial of Eldra",
            "Preserved Rib",
        ),
    }
}

fn is_martial_weapon(slot_id: u8) -> bool {
    is_attack_weapon_slot(slot_id)
}

fn slot_upgrade_fm_meta(slot_id: u8, pr: &SolverPrices) -> (&'static str, f64) {
    match slot_category(slot_id) {
        CAT_JEWELLERY if slot_id != SLOT_BELT => ("Crimson Silver", pr.crimson_silver),
        CAT_WEAPON | CAT_QUIVER => ("Crimson Copper", pr.crimson_copper),
        _ => ("Crimson Leather", pr.crimson_leather),
    }
}

pub fn action_label(st: &CraftState, act: &Action, meta: &ItemMeta, pr: &SolverPrices) -> String {
    let (open_p, open_s) = st.open_ps(meta.slot_id);
    let (fm35, fm50, bv_nm, bone_nm) = slot_forgemark_names(meta.slot_id);
    match act.kind {
        ACT_STOP => "STOP & SELL AS-IS (Q20 + Optimal Runes)".into(),
        ACT_UNVEIL_NO_ECHO => "Unveil Desecration (NO Echoes)".into(),
        ACT_UNVEIL_ECHO => format!("Omen of Abyssal Echoes ({:.1}c) + Unveil", pr.echoes),
        ACT_UNVEIL_FM => {
            "Unveil ALL pending Forgemark/Bloodvial veils (locks them as Fractured!)".into()
        }
        ACT_EXALT_P2 => {
            let tag = if open_s > 0 {
                "Sinistral + "
            } else {
                "[NO Omen] "
            };
            if act.grade_perfect {
                format!("{tag}Omen of Greater Exaltation + Perfect Exalt (2x i50+ P)")
            } else {
                format!("{tag}Omen of Greater Exaltation + Greater Exalt (2x i35+ P)")
            }
        }
        ACT_EXALT_P => {
            let tag = if open_s > 0 {
                "Sinistral + "
            } else {
                "[NO Omen] "
            };
            if act.grade_perfect {
                format!("{tag}Perfect Exalt (1x i50+ P)")
            } else {
                format!("{tag}Greater Exalt (1x i35+ P)")
            }
        }
        ACT_EXALT_S2 => {
            let tag = if open_p > 0 {
                "Dextral + "
            } else {
                "[NO Omen] "
            };
            if act.grade_perfect {
                format!("{tag}Omen of Greater Exaltation + Perfect Exalt (2x i50+ S)")
            } else {
                format!("{tag}Omen of Greater Exaltation + Greater Exalt (2x i35+ S)")
            }
        }
        ACT_EXALT_S => {
            let tag = if open_p > 0 {
                "Dextral + "
            } else {
                "[NO Omen] "
            };
            if act.grade_perfect {
                format!("{tag}Perfect Exalt (1x i50+ S)")
            } else {
                format!("{tag}Greater Exalt (1x i35+ S)")
            }
        }
        ACT_HORROR => {
            let tag = if open_s == 0 {
                "[NO Omen needed — S full!] "
            } else {
                "Omen of Dextral Crystallisation + "
            };
            format!("{tag}Essence of Horror (60% Augment Effect)")
        }
        ACT_ELDRA => format!("{bv_nm} (choose dead Suffix — NOT fractured until unveiled!)"),
        ACT_HIDE_35 => format!("{fm35} (i35+, veil dead Prefix — NOT fractured until unveiled!)"),
        ACT_HIDE_50 => format!("{fm50} (i50+, veil dead Prefix — NOT fractured until unveiled!)"),
        ACT_HIDE_S_35 => format!("{fm35} (i35+, veil dead Suffix — NOT fractured until unveiled!)"),
        ACT_RIB_S => {
            let tag = if open_s > 0 && open_p == 0 {
                "[NO Omen] "
            } else {
                "Dextral Necromancy + "
            };
            format!("{tag}{bone_nm} (Desecrate Suffix)")
        }
        ACT_RIB_P => {
            let tag = if open_p > 0 && open_s == 0 {
                "[NO Omen] "
            } else {
                "Sinistral Necromancy + "
            };
            format!("{tag}{bone_nm} (Desecrate Prefix)")
        }
        ACT_WHITTLE_G | ACT_WHITTLE_P => {
            let mut lo_i = 255u8;
            let mut lo_side = 0u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) > 0 && mod_ilvl(m) < lo_i {
                    lo_i = mod_ilvl(m);
                    lo_side = mod_side(m);
                }
            }
            let side_ch = if lo_side == 0 { 'P' } else { 'S' };
            let opp_open = (lo_side == 0 && open_s > 0) || (lo_side == 1 && open_p > 0);
            let warn = if opp_open {
                " [WARN: opp side open!]"
            } else {
                ""
            };
            if act.kind == ACT_WHITTLE_P {
                format!("Omen of Whittling + Perfect Chaos (targets {side_ch} i{lo_i}){warn}")
            } else {
                format!("Omen of Whittling + Greater Chaos (targets {side_ch} i{lo_i}){warn}")
            }
        }
        ACT_ANNUL => format!(
            "Orb of Annulment ({:.1}c — removes 1 random mod -> {}-mod rare)",
            pr.annul,
            st.len.saturating_sub(1)
        ),
        ACT_CHAOS_LOOP => {
            if st.len == 1 {
                "Roll 1c Chaos Loop from 1-mod CLEAN (100% open Prefixes when 35% MS hits!)".into()
            } else {
                format!("Roll 1c Chaos Loop from {}-mod (clogged risk!)", st.len)
            }
        }
        ACT_CHAOS_1C => format!("Regular 1c Chaos Orb (preserves {}-mod count)", st.len),
        ACT_FRACTURE => format!(
            "Fracturing Orb ({:.1}c — locks 1 random mod of {} permanently)",
            pr.fracturing_orb, st.len
        ),
        ACT_OMEN_LIGHT => format!(
            "Omen of Light ({:.1}c) + Annul (100% safely removes Desecrated mod!)",
            pr.omen_of_light
        ),
        ACT_ERASURE_P => {
            let tag = if open_s == 0 {
                " [100% forced P]"
            } else {
                " [WARN: S open!]"
            };
            format!("Omen of Sinistral Erasure + Greater Chaos (rerolls 1 random Prefix, ignores ilvl){tag}")
        }
        ACT_ERASURE_S => {
            let tag = if open_p == 0 {
                " [100% forced S]"
            } else {
                " [WARN: P open!]"
            };
            format!("Omen of Dextral Erasure + Greater Chaos (rerolls 1 random Suffix, ignores ilvl){tag}")
        }
        ACT_PE_BATTLE => {
            let tag = if open_s == 0 {
                "[NO Omen — 3/3 S full] "
            } else {
                "Omen of Dextral Crystallisation + "
            };
            format!("{tag}Perfect Essence of Battle (+3 Attack Skills Suffix)")
        }
        ACT_SOV_ALLOY => {
            let tag = if open_s == 0 {
                "[NO Omen — 3/3 S full] "
            } else {
                "Omen of Dextral Crystallisation + "
            };
            format!("{tag}Sovereign Alloy (+25% Socketed Augment Effect Suffix)")
        }
        ACT_UPGRADE_FM => {
            let (unm, _) = slot_upgrade_fm_meta(meta.slot_id, pr);
            format!("{unm} (i<=35 Upgrading Forgemark: +1 tier ignoring ilvl cap & Fractures!)")
        }
        ACT_AUGMENT => "Orb of Augmentation (Magic -> adds 2nd mod before Regal/Essence)".into(),
        ACT_REGAL => {
            if act.grade_perfect {
                "Perfect Regal Orb (Magic -> Rare + 1x i50+ mod)".into()
            } else {
                "Greater Regal Orb (Magic -> Rare + 1x i35+ mod)".into()
            }
        }
        ACT_G_ESSENCE => {
            if is_martial_weapon(meta.slot_id) {
                "Greater Essence of Haste (Magic -> Rare + guaranteed T2 Attack Speed S!)".into()
            } else if matches!(meta.slot_id, SLOT_WAND | SLOT_STAFF | SLOT_SCEPTRE) {
                "Greater Essence of Alacrity (Magic -> Rare + guaranteed T2 Cast Speed S!)".into()
            } else {
                "Greater Essence of Opulence (Magic -> Rare + guaranteed T2 Rarity S!)".into()
            }
        }
        ACT_CATALYSE_P => {
            let tag = if open_s > 0 {
                "Sinistral + "
            } else {
                "[NO Omen] "
            };
            format!("{tag}Omen of Catalysing Exaltation + 20% Catalysts + Greater Exalt (3.5x target Prefix!)")
        }
        ACT_CATALYSE_S => {
            let tag = if open_p > 0 {
                "Dextral + "
            } else {
                "[NO Omen] "
            };
            format!("{tag}Omen of Catalysing Exaltation + 20% Catalysts + Greater Exalt (3.5x target Suffix!)")
        }
        ACT_PE_SORCERY => {
            let tag = if open_p == 0 {
                "[NO Omen — 3/3 P full] "
            } else {
                "Omen of Sinistral Crystallisation + "
            };
            format!("{tag}Perfect Essence of Sorcery (+Spell Skills Prefix)")
        }
        _ => "STOP".into(),
    }
}

pub fn legal_actions(st: &CraftState, meta: &ItemMeta, pr: &SolverPrices, out: &mut Vec<Action>) {
    out.clear();
    out.push(Action::stop());
    if meta.corrupted {
        return;
    }

    let cat = slot_category(meta.slot_id);
    let flg = st.flags_union();
    let has_veiled = (flg & FLG_VEILED) != 0;
    let has_fm_veiled = (flg & FLG_FM_VEILED) != 0;
    let fractured = (flg & FLG_FRAC) != 0;
    let has_crafted = (flg & FLG_CRAFTED) != 0;
    let has_desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;
    let cpd = pr.cpd.max(1.0);

    // 0. Magic-Item Base Crafting
    if st.is_magic {
        if cat != CAT_JEWEL {
            let ge_c = if is_martial_weapon(meta.slot_id) {
                pr.g_ess_haste
            } else if matches!(meta.slot_id, SLOT_WAND | SLOT_STAFF | SLOT_SCEPTRE) {
                pr.g_ess_alacrity
            } else {
                pr.g_ess_opulence
            };
            out.push(Action {
                kind: ACT_G_ESSENCE,
                grade_perfect: false,
                target_idx: -1,
                cost_d: ge_c / cpd,
            });
        }
        let (p_cnt, s_cnt) = st.count_ps();
        if p_cnt < 1 || s_cnt < 1 {
            out.push(Action {
                kind: ACT_AUGMENT,
                grade_perfect: false,
                target_idx: -1,
                cost_d: 0.001,
            });
        }
        out.push(Action {
            kind: ACT_REGAL,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.greater_regal / cpd,
        });
        out.push(Action {
            kind: ACT_REGAL,
            grade_perfect: true,
            target_idx: -1,
            cost_d: pr.perfect_regal / cpd,
        });
        return;
    }

    if has_veiled {
        out.push(Action {
            kind: ACT_UNVEIL_NO_ECHO,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 0.0,
        });
        out.push(Action {
            kind: ACT_UNVEIL_ECHO,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.echoes / cpd,
        });
        return;
    }

    if has_fm_veiled {
        out.push(Action {
            kind: ACT_UNVEIL_FM,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 0.0,
        });
    }

    let (open_p, open_s) = st.open_ps(meta.slot_id);

    // 2. Open Prefix slams
    if open_p > 0 {
        let sin_c = if open_s > 0 { pr.sinistral_exalt } else { 0.0 };
        if open_p >= 2 {
            out.push(Action {
                kind: ACT_EXALT_P2,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (sin_c + pr.greater_exalt_omen + pr.greater_exalt) / cpd,
            });
            out.push(Action {
                kind: ACT_EXALT_P2,
                grade_perfect: true,
                target_idx: -1,
                cost_d: (sin_c + pr.greater_exalt_omen + pr.perfect_exalt) / cpd,
            });
        }
        out.push(Action {
            kind: ACT_EXALT_P,
            grade_perfect: false,
            target_idx: -1,
            cost_d: (sin_c + pr.greater_exalt) / cpd,
        });
        out.push(Action {
            kind: ACT_EXALT_P,
            grade_perfect: true,
            target_idx: -1,
            cost_d: (sin_c + pr.perfect_exalt) / cpd,
        });
        if cat == CAT_JEWELLERY && !has_fm_veiled {
            out.push(Action {
                kind: ACT_CATALYSE_P,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (sin_c + pr.catalysing + pr.catalyst_20 + pr.greater_exalt) / cpd,
            });
        }
    }

    // 3. Open Suffix slams
    if open_s > 0 {
        let dex_c = if open_p > 0 { pr.dextral_exalt } else { 0.0 };
        if open_s >= 2 {
            out.push(Action {
                kind: ACT_EXALT_S2,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (dex_c + pr.greater_exalt_omen + pr.greater_exalt) / cpd,
            });
            out.push(Action {
                kind: ACT_EXALT_S2,
                grade_perfect: true,
                target_idx: -1,
                cost_d: (dex_c + pr.greater_exalt_omen + pr.perfect_exalt) / cpd,
            });
        }
        out.push(Action {
            kind: ACT_EXALT_S,
            grade_perfect: false,
            target_idx: -1,
            cost_d: (dex_c + pr.greater_exalt) / cpd,
        });
        out.push(Action {
            kind: ACT_EXALT_S,
            grade_perfect: true,
            target_idx: -1,
            cost_d: (dex_c + pr.perfect_exalt) / cpd,
        });
        if cat == CAT_JEWELLERY && !has_fm_veiled {
            out.push(Action {
                kind: ACT_CATALYSE_S,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (dex_c + pr.catalysing + pr.catalyst_20 + pr.greater_exalt) / cpd,
            });
        }
    }

    // 4. Essence of Horror (Boots/Gloves)
    if (meta.slot_id == SLOT_BOOTS || meta.slot_id == SLOT_GLOVES) && !has_crafted {
        let mut unfrac_s = 0u8;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 {
                unfrac_s += 1;
            }
        }
        if unfrac_s > 0 {
            let need_dex = open_s > 0;
            out.push(Action {
                kind: ACT_HORROR,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (pr.horror + if need_dex { pr.dextral_cryst } else { 0.0 }) / cpd,
            });
        }
    }

    // 4b. Martial Weapon Crafted Finishers
    if is_martial_weapon(meta.slot_id) && !has_crafted {
        let mut unfrac_s = 0u8;
        let mut has_skill_s = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == 1 {
                if (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac_s += 1;
                }
                let f = mod_fam(m);
                if f == FAM_PROJ_LVL || f == FAM_MELEE_LVL {
                    has_skill_s = true;
                }
            }
        }
        if unfrac_s > 0 {
            let dex_c = if open_s > 0 { pr.dextral_cryst } else { 0.0 };
            if !has_skill_s {
                out.push(Action {
                    kind: ACT_PE_BATTLE,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (pr.pe_battle + dex_c) / cpd,
                });
            }
            out.push(Action {
                kind: ACT_SOV_ALLOY,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (pr.sovereign_alloy + dex_c) / cpd,
            });
        }
    }

    // 4c. Caster Weapon Crafted Finisher
    if matches!(meta.slot_id, SLOT_WAND | SLOT_STAFF) && !has_crafted {
        let mut unfrac_p = 0u8;
        let mut has_spell_p = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == 0 {
                if (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac_p += 1;
                }
                if mod_fam(m) == FAM_SPELL_LVL {
                    has_spell_p = true;
                }
            }
        }
        if unfrac_p > 0 && !has_spell_p {
            let sin_c = if open_p > 0 { pr.sinistral_cryst } else { 0.0 };
            out.push(Action {
                kind: ACT_PE_SORCERY,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (pr.pe_sorcery + sin_c) / cpd,
            });
        }
    }

    // 5. Targeted Conquerors Forgemarks & Bloodvials
    if !fractured {
        let (c35, c50, cbv, has_bv_slot, has_i50) = if meta.slot_id == SLOT_BELT {
            (pr.hide_35, pr.hide_50, pr.sevira, true, true)
        } else {
            match cat {
                CAT_JEWELLERY => (pr.auric_gold, pr.eternal_gold, pr.rithva, true, true),
                CAT_WEAPON => (pr.sanguine_iron, pr.sovereign_iron, pr.komaki, true, true),
                CAT_QUIVER => (pr.sanguine_iron, pr.sovereign_iron, pr.komaki, false, true),
                CAT_JEWEL => (pr.raw_bloodstone, pr.raw_bloodstone, 0.0, false, false),
                _ => (
                    pr.hide_35,
                    pr.hide_50,
                    pr.eldra,
                    meta.slot_id == SLOT_BOOTS || meta.slot_id == SLOT_BODY,
                    true,
                ),
            }
        };
        let mut dead_s_idx: i8 = -1;
        let mut dead_s_is_desec = false;
        let mut has_bv_veil = false;
        let mut dead_p_idx: i8 = -1;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let mf = mod_flags(m);
            if mod_fam(m) == FAM_ELDRA_VEIL {
                has_bv_veil = true;
            }
            if mod_side(m) == 1 {
                if !mod_is_good(m) && (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                    let is_d = (mf & FLG_DESEC) != 0;
                    if dead_s_idx < 0 || (is_d && !dead_s_is_desec) {
                        dead_s_idx = i as i8;
                        dead_s_is_desec = is_d;
                    }
                }
            } else if !mod_is_good(m)
                && (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0
                && dead_p_idx < 0
            {
                dead_p_idx = i as i8;
            }
        }
        if has_bv_slot && dead_s_idx >= 0 && !has_bv_veil {
            out.push(Action {
                kind: ACT_ELDRA,
                grade_perfect: false,
                target_idx: dead_s_idx,
                cost_d: cbv / cpd,
            });
        }
        if dead_s_idx >= 0 && (has_bv_veil || !has_bv_slot) {
            out.push(Action {
                kind: ACT_HIDE_S_35,
                grade_perfect: false,
                target_idx: dead_s_idx,
                cost_d: c35 / cpd,
            });
        }
        if dead_p_idx >= 0 {
            out.push(Action {
                kind: ACT_HIDE_35,
                grade_perfect: false,
                target_idx: dead_p_idx,
                cost_d: c35 / cpd,
            });
            if has_i50 {
                out.push(Action {
                    kind: ACT_HIDE_50,
                    grade_perfect: false,
                    target_idx: dead_p_idx,
                    cost_d: c50 / cpd,
                });
            }
        }
        // 5b. Upgrading Forgemarks (ilvl <= 35)
        if meta.ilvl <= 35 && !has_fm_veiled && cat != CAT_JEWEL {
            let mut upg_idx: i8 = -1;
            let mut best_prio: u8 = 0;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let mf = mod_flags(m);
                let f = mod_fam(m);
                if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0 && mod_is_good(m) {
                    let prio = if matches!(
                        f,
                        FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL
                    ) {
                        3
                    } else if f == FAM_GOOD_SPIRIT && mod_tier(m) >= 2 {
                        2
                    } else if mod_tier(m) >= 2 {
                        1
                    } else {
                        0
                    };
                    if prio > best_prio {
                        best_prio = prio;
                        upg_idx = i as i8;
                    }
                }
            }
            if upg_idx >= 0 {
                let (_, uc) = slot_upgrade_fm_meta(meta.slot_id, pr);
                out.push(Action {
                    kind: ACT_UPGRADE_FM,
                    grade_perfect: false,
                    target_idx: upg_idx,
                    cost_d: uc / cpd,
                });
            }
        }
    }

    // 6. Abyssal Desecration
    if !has_desecrated && cat != CAT_JEWEL {
        let bone_c = match cat {
            CAT_JEWELLERY => pr.collarbone,
            CAT_WEAPON => pr.jawbone,
            _ => pr.rib,
        };
        let mut can_replace_s = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == 1 && (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
                can_replace_s = true;
                break;
            }
        }
        if open_s > 0 || can_replace_s {
            let need_dex = !(open_s > 0 && open_p == 0);
            out.push(Action {
                kind: ACT_RIB_S,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (bone_c + if need_dex { pr.dextral_necro } else { 0.0 }) / cpd,
            });
        }
        if open_p > 0 {
            let need_sin = open_s > 0;
            out.push(Action {
                kind: ACT_RIB_P,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (bone_c + if need_sin { pr.sinistral_necro } else { 0.0 }) / cpd,
            });
        }
    }

    // 7. Omen of Whittling + Greater / Perfect Chaos
    let mut lo_i = 255u8;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) > 0 && mod_ilvl(m) < lo_i {
            lo_i = mod_ilvl(m);
        }
    }
    if lo_i < 255 {
        let mut hits_horror = false;
        let mut all_good = true;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) == lo_i {
                if mod_fam(m) == FAM_HORROR {
                    hits_horror = true;
                }
                if !mod_is_good(m) {
                    all_good = false;
                }
            }
        }
        if !hits_horror && !all_good {
            out.push(Action {
                kind: ACT_WHITTLE_G,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (pr.whittling + pr.greater_chaos) / cpd,
            });
            out.push(Action {
                kind: ACT_WHITTLE_P,
                grade_perfect: true,
                target_idx: -1,
                cost_d: (pr.whittling + pr.perfect_chaos) / cpd,
            });
        }
    }

    // 7b. Omen of Sinistral / Dextral Erasure + Greater Chaos
    if !has_fm_veiled && cat != CAT_JEWEL {
        let mut unfrac_p_dead = 0u8;
        let mut unfrac_p_good = 0u8;
        let mut unfrac_s_dead = 0u8;
        let mut unfrac_s_good = 0u8;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
                if mod_side(m) == 0 {
                    if mod_is_good(m) {
                        unfrac_p_good += 1;
                    } else {
                        unfrac_p_dead += 1;
                    }
                } else if mod_is_good(m) {
                    unfrac_s_good += 1;
                } else {
                    unfrac_s_dead += 1;
                }
            }
        }
        if unfrac_p_dead > 0 && unfrac_p_good <= 1 {
            out.push(Action {
                kind: ACT_ERASURE_P,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (pr.sinistral_erasure + pr.greater_chaos) / cpd,
            });
        }
        if unfrac_s_dead > 0 && unfrac_s_good <= 1 {
            out.push(Action {
                kind: ACT_ERASURE_S,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (pr.dextral_erasure + pr.greater_chaos) / cpd,
            });
        }
    }

    // 7c. Omen of Light + Annul
    if has_desecrated && !has_veiled && !has_fm_veiled && cat != CAT_JEWEL {
        out.push(Action {
            kind: ACT_OMEN_LIGHT,
            grade_perfect: false,
            target_idx: -1,
            cost_d: (pr.omen_of_light + pr.annul) / cpd,
        });
    }

    // 8. Orb of Annulment
    let mut unfrac_cnt = 0u8;
    for i in 0..(st.len as usize) {
        if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
            unfrac_cnt += 1;
        }
    }
    if unfrac_cnt >= 2 || (unfrac_cnt == 1 && st.len >= 2) {
        out.push(Action {
            kind: ACT_ANNUL,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.annul / cpd,
        });
    }

    // 9. Fracturing Orb
    if !fractured
        && !has_fm_veiled
        && !has_desecrated
        && cat != CAT_JEWEL
        && st.len >= 4
        && matches!(cat, CAT_JEWELLERY | CAT_WEAPON | CAT_QUIVER)
    {
        out.push(Action {
            kind: ACT_FRACTURE,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.fracturing_orb / cpd,
        });
    }

    // 10. Expectimax Chaos Loop continuation
    if !fractured
        && !has_fm_veiled
        && st.len >= 1
        && (meta.slot_id == SLOT_BOOTS || meta.slot_id == SLOT_GLOVES)
        && meta.sockets >= 2
        && meta.ilvl >= 80
        && meta.base_es >= 50
    {
        let mut has_35 = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == 0 && mod_fam(m) == FAM_MS && mod_val(m) >= 35 {
                has_35 = true;
            }
        }
        if !has_35 {
            out.push(Action {
                kind: ACT_CHAOS_LOOP,
                grade_perfect: false,
                target_idx: -1,
                cost_d: 0.0,
            });
        }
    }
}

#[inline]
fn add_trans(out: &mut Vec<(f64, CraftState)>, p: f64, ns: CraftState) {
    if p <= 1e-12 {
        return;
    }
    for item in out.iter_mut() {
        if item.1 == ns {
            item.0 += p;
            return;
        }
    }
    out.push((p, ns));
}

pub fn transitions(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: &ModPools,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    out.clear();
    let min_i: u8 = if act.grade_perfect { 50 } else { 35 };
    let cat = slot_category(meta.slot_id);

    match act.kind {
        ACT_STOP => {
            out.push((1.0, *st));
        }
        ACT_ANNUL => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_removed(idx));
            }
        }
        ACT_FRACTURE => {
            let n = st.len as usize;
            if n < 4 {
                return;
            }
            let pr = 1.0 / (n as f64);
            for k in 0..n {
                let m = st.mods[k];
                if (mod_flags(m) & (FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                    add_trans(out, pr, st.with_replaced(k, m | (FLG_FRAC as u64)));
                }
            }
        }
        ACT_CHAOS_LOOP => {
            let tok = pack_mod(0, FAM_CHAOS_CONT, 1, 82, st.len as u16, 0);
            out.push((1.0, CraftState::from_slice(&[tok])));
        }
        ACT_EXALT_P => {
            let blk = st.prefix_blocked_mask();
            pools.prefix_outcomes(min_i, blk, false, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, st.with_added(tok));
            }
        }
        ACT_EXALT_P2 => {
            let blk = st.prefix_blocked_mask();
            pools.prefix_outcomes(min_i, blk, false, pbuf);
            for &(pr1, t1) in pbuf.iter() {
                let fam1 = mod_fam(t1);
                let blk2 = if fam1 == FAM_DEAD_P
                    || fam1 == FAM_FLAT_ATK
                    || fam1 == FAM_SPELL_DMG
                    || fam1 == FAM_BOW_PROJ_DMG
                {
                    blk
                } else {
                    blk | (1u64 << fam1)
                };
                pools.prefix_outcomes(min_i, blk2, false, pbuf2);
                for &(pr2, t2) in pbuf2.iter() {
                    add_trans(out, pr1 * pr2, st.with_added2(t1, t2));
                }
            }
        }
        ACT_EXALT_S => {
            let sblk = st.suffix_blocked_mask();
            pools.suffix_outcomes(min_i, sblk, false, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, st.with_added(tok));
            }
        }
        ACT_EXALT_S2 => {
            let sblk = st.suffix_blocked_mask();
            pools.suffix_outcomes(min_i, sblk, false, pbuf);
            for &(pr1, t1) in pbuf.iter() {
                let ns1 = st.with_added(t1);
                let sblk2 = ns1.suffix_blocked_mask();
                pools.suffix_outcomes(min_i, sblk2, false, pbuf2);
                for &(pr2, t2) in pbuf2.iter() {
                    add_trans(out, pr1 * pr2, ns1.with_added(t2));
                }
            }
        }
        ACT_HORROR => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            let hor = pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, hor));
            }
        }
        ACT_ELDRA => {
            if act.target_idx < 0 {
                return;
            }
            let veil = pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED);
            out.push((1.0, st.with_replaced(act.target_idx as usize, veil)));
        }
        ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 => {
            if act.target_idx < 0 {
                return;
            }
            let idx = act.target_idx as usize;
            let side = mod_side(st.mods[idx]);
            let fam = if act.kind == ACT_HIDE_50 {
                FAM_HIDE50_VEIL
            } else {
                FAM_HIDE35_VEIL
            };
            let veil = pack_mod(side, fam, 0, 65, 0, FLG_FM_VEILED);
            out.push((1.0, st.with_replaced(idx, veil)));
        }
        ACT_UNVEIL_FM => {
            let mut fm_mods = [0u64; 6];
            let mut fm_cnt = 0usize;
            let mut base = CraftState::empty();
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FM_VEILED) != 0 {
                    fm_mods[fm_cnt] = m;
                    fm_cnt += 1;
                } else {
                    base = base.with_added(m);
                }
            }
            if fm_cnt == 0 {
                return;
            }
            let mut cur: Vec<(f64, CraftState)> = vec![(1.0, base)];
            let mut nxt: Vec<(f64, CraftState)> = Vec::new();
            for &vm in fm_mods.iter().take(fm_cnt) {
                nxt.clear();
                let vfam = mod_fam(vm);
                if vfam == FAM_ELDRA_VEIL {
                    let p_hit = if meta.slot_id == SLOT_BOOTS {
                        2.0 / 3.0
                    } else {
                        0.40
                    };
                    let t_good = pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC);
                    let t_other = pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC);
                    for &(p0, s0) in &cur {
                        add_trans(&mut nxt, p0 * p_hit, s0.with_added(t_good));
                        add_trans(&mut nxt, p0 * (1.0 - p_hit), s0.with_added(t_other));
                    }
                } else if mod_side(vm) == 1 {
                    let mi = if vfam == FAM_HIDE50_VEIL { 50 } else { 35 };
                    for &(p0, s0) in &cur {
                        let sblk = s0.suffix_blocked_mask();
                        pools.suffix_outcomes(mi, sblk, true, pbuf);
                        for &(dp, tok) in pbuf.iter() {
                            add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                        }
                    }
                } else {
                    let mi = if vfam == FAM_HIDE50_VEIL { 50 } else { 35 };
                    for &(p0, s0) in &cur {
                        let blk = s0.prefix_blocked_mask();
                        pools.prefix_outcomes(mi, blk, true, pbuf);
                        for &(dp, tok) in pbuf.iter() {
                            add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                        }
                    }
                }
                std::mem::swap(&mut cur, &mut nxt);
            }
            for (p, s) in cur {
                add_trans(out, p, s);
            }
        }
        ACT_RIB_P => {
            let veil = pack_mod(0, FAM_DESEC_VEIL_P, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            out.push((1.0, st.with_added(veil)));
        }
        ACT_RIB_S => {
            let veil = pack_mod(1, FAM_DESEC_VEIL, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (_, open_s) = st.open_ps(meta.slot_id);
            if open_s > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 1 && (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, veil));
            }
        }
        ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO => {
            let mut v_idx: i8 = -1;
            for i in 0..(st.len as usize) {
                if (mod_flags(st.mods[i]) & FLG_VEILED) != 0 {
                    v_idx = i as i8;
                    break;
                }
            }
            if v_idx < 0 {
                return;
            }
            let vm = st.mods[v_idx as usize];
            let base = st.with_removed(v_idx as usize);
            let is_echo = act.kind == ACT_UNVEIL_ECHO;
            if mod_side(vm) == 0 {
                if meta.slot_id == SLOT_FOCUS {
                    let ph = if is_echo { 0.265 } else { 0.143 };
                    add_trans(
                        out,
                        ph,
                        base.with_added(pack_mod(0, FAM_MINION, 1, 65, 1, FLG_DESEC)),
                    );
                    add_trans(
                        out,
                        1.0 - ph,
                        base.with_added(pack_mod(0, FAM_DEAD_P, 4, 65, 0, FLG_DESEC)),
                    );
                } else if meta.slot_id == SLOT_WAND || meta.slot_id == SLOT_STAFF {
                    let ph = if is_echo { 0.48 } else { 0.28 };
                    add_trans(
                        out,
                        ph,
                        base.with_added(pack_mod(0, FAM_SPELL_DMG, 1, 65, 65, FLG_DESEC)),
                    );
                    add_trans(
                        out,
                        1.0 - ph,
                        base.with_added(pack_mod(0, FAM_DEAD_P, 4, 65, 0, FLG_DESEC)),
                    );
                } else if cat == CAT_WEAPON || cat == CAT_QUIVER {
                    let ph = if is_echo { 0.45 } else { 0.25 };
                    add_trans(
                        out,
                        ph,
                        base.with_added(pack_mod(0, FAM_PHYS_PCT, 1, 65, 70, FLG_DESEC)),
                    );
                    add_trans(
                        out,
                        1.0 - ph,
                        base.with_added(pack_mod(0, FAM_DEAD_P, 4, 65, 0, FLG_DESEC)),
                    );
                } else if cat == CAT_ARMOUR && meta.base_es > 0 {
                    let p_flat = if is_echo { 0.72 } else { 0.52 };
                    let p_hyb = if is_echo { 0.20 } else { 0.28 };
                    let fv = if meta.slot_id == SLOT_HELMET || meta.slot_id == SLOT_BODY {
                        62
                    } else {
                        48
                    };
                    add_trans(
                        out,
                        p_flat,
                        base.with_added(pack_mod(0, FAM_FLAT_ES, 1, 65, fv, FLG_DESEC)),
                    );
                    add_trans(
                        out,
                        p_hyb,
                        base.with_added(pack_mod(0, FAM_HYB_STUN, 1, 65, 36, FLG_DESEC)),
                    );
                    add_trans(
                        out,
                        (1.0 - p_flat - p_hyb).max(0.02),
                        base.with_added(pack_mod(0, FAM_DEAD_P, 4, 65, 0, FLG_DESEC)),
                    );
                } else {
                    let ph = if is_echo { 0.45 } else { 0.25 };
                    add_trans(
                        out,
                        ph,
                        base.with_added(pack_mod(0, FAM_GOOD_LIFE, 1, 65, 95, FLG_DESEC)),
                    );
                    add_trans(
                        out,
                        1.0 - ph,
                        base.with_added(pack_mod(0, FAM_DEAD_P, 4, 65, 0, FLG_DESEC)),
                    );
                }
            } else if meta.slot_id == SLOT_HELMET {
                let ph = if is_echo { 0.160 } else { 0.083 };
                add_trans(
                    out,
                    ph,
                    base.with_added(pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.30,
                    base.with_added(pack_mod(1, FAM_DESEC_RES_T1, 1, 65, 40, FLG_DESEC)),
                );
                add_trans(
                    out,
                    (0.70 - ph).max(0.01),
                    base.with_added(pack_mod(1, FAM_DEAD_S, 4, 65, 0, FLG_DESEC)),
                );
            } else if cat == CAT_WEAPON || cat == CAT_QUIVER {
                let ph = if is_echo { 0.52 } else { 0.30 };
                let pc = if is_echo { 0.30 } else { 0.20 };
                add_trans(
                    out,
                    ph,
                    base.with_added(pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_DESEC)),
                );
                add_trans(
                    out,
                    pc,
                    base.with_added(pack_mod(1, FAM_CRIT_MULTI, 1, 65, 30, FLG_DESEC)),
                );
                add_trans(
                    out,
                    (1.0 - ph - pc).max(0.02),
                    base.with_added(pack_mod(1, FAM_DEAD_S, 4, 65, 0, FLG_DESEC)),
                );
            } else if meta.ilvl < 55 {
                let pr_res = if is_echo { 0.45 } else { 0.25 };
                add_trans(
                    out,
                    pr_res,
                    base.with_added(pack_mod(1, FAM_GOOD_RES, 4, meta.ilvl, 22, FLG_DESEC)),
                );
                add_trans(
                    out,
                    1.0 - pr_res,
                    base.with_added(pack_mod(1, FAM_DEAD_S, 4, meta.ilvl, 0, FLG_DESEC)),
                );
            } else if !is_echo {
                add_trans(
                    out,
                    0.32,
                    base.with_added(pack_mod(1, FAM_DESEC_RES_T1, 1, 65, 42, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.20,
                    base.with_added(pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.35,
                    base.with_added(pack_mod(1, FAM_DESEC_S, 1, 65, 16, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.13,
                    base.with_added(pack_mod(1, FAM_DEAD_S, 4, 65, 0, FLG_DESEC)),
                );
            } else {
                add_trans(
                    out,
                    0.54,
                    base.with_added(pack_mod(1, FAM_DESEC_RES_T1, 1, 65, 42, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.26,
                    base.with_added(pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.18,
                    base.with_added(pack_mod(1, FAM_DESEC_S, 1, 65, 16, FLG_DESEC)),
                );
                add_trans(
                    out,
                    0.02,
                    base.with_added(pack_mod(1, FAM_DEAD_S, 4, 65, 0, FLG_DESEC)),
                );
            }
        }
        ACT_WHITTLE_G | ACT_WHITTLE_P => {
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) > 0 && mod_ilvl(m) < lo_i {
                    lo_i = mod_ilvl(m);
                }
            }
            if lo_i == 255 {
                return;
            }
            let mut lo_idxs = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) == lo_i {
                    lo_idxs[cnt] = i;
                    cnt += 1;
                }
            }
            let p_rem = 1.0 / (cnt as f64);
            for &idx in lo_idxs.iter().take(cnt) {
                let tmp = st.with_removed(idx);
                let (op, os) = tmp.open_ps(meta.slot_id);
                let p_open = op > 0;
                let s_open = os > 0;
                let p_share = if p_open && !s_open {
                    1.0
                } else if s_open && !p_open {
                    0.0
                } else {
                    0.35
                };
                if p_share > 0.0 {
                    let blk = tmp.prefix_blocked_mask();
                    pools.prefix_outcomes(min_i, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * p_share * pr, tmp.with_added(tok));
                    }
                }
                if 1.0 - p_share > 0.0 {
                    let sblk = tmp.suffix_blocked_mask();
                    pools.suffix_outcomes(min_i, sblk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * (1.0 - p_share) * pr, tmp.with_added(tok));
                    }
                }
            }
        }
        ACT_OMEN_LIGHT => {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_DESEC) != 0 && (mod_flags(m) & FLG_FRAC) == 0 {
                    out.push((1.0, st.with_removed(i)));
                    return;
                }
            }
        }
        ACT_ERASURE_P | ACT_ERASURE_S => {
            let target_side = if act.kind == ACT_ERASURE_P { 0u8 } else { 1u8 };
            let mut idxs = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == target_side && (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let p_rem = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                let tmp = st.with_removed(idx);
                let (op, os) = tmp.open_ps(meta.slot_id);
                let p_open = op > 0;
                let s_open = os > 0;
                let p_share = if p_open && !s_open {
                    1.0
                } else if s_open && !p_open {
                    0.0
                } else {
                    0.35
                };
                if p_share > 0.0 {
                    let blk = tmp.prefix_blocked_mask();
                    pools.prefix_outcomes(35, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * p_share * pr, tmp.with_added(tok));
                    }
                }
                if 1.0 - p_share > 0.0 {
                    let sblk = tmp.suffix_blocked_mask();
                    pools.suffix_outcomes(35, sblk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * (1.0 - p_share) * pr, tmp.with_added(tok));
                    }
                }
            }
        }
        ACT_PE_BATTLE => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            let fam = if meta.slot_id == SLOT_BOW || meta.slot_id == SLOT_CROSSBOW {
                FAM_PROJ_LVL
            } else {
                FAM_MELEE_LVL
            };
            let lvl = if meta.slot_id == SLOT_SPEAR { 2 } else { 3 };
            let tok = pack_mod(1, fam, 1, 1, lvl, FLG_CRAFTED);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, tok));
            }
        }
        ACT_SOV_ALLOY => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            let tok = pack_mod(1, FAM_HORROR, 1, 1, 25, FLG_CRAFTED);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, tok));
            }
        }
        ACT_UPGRADE_FM => {
            if act.target_idx < 0 || (act.target_idx as usize) >= (st.len as usize) {
                return;
            }
            let idx = act.target_idx as usize;
            let m = st.mods[idx];
            let f = mod_fam(m);
            let side = mod_side(m);
            let new_t = mod_tier(m).saturating_sub(1).max(1);
            let old_v = mod_val(m);
            let new_v = match f {
                FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL => {
                    old_v.saturating_add(1).min(5)
                }
                FAM_GOOD_SPIRIT => old_v.saturating_add(6).min(50),
                _ => ((old_v as f64) * 1.18).round() as u16,
            };
            let new_flg = (mod_flags(m) & !(FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) | FLG_FRAC;
            let upg = pack_mod(side, f, new_t, mod_ilvl(m).max(45), new_v, new_flg);
            out.push((1.0, st.with_replaced(idx, upg)));
        }
        ACT_AUGMENT => {
            let (p_cnt, s_cnt) = st.count_ps();
            if p_cnt < 1 {
                let blk = st.prefix_blocked_mask();
                pools.prefix_outcomes(0, blk, false, pbuf);
                for &(pr, tok) in pbuf.iter() {
                    add_trans(out, pr, st.with_added(tok));
                }
            } else if s_cnt < 1 {
                let sblk = st.suffix_blocked_mask();
                pools.suffix_outcomes(0, sblk, false, pbuf);
                for &(pr, tok) in pbuf.iter() {
                    add_trans(out, pr, st.with_added(tok));
                }
            } else {
                out.push((1.0, *st));
            }
        }
        ACT_REGAL => {
            let rare = st.as_rare();
            let blk = rare.prefix_blocked_mask();
            let sblk = rare.suffix_blocked_mask();
            pools.prefix_outcomes(min_i, blk, false, pbuf);
            pools.suffix_outcomes(min_i, sblk, false, pbuf2);
            let p_share = if !pbuf.is_empty() && !pbuf2.is_empty() {
                0.50
            } else if !pbuf.is_empty() {
                1.0
            } else {
                0.0
            };
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, p_share * pr, rare.with_added(tok));
            }
            for &(pr, tok) in pbuf2.iter() {
                add_trans(out, (1.0 - p_share) * pr, rare.with_added(tok));
            }
        }
        ACT_G_ESSENCE => {
            let rare = st.as_rare();
            let tok = if is_martial_weapon(meta.slot_id) {
                pack_mod(1, FAM_ATK_SPEED, 2, 50, 18, 0)
            } else if matches!(meta.slot_id, SLOT_WAND | SLOT_STAFF | SLOT_SCEPTRE) {
                pack_mod(1, FAM_CAST_SPEED, 2, 50, 24, 0)
            } else {
                pack_mod(1, FAM_GOOD_RARITY, 2, 50, 22, 0)
            };
            out.push((1.0, rare.with_added(tok)));
        }
        ACT_CATALYSE_P => {
            let blk = st.prefix_blocked_mask();
            pools.prefix_outcomes_catalysed(35, blk, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, st.with_added(tok));
            }
        }
        ACT_CATALYSE_S => {
            let sblk = st.suffix_blocked_mask();
            pools.suffix_outcomes_catalysed(35, sblk, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, st.with_added(tok));
            }
        }
        ACT_PE_SORCERY => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            let lvl = if meta.slot_id == SLOT_STAFF { 4 } else { 3 };
            let tok = pack_mod(0, FAM_SPELL_LVL, 1, 1, lvl, FLG_CRAFTED);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, tok));
            }
        }
        _ => {}
    }
}

// =========================================================================
// Canonical MDP Abstraction & True 1c Chaos Transitions
// =========================================================================
#[inline]
fn abstract_mod(m: u64, collapse_s_ilvl: bool) -> u64 {
    let flg = mod_flags(m);
    if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
        return m;
    }
    let f = mod_fam(m);
    if mod_side(m) == 0 {
        if f <= FAM_MINION
            || f == FAM_HORROR
            || f == FAM_ELDRA_S
            || f == FAM_DESEC_CB
            || (FAM_FLAT_EV..=FAM_GOOD_RARITY).contains(&f)
        {
            if f == FAM_FLAT_ES && mod_tier(m) >= 5 {
                let il = if mod_ilvl(m) < 20 { 8 } else { 35 };
                return pack_mod(0, FAM_FLAT_ES, 6, il, mod_val(m), flg);
            }
            return m;
        }
        let il = if mod_ilvl(m) < 45 { 35 } else { 60 };
        return pack_mod(0, FAM_DEAD_P, 4, il, 0, flg);
    }
    if f == FAM_MINION
        || (FAM_HORROR..=FAM_GOOD_INT).contains(&f)
        || (FAM_GOOD_LIFE..=FAM_GOOD_RARITY).contains(&f)
    {
        if collapse_s_ilvl && (flg & FLG_FRAC) == 0 && f != FAM_HORROR {
            return pack_mod(1, f, mod_tier(m), 55, mod_val(m), flg);
        }
        return m;
    }
    let il = if collapse_s_ilvl && (flg & FLG_FRAC) == 0 {
        55
    } else if mod_ilvl(m) < 40 {
        25
    } else {
        55
    };
    pack_mod(1, FAM_DEAD_S, 4, il, 0, flg)
}

#[inline]
pub fn abstract_state(st: &CraftState) -> CraftState {
    let mut has_whittle_p = false;
    let n = st.len as usize;
    for i in 0..n {
        let m = st.mods[i];
        if mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) == 0 && !mod_is_good(m) {
            let il = mod_ilvl(m);
            if (30..=55).contains(&il) {
                has_whittle_p = true;
                break;
            }
        }
    }
    let collapse = !has_whittle_p;
    let mut ns = CraftState::empty();
    ns.len = st.len;
    ns.is_magic = st.is_magic;
    for i in 0..n {
        ns.mods[i] = abstract_mod(st.mods[i], collapse);
    }
    ns.sort_in_place();
    ns
}

fn mdp_legal_actions(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    is_root: bool,
    out: &mut Vec<Action>,
) {
    legal_actions(st, meta, pr, out);
    if st.is_magic {
        return;
    }
    out.retain(|a| a.kind != ACT_CHAOS_LOOP);

    let (open_p, open_s) = st.open_ps(meta.slot_id);
    let flg = st.flags_union();
    let fractured = (flg & FLG_FRAC) != 0;
    let has_v = (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0;

    let mut has_35 = false;
    let mut has_30 = false;
    let mut good_es = 0u8;
    let mut has_dead_p = false;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if mod_side(m) == 0 {
            let f = mod_fam(m);
            if f == FAM_MS {
                if mod_val(m) >= 35 {
                    has_35 = true;
                } else if mod_val(m) == 30 {
                    has_30 = true;
                }
            } else if mod_is_es_prefix(m) {
                if mod_tier(m) <= 3 {
                    good_es += 1;
                }
            } else {
                has_dead_p = true;
            }
        }
    }

    if meta.slot_id == SLOT_BOOTS && meta.sockets >= 2 && meta.ilvl >= 82 && meta.base_es >= 50 {
        if !fractured && !has_35 && !has_v {
            out.retain(|a| match a.kind {
                ACT_STOP | ACT_ANNUL => true,
                ACT_WHITTLE_P | ACT_WHITTLE_G | ACT_HIDE_35 | ACT_HIDE_50 => good_es >= 2,
                ACT_EXALT_P | ACT_EXALT_P2 => is_root && has_30,
                _ => false,
            });
        }
        if has_35 && st.len >= 4 && !is_root {
            out.retain(|a| a.kind != ACT_ANNUL);
        }
        if !is_root {
            if has_35 && open_p > 0 {
                out.retain(|a| {
                    a.kind != ACT_EXALT_S && a.kind != ACT_EXALT_S2 && a.kind != ACT_RIB_S
                });
            }
            if has_35 && open_p == 2 {
                out.retain(|a| !(a.kind == ACT_EXALT_P2 && !a.grade_perfect));
            }
            if has_35 && open_p == 0 && open_s >= 2 && !has_dead_p {
                out.retain(|a| !(a.kind == ACT_EXALT_S2 && a.grade_perfect));
            }
        }
    }

    if !is_root {
        if open_p >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_P);
        }
        if open_s >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_S);
        }
    }

    let mut unfrac_cnt = 0u8;
    for i in 0..(st.len as usize) {
        if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
            unfrac_cnt += 1;
        }
    }
    if !has_v
        && st.len >= 1
        && ((!fractured && (st.len == 1 || (!has_35 && st.len <= 2)))
            || (fractured && unfrac_cnt == 1))
    {
        out.push(Action {
            kind: ACT_CHAOS_1C,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 1.0 / pr.cpd.max(1.0),
        });
    }
}

struct MdpScratch {
    pbuf: Vec<(f64, u64)>,
    pbuf2: Vec<(f64, u64)>,
    raw: Vec<(f64, CraftState)>,
}

fn mdp_transitions(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: &ModPools,
    scratch: &mut MdpScratch,
    out: &mut Vec<(f64, CraftState)>,
) {
    out.clear();
    if act.kind == ACT_CHAOS_1C {
        let mut unfrac = [0usize; 6];
        let mut cnt = 0usize;
        for i in 0..(st.len as usize) {
            if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_FM_VEILED)) == 0 {
                unfrac[cnt] = i;
                cnt += 1;
            }
        }
        if cnt == 0 {
            return;
        }
        let p_rem = 1.0 / (cnt as f64);
        for &idx in unfrac.iter().take(cnt) {
            let tmp = st.with_removed(idx);
            let (op, os) = tmp.open_ps(meta.slot_id);
            let p_open = op > 0;
            let s_open = os > 0;
            let blk = tmp.prefix_blocked_mask();
            let mut p_tot = 0.0f64;
            if p_open {
                for e in &pools.p0 {
                    let fam = mod_fam(e.mod_u64);
                    if fam == FAM_DEAD_P || (blk & (1u64 << fam)) == 0 {
                        p_tot += e.weight;
                    }
                }
            }
            let s_tot = if s_open { pools.s0_tot_weight } else { 0.0 };
            let tot = p_tot + s_tot;
            if tot <= 0.0 {
                continue;
            }
            if p_tot > 0.0 {
                let ps = p_tot / tot;
                pools.prefix_outcomes(0, blk, false, &mut scratch.pbuf);
                for &(pr, tok) in &scratch.pbuf {
                    let ans = abstract_state(&tmp.with_added(tok));
                    add_trans(out, p_rem * ps * pr, ans);
                }
            }
            if s_tot > 0.0 {
                let ss = s_tot / tot;
                let sblk = tmp.suffix_blocked_mask();
                pools.suffix_outcomes(0, sblk, false, &mut scratch.pbuf);
                for &(pr, tok) in &scratch.pbuf {
                    let ans = abstract_state(&tmp.with_added(tok));
                    add_trans(out, p_rem * ss * pr, ans);
                }
            }
        }
        return;
    }

    transitions(
        st,
        act,
        meta,
        pools,
        &mut scratch.pbuf,
        &mut scratch.pbuf2,
        &mut scratch.raw,
    );
    for &(p, ns) in &scratch.raw {
        let ans = abstract_state(&ns);
        add_trans(out, p, ans);
    }
    if matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) && out.len() > 24 {
        let mut kept_sum = 0.0f64;
        out.retain(|&(p, _)| {
            if p >= 0.004 {
                kept_sum += p;
                true
            } else {
                false
            }
        });
        if kept_sum > 0.0 {
            let inv = 1.0 / kept_sum;
            for item in out.iter_mut() {
                item.0 *= inv;
            }
        }
    }
}

// =========================================================================
// Universal 128-Bit Non-Associative Feature Hash + Engine 1: Memoized Depth-N Expectimax
// =========================================================================
#[inline]
pub(crate) fn eval_feature_hash(st: &CraftState, meta: &ItemMeta) -> (u64, u64) {
    if st.is_chaos_cont() {
        return (
            (1u64 << 63) | (mod_val(st.mods[0]) as u64),
            0xdeadbeefcafebabe,
        );
    }
    let x = build_feature_vec(st, meta);
    let flg = (st.flags_union() & FLG_FRAC) as u64;
    let mut h1: u64 = 0x243f6a8885a308d3u64 ^ flg.wrapping_mul(0x517cc1b727220a95);
    let mut h2: u64 = 0x13198a2e03707344u64 ^ flg.wrapping_mul(0x94d049bb133111eb);
    for (i, &val) in x.iter().enumerate().take(N_FEATURES) {
        let bits = (val as i64) as u64;
        if bits != 0 {
            let mut z = bits
                .wrapping_add(((i as u64).wrapping_add(1)).wrapping_mul(0x9e3779b97f4a7c15));
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^= z >> 31;
            h1 = (h1.rotate_left(11) ^ z).wrapping_mul(0x517cc1b727220a95);
            h2 = (h2.rotate_left(17)
                ^ z.wrapping_add((i as u64).wrapping_mul(0xbf58476d1ce4e5b9)))
            .wrapping_mul(0x9e3779b97f4a7c15);
        }
    }
    (h1 ^ (h1 >> 32), h2 ^ (h2 >> 32))
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct ExpKey {
    st: CraftState,
    d: u8,
}

impl ExpKey {
    #[inline]
    fn hash(&self) -> u64 {
        (self.st.fx_hash() ^ ((self.d as u64).wrapping_mul(0x9e3779b97f4a7c15)))
            .wrapping_mul(0x517cc1b727220a95)
    }
}

struct ExpectimaxEngine<'a> {
    meta: ItemMeta,
    pr: SolverPrices,
    pools: &'a ModPools,
    bank: Option<&'a GbdtBank>,
    eval_cache: FastMap<(u64, u64), f64>,
    memo: FastMap<ExpKey, (f64, Action)>,
}

impl<'a> ExpectimaxEngine<'a> {
    #[inline]
    fn eval_q50(&mut self, st: &CraftState) -> f64 {
        let fh = eval_feature_hash(st, &self.meta);
        if let Some(&v) = self.eval_cache.get(fh, fh.0) {
            return v;
        }
        let (_, p50) = eval_state_quantiles(st, &self.meta, self.bank);
        self.eval_cache.insert(fh, fh.0, p50, |k| k.0);
        p50
    }

    fn solve(&mut self, st: CraftState, d: u8) -> (f64, Action) {
        let stop_act = Action::stop();
        if d == 0 || st.is_chaos_cont() {
            return (self.eval_q50(&st), stop_act);
        }
        let ek = ExpKey { st, d };
        let eh = ek.hash();
        if let Some(&res) = self.memo.get(ek, eh) {
            return res;
        }

        let mut best_v = self.eval_q50(&st);
        let mut best_a = stop_act;

        let mut acts = Vec::with_capacity(20);
        legal_actions(&st, &self.meta, &self.pr, &mut acts);

        let (op, os) = st.open_ps(self.meta.slot_id);
        if self.meta.slot_id == SLOT_BOOTS
            && self.meta.sockets >= 2
            && self.meta.ilvl >= 82
            && self.meta.base_es >= 50
        {
            let mut has_35 = false;
            let mut good_es = 0u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 0 {
                    if mod_fam(m) == FAM_MS && mod_val(m) >= 35 {
                        has_35 = true;
                    } else if mod_is_es_prefix(m) && mod_tier(m) <= 3 {
                        good_es += 1;
                    }
                }
            }
            let flg = st.flags_union();
            if (flg & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0 && !has_35 && good_es < 2 {
                acts.retain(|a| {
                    a.kind == ACT_STOP || a.kind == ACT_ANNUL || a.kind == ACT_CHAOS_LOOP
                });
            }
            if has_35 && st.len >= 4 {
                acts.retain(|a| a.kind != ACT_ANNUL);
            }
        }
        if op >= 2 {
            acts.retain(|a| a.kind != ACT_EXALT_P);
        }
        if os >= 2 {
            acts.retain(|a| a.kind != ACT_EXALT_S);
        }

        let mut pbuf = Vec::with_capacity(28);
        let mut pbuf2 = Vec::with_capacity(28);
        let mut trans = Vec::with_capacity(64);

        for act in acts {
            if act.kind == ACT_STOP {
                continue;
            }
            transitions(
                &st, &act, &self.meta, self.pools, &mut pbuf, &mut pbuf2, &mut trans,
            );
            if trans.is_empty() {
                continue;
            }
            let next_d = if matches!(act.kind, ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO | ACT_UNVEIL_FM)
            {
                d
            } else {
                d - 1
            };
            let mut ev = -act.cost_d;
            if next_d == 0 {
                for &(pr, ns) in &trans {
                    ev += pr * self.eval_q50(&ns);
                }
            } else {
                for &(pr, ns) in &trans {
                    let (sv, _) = self.solve(ns, next_d);
                    ev += pr * sv;
                }
            }
            if ev > best_v + 1e-6 {
                best_v = ev;
                best_a = act;
            }
        }

        self.memo.insert(ek, eh, (best_v, best_a), |k| k.hash());
        (best_v, best_a)
    }
}

pub fn run_expectimax(
    root: CraftState,
    meta: ItemMeta,
    pr: SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    depth: u8,
) -> ExpectimaxOutput {
    let t0 = std::time::Instant::now();
    let mut eng = ExpectimaxEngine {
        meta,
        pr,
        pools,
        bank,
        eval_cache: FastMap::with_capacity(4096, (u64::MAX, u64::MAX), 0.0),
        memo: FastMap::with_capacity(
            16384,
            ExpKey {
                st: CraftState::empty(),
                d: 255,
            },
            (0.0, Action::stop()),
        ),
    };

    let (cur_q30, cur_q50) = eval_state_quantiles(&root, &meta, bank);
    let cur_val = cur_q50;

    let mut root_acts = Vec::with_capacity(22);
    legal_actions(&root, &meta, &pr, &mut root_acts);

    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(64);
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(root_acts.len());

    for act in root_acts {
        let lbl = action_label(&root, &act, &meta, &pr);
        let kstr = action_kind_str(act.kind).to_string();
        if act.kind == ACT_STOP {
            ranked.push(RawRankedLine {
                action: lbl,
                kind: kstr,
                cost_d: 0.0,
                ev_d: cur_val,
                floor_ev_d: Some(cur_q30),
                gain_d: 0.0,
                exp_total_spend_d: None,
                std_d: None,
                outcomes: vec![ActionOutcome {
                    prob: 1.0,
                    label: "Outcome #1".into(),
                    es_proj: projected_es(
                        &root,
                        &meta,
                        meta.sockets >= 2 && (root.has_horror() || meta.is_breach_ring),
                    ),
                    ev_from_here_d: cur_val,
                    next_best: "STOP".into(),
                }],
            });
            continue;
        }
        transitions(
            &root, &act, &meta, pools, &mut pbuf, &mut pbuf2, &mut trans,
        );
        if trans.is_empty() {
            continue;
        }
        trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
        let mut ev = -act.cost_d;
        let mut outs = Vec::with_capacity(trans.len().min(6));
        for &(p, ns) in &trans {
            let (sv, sa) = eng.solve(ns, depth.saturating_sub(1));
            ev += p * sv;
            if outs.len() < 6 {
                let nb = if sa.kind == ACT_STOP {
                    "STOP".to_string()
                } else {
                    action_label(&ns, &sa, &meta, &pr)
                };
                outs.push(ActionOutcome {
                    prob: (p * 10000.0).round() * 0.0001,
                    label: format!("Outcome #{}", outs.len() + 1),
                    es_proj: projected_es(
                        &ns,
                        &meta,
                        meta.sockets >= 2 && (ns.has_horror() || meta.is_breach_ring),
                    ),
                    ev_from_here_d: (sv * 100.0).round() * 0.01,
                    next_best: nb,
                });
            }
        }
        ranked.push(RawRankedLine {
            action: lbl,
            kind: kstr,
            cost_d: (act.cost_d * 100.0).round() * 0.01,
            ev_d: (ev * 100.0).round() * 0.01,
            floor_ev_d: None,
            gain_d: ((ev - cur_val) * 100.0).round() * 0.01,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: outs,
        });
    }

    ranked.sort_by(|a, b| b.ev_d.partial_cmp(&a.ev_d).unwrap_or(Ordering::Equal));
    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01;

    ExpectimaxOutput {
        engine: "Rust Expectimax (20-Slot) + Monotonic Quantile GBDT".into(),
        current_value_d: cur_val,
        current_floor_q30_d: cur_q30,
        current_median_q50_d: cur_q50,
        depth,
        states_evaluated: eng.memo.len(),
        elapsed_ms,
        ranked_lines: ranked,
    }
}

// =========================================================================
// Engine 2: Native Rust Infinite-Horizon Howard Policy Iteration (BiCGSTAB + xoshiro256**)
// =========================================================================
type ActionEdges = (Action, Vec<(f64, usize)>);
type PolicyAdj = [Vec<ActionEdges>];

fn solve_linear_policy(n: usize, adj: &PolicyAdj, pol_idx: &[usize], rhs: &[f64], x: &mut [f64]) {
    let mut inv_d = vec![1.0f64; n];
    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        if act.kind != ACT_STOP && !edges.is_empty() {
            let mut p_self = 0.0f64;
            for &(p, ns) in edges {
                if ns == s {
                    p_self += p;
                }
            }
            inv_d[s] = 1.0 / (1.0 - p_self).max(1e-9);
        }
    }

    let matvec = |v: &[f64], out: &mut [f64]| {
        for s in 0..n {
            let (act, ref edges) = adj[s][pol_idx[s]];
            if act.kind == ACT_STOP || edges.is_empty() {
                out[s] = v[s];
            } else {
                let mut acc = v[s];
                for &(p, ns) in edges {
                    acc -= p * v[ns];
                }
                out[s] = acc;
            }
        }
    };

    let mut r = vec![0.0f64; n];
    let mut ax = vec![0.0f64; n];
    matvec(x, &mut ax);
    let mut norm_b = 0.0f64;
    for s in 0..n {
        r[s] = rhs[s] - ax[s];
        norm_b += rhs[s] * rhs[s];
    }
    let tol = 1e-10 * norm_b.sqrt().max(1.0);
    let r_hat = r.clone();

    let mut p = vec![0.0f64; n];
    let mut v = vec![0.0f64; n];
    let mut y = vec![0.0f64; n];
    let mut z = vec![0.0f64; n];
    let mut s_vec = vec![0.0f64; n];
    let mut t = vec![0.0f64; n];

    let mut rho_old = 1.0f64;
    let mut alpha = 1.0f64;
    let mut omega = 1.0f64;
    let mut converged = false;

    for _ in 0..250 {
        let r_norm: f64 = r.iter().map(|&rv| rv * rv).sum();
        if r_norm.sqrt() <= tol {
            converged = true;
            break;
        }
        let rho: f64 = r_hat.iter().zip(r.iter()).map(|(&a, &b)| a * b).sum();
        if rho.abs() < 1e-30 || omega.abs() < 1e-30 {
            break;
        }

        let beta = (rho / rho_old) * (alpha / omega);
        for i in 0..n {
            p[i] = r[i] + beta * (p[i] - omega * v[i]);
            y[i] = inv_d[i] * p[i];
        }
        matvec(&y, &mut v);

        let denom: f64 = r_hat.iter().zip(v.iter()).map(|(&a, &b)| a * b).sum();
        if denom.abs() < 1e-30 {
            break;
        }
        alpha = rho / denom;

        let mut s_norm = 0.0f64;
        for i in 0..n {
            s_vec[i] = r[i] - alpha * v[i];
            s_norm += s_vec[i] * s_vec[i];
        }
        if s_norm.sqrt() <= tol {
            for i in 0..n {
                x[i] += alpha * y[i];
            }
            converged = true;
            break;
        }

        for i in 0..n {
            z[i] = inv_d[i] * s_vec[i];
        }
        matvec(&z, &mut t);

        let mut tt = 0.0f64;
        let mut ts = 0.0f64;
        for i in 0..n {
            tt += t[i] * t[i];
            ts += t[i] * s_vec[i];
        }
        if tt.abs() < 1e-30 {
            break;
        }
        omega = ts / tt;

        for i in 0..n {
            x[i] += alpha * y[i] + omega * z[i];
            r[i] = s_vec[i] - omega * t[i];
        }
        rho_old = rho;
    }

    if !converged {
        for _ in 0..3000 {
            let mut max_d = 0.0f64;
            for s in 0..n {
                let (act, ref edges) = adj[s][pol_idx[s]];
                let new_v = if act.kind == ACT_STOP || edges.is_empty() {
                    rhs[s]
                } else {
                    let mut acc = rhs[s];
                    for &(p, ns) in edges {
                        if ns != s {
                            acc += p * x[ns];
                        }
                    }
                    acc * inv_d[s]
                };
                let diff = (new_v - x[s]).abs();
                if diff > max_d {
                    max_d = diff;
                }
                x[s] = new_v;
            }
            if max_d < 1e-9 {
                break;
            }
        }
    }
}

struct Xoshiro256 {
    s: [u64; 4],
}

impl Xoshiro256 {
    fn new(seed: u64) -> Self {
        let mut z = seed;
        let mut splitmix = || {
            z = z.wrapping_add(0x9e3779b97f4a7c15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
            x ^ (x >> 31)
        };
        Self {
            s: [splitmix(), splitmix(), splitmix(), splitmix()],
        }
    }

    #[inline]
    fn next_f64(&mut self) -> f64 {
        let res = (self.s[1].wrapping_mul(5)).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        ((res >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_mdp(
    root: CraftState,
    meta: ItemMeta,
    pr: SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    max_states: usize,
    max_iters: usize,
    rollout_trials: usize,
) -> MdpSummary {
    let t0 = std::time::Instant::now();
    let max_states = max_states.max(1);
    let r0 = abstract_state(&root);

    let mut states: Vec<CraftState> = Vec::with_capacity(max_states);
    states.push(r0);
    let mut idx_of: FastMap<CraftState, usize> =
        FastMap::with_capacity(max_states, CraftState::empty(), 0);
    idx_of.insert(r0, r0.fx_hash(), 0, |k| k.fx_hash());
    let mut adj: Vec<Vec<ActionEdges>> = vec![Vec::new(); max_states];
    let mut expanded: Vec<bool> = vec![false; max_states];
    let mut heap: BinaryHeap<(u64, usize)> = BinaryHeap::with_capacity(max_states);
    heap.push((1_000_000_000u64, 0usize));

    let mut acts = Vec::with_capacity(24);
    let mut scratch = MdpScratch {
        pbuf: Vec::with_capacity(28),
        pbuf2: Vec::with_capacity(28),
        raw: Vec::with_capacity(64),
    };
    let mut trans = Vec::with_capacity(64);

    while let Some((mass_u, sid)) = heap.pop() {
        if expanded[sid] {
            continue;
        }
        expanded[sid] = true;
        let st = states[sid];
        mdp_legal_actions(&st, &meta, &pr, sid == 0, &mut acts);
        acts.sort_by_key(|a| match a.kind {
            ACT_STOP
            | ACT_G_ESSENCE
            | ACT_UPGRADE_FM
            | ACT_ANNUL
            | ACT_CHAOS_1C
            | ACT_UNVEIL_FM
            | ACT_UNVEIL_NO_ECHO
            | ACT_HORROR
            | ACT_PE_BATTLE
            | ACT_PE_SORCERY
            | ACT_SOV_ALLOY
            | ACT_ELDRA
            | ACT_RIB_S
            | ACT_RIB_P
            | ACT_OMEN_LIGHT
            | ACT_FRACTURE => 0u8,
            _ => 1u8,
        });
        let mass_f = (mass_u as f64) * 1e-9;
        let mut acts_out: Vec<ActionEdges> = Vec::with_capacity(acts.len());
        for &act in &acts {
            if act.kind == ACT_STOP {
                acts_out.push((act, Vec::new()));
                continue;
            }
            mdp_transitions(&st, &act, &meta, pools, &mut scratch, &mut trans);
            if trans.is_empty() {
                continue;
            }
            let mut edges: Vec<(f64, usize)> = Vec::with_capacity(trans.len());
            let mut overflow = false;
            for &(p, ns) in &trans {
                let nh = ns.fx_hash();
                let nid = if let Some(&id) = idx_of.get(ns, nh) {
                    id
                } else {
                    if states.len() >= max_states {
                        overflow = true;
                        break;
                    }
                    let id = states.len();
                    idx_of.insert(ns, nh, id, |k| k.fx_hash());
                    states.push(ns);
                    let cm = ((mass_f * p * 0.90) * 1e9).round() as u64;
                    heap.push((cm.max(1), id));
                    id
                };
                edges.push((p, nid));
            }
            if !overflow && !edges.is_empty() {
                acts_out.push((act, edges));
            }
        }
        adj[sid] = acts_out;
    }

    let stop_act = Action::stop();
    adj.truncate(states.len());
    for slot in &mut adj {
        if slot.is_empty() {
            slot.push((stop_act, Vec::new()));
        }
    }

    let n = states.len();
    let mut q30_vals = vec![0.0f64; n];
    let mut q50_vals = vec![0.0f64; n];
    let mut eval_cache: FastMap<(u64, u64), (f64, f64)> =
        FastMap::with_capacity(2048, (u64::MAX, u64::MAX), (0.0, 0.0));
    for i in 0..n {
        let fh = eval_feature_hash(&states[i], &meta);
        let (f30, f50) = if let Some(&hit) = eval_cache.get(fh, fh.0) {
            hit
        } else {
            let v = eval_state_quantiles(&states[i], &meta, bank);
            eval_cache.insert(fh, fh.0, v, |k| k.0);
            v
        };
        q30_vals[i] = f30;
        q50_vals[i] = f50;
    }

    let mut pol_idx: Vec<usize> = (0..n)
        .map(|s| {
            adj[s]
                .iter()
                .position(|(a, _)| a.kind == ACT_STOP)
                .unwrap_or(0)
        })
        .collect();
    let mut v = q50_vals.clone();
    let mut rhs = vec![0.0f64; n];
    let mut iters = 0usize;

    for it in 1..=max_iters {
        iters = it;
        let mut changed = 0usize;
        for s in 0..n {
            let cur_ai = pol_idx[s];
            let mut best_ai = cur_ai;
            let cur_q = {
                let (act, ref edges) = adj[s][cur_ai];
                if act.kind == ACT_STOP || edges.is_empty() {
                    q50_vals[s]
                } else {
                    let mut qv = -act.cost_d;
                    for &(p, ns) in edges {
                        qv += p * v[ns];
                    }
                    qv
                }
            };
            let mut best_q = cur_q;
            for (ai, (act, edges)) in adj[s].iter().enumerate() {
                let qv = if act.kind == ACT_STOP || edges.is_empty() {
                    q50_vals[s]
                } else {
                    let mut acc = -act.cost_d;
                    for &(p, ns) in edges {
                        acc += p * v[ns];
                    }
                    acc
                };
                if qv > best_q + 1e-6 {
                    best_q = qv;
                    best_ai = ai;
                }
            }
            if best_ai != cur_ai {
                pol_idx[s] = best_ai;
                changed += 1;
            }
        }
        if changed == 0 {
            break;
        }
        for s in 0..n {
            let (act, ref edges) = adj[s][pol_idx[s]];
            rhs[s] = if act.kind == ACT_STOP || edges.is_empty() {
                q50_vals[s]
            } else {
                -act.cost_d
            };
        }
        solve_linear_policy(n, &adj, &pol_idx, &rhs, &mut v);
    }

    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        rhs[s] = if act.kind == ACT_STOP || edges.is_empty() {
            q50_vals[s]
        } else {
            -act.cost_d
        };
    }
    solve_linear_policy(n, &adj, &pol_idx, &rhs, &mut v);

    let mut c_rhs = vec![0.0f64; n];
    let mut m2_rhs = vec![0.0f64; n];
    let mut fl_rhs = vec![0.0f64; n];
    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        if act.kind == ACT_STOP || edges.is_empty() {
            c_rhs[s] = 0.0;
            m2_rhs[s] = q50_vals[s] * q50_vals[s];
            fl_rhs[s] = q30_vals[s];
        } else {
            let r = -act.cost_d;
            c_rhs[s] = act.cost_d;
            m2_rhs[s] = 2.0 * r * v[s] - r * r;
            fl_rhs[s] = r;
        }
    }
    let mut c_vec = vec![0.0f64; n];
    let mut m2_vec: Vec<f64> = v.iter().map(|&x| x * x).collect();
    let mut v_floor = q30_vals.clone();
    solve_linear_policy(n, &adj, &pol_idx, &c_rhs, &mut c_vec);
    solve_linear_policy(n, &adj, &pol_idx, &m2_rhs, &mut m2_vec);
    solve_linear_policy(n, &adj, &pol_idx, &fl_rhs, &mut v_floor);
    let mut s_std = vec![0.0f64; n];
    for s in 0..n {
        s_std[s] = (m2_vec[s] - v[s] * v[s]).max(0.0).sqrt();
        if v_floor[s] > v[s] {
            v_floor[s] = v[s];
        }
    }

    let rollout = if rollout_trials > 0 {
        let mut rng = Xoshiro256::new(42);
        let mut nets = Vec::with_capacity(rollout_trials);
        let mut spends = Vec::with_capacity(rollout_trials);
        let mut exits = Vec::with_capacity(rollout_trials);
        let mut hit30 = 0usize;
        for _ in 0..rollout_trials {
            let mut cur = 0usize;
            let mut sp = 0.0f64;
            for _ in 0..500 {
                let (act, ref edges) = adj[cur][pol_idx[cur]];
                if act.kind == ACT_STOP || edges.is_empty() {
                    break;
                }
                sp += act.cost_d;
                let u = rng.next_f64();
                let mut acc = 0.0f64;
                let mut nxt = edges[edges.len() - 1].1;
                for &(p, ns) in edges {
                    acc += p;
                    if u <= acc {
                        nxt = ns;
                        break;
                    }
                }
                cur = nxt;
            }
            let ex = q50_vals[cur];
            if ex >= 30.0 {
                hit30 += 1;
            }
            exits.push(ex);
            spends.push(sp);
            nets.push(ex - sp);
        }
        nets.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        spends.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        exits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        let pct = |arr: &[f64], q: f64| -> f64 {
            let idx = (((arr.len() - 1) as f64 * q).round() as usize).min(arr.len() - 1);
            (arr[idx] * 100.0).round() * 0.01
        };
        RiskRollout {
            p10_net_d: pct(&nets, 0.10),
            p50_net_d: pct(&nets, 0.50),
            p90_net_d: pct(&nets, 0.90),
            p50_spend_d: pct(&spends, 0.50),
            p90_spend_d: pct(&spends, 0.90),
            p90_exit_d: pct(&exits, 0.90),
            pct_hit_30d: ((hit30 as f64) * 100.0 / (rollout_trials as f64) * 10.0).round() * 0.1,
        }
    } else {
        RiskRollout {
            p10_net_d: 0.0,
            p50_net_d: 0.0,
            p90_net_d: 0.0,
            p50_spend_d: 0.0,
            p90_spend_d: 0.0,
            p90_exit_d: 0.0,
            pct_hit_30d: 0.0,
        }
    };

    let cur_val = q50_vals[0];
    let cur_floor = q30_vals[0];
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(adj[0].len());
    for (act, edges) in &adj[0] {
        let lbl = action_label(&states[0], act, &meta, &pr);
        let kstr = action_kind_str(act.kind).to_string();
        if act.kind == ACT_STOP || edges.is_empty() {
            ranked.push(RawRankedLine {
                action: lbl,
                kind: "STOP".into(),
                cost_d: 0.0,
                ev_d: cur_val,
                floor_ev_d: Some(cur_floor),
                gain_d: 0.0,
                exp_total_spend_d: Some(0.0),
                std_d: Some(0.0),
                outcomes: vec![ActionOutcome {
                    prob: 1.0,
                    label: "Outcome #1".into(),
                    es_proj: projected_es(
                        &states[0],
                        &meta,
                        meta.sockets >= 2 && (states[0].has_horror() || meta.is_breach_ring),
                    ),
                    ev_from_here_d: cur_val,
                    next_best: "STOP".into(),
                }],
            });
            continue;
        }
        let mut q_ev = -act.cost_d;
        let mut q_fl = -act.cost_d;
        let mut q_sp = act.cost_d;
        let mut pv = 0.0f64;
        let mut m2_after = 0.0f64;
        for &(p, ns) in edges {
            q_ev += p * v[ns];
            q_fl += p * v_floor[ns];
            q_sp += p * c_vec[ns];
            pv += p * v[ns];
            m2_after += p * (s_std[ns] * s_std[ns] + v[ns] * v[ns]);
        }
        let r_s = -act.cost_d;
        let q_std = (r_s * r_s + 2.0 * r_s * pv + m2_after - q_ev * q_ev)
            .max(0.0)
            .sqrt();

        let mut sorted_e = edges.clone();
        sorted_e.sort_by(|a, b| v[b.1].partial_cmp(&v[a.1]).unwrap_or(Ordering::Equal));
        let mut outs = Vec::with_capacity(6);
        for &(p, ns) in sorted_e.iter().take(6) {
            let nb_act = &adj[ns][pol_idx[ns]].0;
            let nb = if nb_act.kind == ACT_STOP {
                "STOP".to_string()
            } else {
                action_label(&states[ns], nb_act, &meta, &pr)
            };
            outs.push(ActionOutcome {
                prob: (p * 10000.0).round() * 0.0001,
                label: format!("Outcome #{}", outs.len() + 1),
                es_proj: projected_es(
                    &states[ns],
                    &meta,
                    meta.sockets >= 2 && (states[ns].has_horror() || meta.is_breach_ring),
                ),
                ev_from_here_d: (v[ns] * 100.0).round() * 0.01,
                next_best: nb,
            });
        }
        ranked.push(RawRankedLine {
            action: lbl,
            kind: kstr,
            cost_d: (act.cost_d * 1000.0).round() * 0.001,
            ev_d: (q_ev * 100.0).round() * 0.01,
            floor_ev_d: Some((q_fl.min(q_ev) * 100.0).round() * 0.01),
            gain_d: ((q_ev - cur_val) * 100.0).round() * 0.01,
            exp_total_spend_d: Some((q_sp * 100.0).round() * 0.01),
            std_d: Some((q_std * 100.0).round() * 0.01),
            outcomes: outs,
        });
    }
    ranked.sort_by(|a, b| b.ev_d.partial_cmp(&a.ev_d).unwrap_or(Ordering::Equal));

    let mut pareto_frontier: Vec<ParetoMove> = Vec::new();
    let mut min_std = f64::INFINITY;
    for r in &ranked {
        let r_std = r.std_d.unwrap_or(0.0);
        if r_std < min_std - 0.25 {
            pareto_frontier.push(ParetoMove {
                action: r.action.clone(),
                kind: r.kind.clone(),
                ev_d: r.ev_d,
                floor_ev_d: r.floor_ev_d.unwrap_or(r.ev_d),
                std_d: r_std,
                exp_total_spend_d: r.exp_total_spend_d.unwrap_or(0.0),
            });
            min_std = r_std;
        }
    }

    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01;
    MdpSummary {
        engine: "Rust Howard Policy Iteration (20-Slot BiCGSTAB) + Monotonic Quantile GBDT".into(),
        current_value_d: cur_val,
        current_floor_q30_d: cur_floor,
        optimal_ev_d: (v[0] * 100.0).round() * 0.01,
        optimal_floor_ev_d: (v_floor[0] * 100.0).round() * 0.01,
        optimal_exp_spend_d: (c_vec[0] * 100.0).round() * 0.01,
        optimal_std_d: (s_std[0] * 100.0).round() * 0.01,
        states_in_mdp: n,
        policy_iterations: iters,
        elapsed_ms,
        rollout,
        pareto_frontier,
        ranked_lines: ranked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_feature_hash_no_multiplicative_collision() {
        let meta = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            quality: 20,
            ..ItemMeta::default()
        };
        let s_attr35 = CraftState::from_slice(&[pack_mod(1, FAM_GOOD_INT, 1, 60, 35, 0)]);
        let s_res42 = CraftState::from_slice(&[pack_mod(1, FAM_DESEC_RES_T1, 1, 65, 42, FLG_DESEC)]);
        assert_ne!(
            eval_feature_hash(&s_attr35, &meta),
            eval_feature_hash(&s_res42, &meta)
        );
    }
}
