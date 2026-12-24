//! Slot capabilities, catalyst specs, essence tables, `ModPools`, and risk configuration.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::state::*;

/// Catalyst tag bitmasks derived directly from `poe2db_1_0.json` modifier `tags`.
pub const CAT_TAG_LIFE: u16 = 1 << 0;
pub const CAT_TAG_MANA: u16 = 1 << 1;
pub const CAT_TAG_DEFENCES: u16 = 1 << 2;
pub const CAT_TAG_ATTACK: u16 = 1 << 3;
pub const CAT_TAG_CASTER: u16 = 1 << 4;
pub const CAT_TAG_SPEED: u16 = 1 << 5;
pub const CAT_TAG_ATTR: u16 = 1 << 6;
pub const CAT_TAG_CHAOS: u16 = 1 << 7;
pub const CAT_TAG_PHYS: u16 = 1 << 8;
pub const CAT_TAG_FIRE: u16 = 1 << 9;
pub const CAT_TAG_COLD: u16 = 1 << 10;
pub const CAT_TAG_LIGHTNING: u16 = 1 << 11;
pub const CAT_TAG_MINION: u16 = 1 << 12;

/// Canonical PoE2 1.0 Catalyst `(tag_bit, poe_ninja_name)` table.
pub const CATALYST_SPECS: &[(u16, &str)] = &[
    (CAT_TAG_LIFE, "Flesh Catalyst"),
    (CAT_TAG_MANA, "Neural Catalyst"),
    (CAT_TAG_DEFENCES, "Carapace Catalyst"),
    (CAT_TAG_ATTACK, "Reaver Catalyst"),
    (CAT_TAG_CASTER, "Sibilant Catalyst"),
    (CAT_TAG_SPEED, "Skittering Catalyst"),
    (CAT_TAG_ATTR, "Adaptive Catalyst"),
    (CAT_TAG_CHAOS, "Chayula's Catalyst"),
    (CAT_TAG_PHYS, "Uul-Netol's Catalyst"),
    (CAT_TAG_FIRE, "Xoph's Catalyst"),
    (CAT_TAG_COLD, "Tul's Catalyst"),
    (CAT_TAG_LIGHTNING, "Esh's Catalyst"),
    (CAT_TAG_MINION, "Necrotic Catalyst"),
];

/// PoE2 1.0 20% Catalyst Quality weight multiplier when consumed by `Omen of Catalysing Exaltation`.
pub const CATALYST_20Q_WEIGHT_MULT: f64 = 5.0;

/// Data-driven slot-legal Essence / Perfect Essence / Alloy entry loaded from `poe2db_1_0.json`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EssenceEntry {
    pub name: String,
    pub side: u8,
    pub fam: u8,
    pub tier: u8,
    pub ilvl: u8,
    pub val: u16,
    pub is_greater: bool,
    pub is_perfect: bool,
    pub is_alloy: bool,
    pub mod_text: String,
}

/// Slot-legal non-Breach, non-Abyss `perfect_essence` / `alloy` scrubber entry used by the
/// Double-Fracture Essence-Desecration Cycle ("Free Omen of Light" Loop), retained even when
/// its modifier family maps to `FAM_DEAD_P`/`FAM_DEAD_S`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CycleEssenceEntry {
    pub name: String,
    pub family_str: String,
    pub fam_id: u8,
}

/// Data-driven PoE2 1.0 per-slot capabilities populated from `poe2db_1_0.json`
/// (with minimal fallback only for synthetic unit-test fixtures lacking capability tables).
#[derive(Clone, Debug, Default)]
pub struct SlotCapabilities {
    pub initialized: bool,
    pub from_poe2db: bool,
    pub essences: Vec<EssenceEntry>,
    /// Per-side (`[0]=Prefix`, `[1]=Suffix`) non-Breach, non-Abyss `perfect_essence` / `alloy`
    /// scrubbers available on this slot for Double-Fracture Essence-Desecration cycling.
    pub cycle_essences: [Vec<CycleEssenceEntry>; 2],
    pub bloodmark_count: u8,
    pub bloodmark_min_ilvl: u8,
    pub bloodmark_outcomes: Vec<(f64, u64)>,
    /// Secondary Bloodvial pool for Amulet (`Bloodvial of Sevira` / `conquerors_vampire_mod`),
    /// distinct from Amulet's primary `Bloodvial of Rithva` (`conquerors_maraketh_mod`) pool.
    pub sevira_bloodmark_count: u8,
    pub sevira_bloodmark_min_ilvl: u8,
    pub sevira_bloodmark_outcomes: Vec<(f64, u64)>,
    pub has_desecrated_p: bool,
    pub has_desecrated_s: bool,
}

impl SlotCapabilities {
    /// Minimal PoE2 1.0 fallback used ONLY when `poe2db_1_0.json` capability tables are not loaded
    /// (e.g. synthetic unit tests with `Poe2Db::empty()`).
    pub fn fallback(slot_id: u8, slot_key: Option<&str>) -> Self {
        let is_claw = slot_key == Some("Claw");
        let is_trap = slot_key == Some("Trap");
        let is_axe_or_flail = matches!(
            slot_key,
            Some("One-Hand Axe" | "Two-Hand Axe" | "Flail")
        );
        let is_2h_martial = matches!(
            slot_key,
            Some(
                "Two-Hand Sword"
                    | "Two-Hand Mace"
                    | "Two-Hand Axe"
                    | "Crossbow"
                    | "Quarterstaff"
                    | "Talisman"
            )
        ) || matches!(slot_id, SLOT_CROSSBOW | SLOT_QUARTERSTAFF);

        let mut essences: Vec<EssenceEntry> = Vec::new();
        if !is_claw {
            if matches!(
                slot_id,
                SLOT_HELMET | SLOT_BOOTS | SLOT_GLOVES | SLOT_RING | SLOT_AMULET
            ) {
                essences.push(EssenceEntry {
                    name: "Greater Essence of Opulence".into(),
                    side: 1,
                    fam: FAM_GOOD_RARITY,
                    tier: 2,
                    ilvl: 40,
                    val: 17,
                    is_greater: true,
                    is_perfect: false,
                    is_alloy: false,
                    mod_text: "(16—18)% increased Rarity of Items found".into(),
                });
            } else if matches!(slot_id, SLOT_WAND | SLOT_FOCUS) && !is_trap {
                essences.push(EssenceEntry {
                    name: "Greater Essence of Alacrity".into(),
                    side: 1,
                    fam: FAM_CAST_SPEED,
                    tier: 2,
                    ilvl: 60,
                    val: 23,
                    is_greater: true,
                    is_perfect: false,
                    is_alloy: false,
                    mod_text: "(22—25)% increased Cast Speed".into(),
                });
            } else if slot_id == SLOT_STAFF {
                essences.push(EssenceEntry {
                    name: "Greater Essence of Alacrity".into(),
                    side: 1,
                    fam: FAM_CAST_SPEED,
                    tier: 2,
                    ilvl: 60,
                    val: 36,
                    is_greater: true,
                    is_perfect: false,
                    is_alloy: false,
                    mod_text: "(33—38)% increased Cast Speed".into(),
                });
            } else if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW) {
                essences.push(EssenceEntry {
                    name: "Greater Essence of Haste".into(),
                    side: 1,
                    fam: FAM_ATK_SPEED,
                    tier: 2,
                    ilvl: 30,
                    val: 15,
                    is_greater: true,
                    is_perfect: false,
                    is_alloy: false,
                    mod_text: "(14—16)% increased Attack Speed".into(),
                });
            } else if is_attack_weapon_slot(slot_id) {
                essences.push(EssenceEntry {
                    name: "Greater Essence of Haste".into(),
                    side: 1,
                    fam: FAM_ATK_SPEED,
                    tier: 2,
                    ilvl: 60,
                    val: 24,
                    is_greater: true,
                    is_perfect: false,
                    is_alloy: false,
                    mod_text: "(23—25)% increased Attack Speed".into(),
                });
            }
        }
        if matches!(slot_id, SLOT_BOOTS | SLOT_GLOVES) {
            essences.push(EssenceEntry {
                name: "Essence of Horror".into(),
                side: 1,
                fam: FAM_HORROR,
                tier: 1,
                ilvl: 1,
                val: 60,
                is_greater: false,
                is_perfect: true,
                is_alloy: false,
                mod_text: "60% increased effect of Socketed Augment Items".into(),
            });
        }
        if is_attack_weapon_slot(slot_id) && !is_claw {
            let fam = if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW) {
                FAM_PROJ_LVL
            } else {
                FAM_MELEE_LVL
            };
            let lvl = if is_2h_martial { 3 } else { 2 };
            essences.push(EssenceEntry {
                name: "Perfect Essence of Battle".into(),
                side: 1,
                fam,
                tier: 1,
                ilvl: 72,
                val: lvl,
                is_greater: false,
                is_perfect: true,
                is_alloy: false,
                mod_text: format!("+{lvl} to Level of all Attack Skills"),
            });
            essences.push(EssenceEntry {
                name: "Sovereign Alloy".into(),
                side: 1,
                fam: FAM_HORROR,
                tier: 1,
                ilvl: 65,
                val: 25,
                is_greater: false,
                is_perfect: true,
                is_alloy: true,
                mod_text: "(20—30)% increased effect of Socketed Augment Items".into(),
            });
        }
        if matches!(slot_id, SLOT_WAND | SLOT_STAFF) && !is_trap {
            let lvl = if slot_id == SLOT_STAFF { 3 } else { 2 };
            essences.push(EssenceEntry {
                name: "Perfect Essence of Sorcery".into(),
                side: 0,
                fam: FAM_SPELL_LVL,
                tier: 1,
                ilvl: 72,
                val: lvl,
                is_greater: false,
                is_perfect: true,
                is_alloy: false,
                mod_text: format!("+{lvl} to Level of all Spell Skills"),
            });
        }

        let (bloodmark_count, bloodmark_min_ilvl, bloodmark_outcomes) = if slot_id == SLOT_BOOTS {
            (
                3,
                65,
                vec![
                    (1.0 / 3.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)),
                    (1.0 / 3.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 1, FLG_FRAC)),
                    (1.0 / 3.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if slot_id == SLOT_BELT {
            (
                8,
                65,
                vec![
                    (3.0 / 8.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)),
                    (1.0 / 8.0, pack_mod(1, FAM_CHARM_SLOTS, 1, 65, 1, FLG_FRAC)),
                    (4.0 / 8.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if matches!(slot_id, SLOT_QUIVER | SLOT_JEWEL)
            || is_claw
            || is_axe_or_flail
        {
            (0, 0, Vec::new())
        } else if slot_id == SLOT_CROSSBOW {
            // Verified PoE2 1.0.1 Mods.datc64 (Domain=30): Crossbow has 3 Komaki bloodmarks.
            (
                3,
                65,
                vec![(1.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC))],
            )
        } else if slot_id == SLOT_QUARTERSTAFF {
            // Verified PoE2 1.0.1 Mods.datc64 (Domain=30): Quarterstaff has 6 Komaki bloodmarks
            // (1/6 Melee Splash), Talisman has 7 Komaki bloodmarks (1/7 Melee Splash).
            let n = if slot_key == Some("Talisman") { 7u8 } else { 6u8 };
            let p_splash = 1.0 / (n as f64);
            (
                n,
                65,
                vec![
                    (p_splash, pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)),
                    (1.0 - p_splash, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if slot_id == SLOT_SPEAR {
            // Verified PoE2 1.0.1 Mods.datc64 (Domain=30): Spear has 4 Komaki bloodmarks (1/4 Melee Splash).
            (
                4,
                65,
                vec![
                    (0.25, pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)),
                    (0.75, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if is_trap {
            // Verified PoE2 1.0.1 Mods.datc64 (Domain=30): Trap has 2 Komaki bloodmarks.
            (
                2,
                65,
                vec![(1.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC))],
            )
        } else if slot_id == SLOT_SCEPTRE {
            // PoE2 1.0.1 fixed Sceptre Komaki Reforging; exact 2-mod Karui Sceptre pool
            // ((20-30)% Effect of Puppet Master + Allies Regenerate 3 Rage/s).
            (
                2,
                65,
                vec![
                    (0.5, pack_mod(1, FAM_BOW_PROJ_DMG, 1, 65, 25, FLG_FRAC)),
                    (0.5, pack_mod(1, FAM_BOW_PROJ_DMG, 1, 65, 36, FLG_FRAC)),
                ],
            )
        } else if slot_id == SLOT_BODY {
            // Exact 5-mod PoE2 1.0 Body Armour Bloodvial of Eldra pool:
            // 1/5 Corrupted Blood Immunity, 1/5 Life as Extra ES, 3/5 Off-stat (Withering/Heart/Recoup).
            (
                5,
                65,
                vec![
                    (1.0 / 5.0, pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_FRAC)),
                    (1.0 / 5.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)),
                    (3.0 / 5.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if slot_id == SLOT_FOCUS {
            // PoE2 1.0.1 unlocked Bloodvial of Eldra on Focus with an exact 3-mod pool
            // (+1 Summoned Totems, 20-30% CDR, 75-100% Crit Damage Reduction) -> 100% 3-choice pick!
            (
                3,
                65,
                vec![(1.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC))],
            )
        } else if matches!(slot_id, SLOT_HELMET | SLOT_GLOVES | SLOT_SHIELD) {
            // Conservative FAM_ELDRA_DECOMP fallback avoids phantom EV spikes until synced poe2db tables load.
            (
                3,
                65,
                vec![(1.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC))],
            )
        } else {
            (
                4,
                65,
                vec![
                    (0.40, pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)),
                    (0.60, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        };

        let (sevira_bloodmark_count, sevira_bloodmark_min_ilvl, sevira_bloodmark_outcomes) =
            if slot_id == SLOT_AMULET {
                (
                    5,
                    65,
                    vec![
                        (0.40, pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)),
                        (0.60, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                    ],
                )
            } else {
                (0, 0, Vec::new())
            };

        let mut cycle_essences: [Vec<CycleEssenceEntry>; 2] = [Vec::new(), Vec::new()];
        if !is_claw && slot_id != SLOT_JEWEL {
            for e in &essences {
                if e.is_perfect
                    && !e.name.eq_ignore_ascii_case("Essence of the Abyss")
                    && !e.name.eq_ignore_ascii_case("Essence of the Breach")
                {
                    cycle_essences[e.side as usize].push(CycleEssenceEntry {
                        name: e.name.clone(),
                        family_str: String::new(),
                        fam_id: e.fam,
                    });
                }
            }
            if slot_id == SLOT_BODY {
                cycle_essences[0].push(CycleEssenceEntry {
                    name: "Perfect Essence of the Body".into(),
                    family_str: "MaximumLifeIncreasePercent".into(),
                    fam_id: FAM_DEAD_P,
                });
                cycle_essences[0].push(CycleEssenceEntry {
                    name: "Perfect Essence of Ruin".into(),
                    family_str: "PhysicalDamageTakenAsChaos".into(),
                    fam_id: FAM_DEAD_P,
                });
                cycle_essences[1].push(CycleEssenceEntry {
                    name: "Expansive Alloy".into(),
                    family_str: "PresenceRadius".into(),
                    fam_id: FAM_DEAD_S,
                });
            } else if slot_id == SLOT_SCEPTRE {
                cycle_essences[0].push(CycleEssenceEntry {
                    name: "Adaptive Alloy".into(),
                    family_str: "MinionGainPuppetMasterOnCommand".into(),
                    fam_id: FAM_DEAD_P,
                });
                cycle_essences[1].push(CycleEssenceEntry {
                    name: "Perfect Essence of Command".into(),
                    family_str: "AuraEffect".into(),
                    fam_id: FAM_DEAD_S,
                });
            } else if matches!(slot_id, SLOT_CROSSBOW | SLOT_BOW) {
                cycle_essences[0].push(CycleEssenceEntry {
                    name: "Perfect Essence of Abrasion".into(),
                    family_str: "MartialWeaponGainedDamage".into(),
                    fam_id: FAM_DEAD_P,
                });
                cycle_essences[1].push(CycleEssenceEntry {
                    name: "Perfect Essence of Haste".into(),
                    family_str: "Onslaught".into(),
                    fam_id: FAM_DEAD_S,
                });
                cycle_essences[1].push(CycleEssenceEntry {
                    name: "Prismatic Alloy".into(),
                    family_str: "AilmentEffect".into(),
                    fam_id: FAM_DEAD_S,
                });
            }
        }

        Self {
            initialized: true,
            from_poe2db: false,
            essences,
            cycle_essences,
            bloodmark_count,
            bloodmark_min_ilvl,
            bloodmark_outcomes,
            sevira_bloodmark_count,
            sevira_bloodmark_min_ilvl,
            sevira_bloodmark_outcomes,
            has_desecrated_p: true,
            has_desecrated_s: true,
        }
    }
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
pub struct PoolEntry {
    pub weight: f64,
    pub mod_u64: u64,
    #[serde(default)]
    pub catalyst_mask: u16,
    #[serde(default)]
    pub group_id: u16,
}

#[derive(Clone, Debug, Default)]
pub struct ModPools {
    pub p0: Vec<PoolEntry>,
    pub p35: Vec<PoolEntry>,
    pub p40: Vec<PoolEntry>,
    pub p44: Vec<PoolEntry>,
    pub p50: Vec<PoolEntry>,
    pub p70: Vec<PoolEntry>,
    pub s0: Vec<PoolEntry>,
    pub s35: Vec<PoolEntry>,
    pub s40: Vec<PoolEntry>,
    pub s44: Vec<PoolEntry>,
    pub s50: Vec<PoolEntry>,
    pub s70: Vec<PoolEntry>,
    pub p0_tot_weight: f64,
    pub s0_tot_weight: f64,
    pub desec_p: Vec<PoolEntry>,
    pub desec_s: Vec<PoolEntry>,
    /// Lord-filtered desecrated pools (`[Ulaman, Amanamu, Kurgal]`) for `Omen of the Sovereign / Liege / Blackblooded`.
    pub desec_p_lords: [Vec<PoolEntry>; 3],
    pub desec_s_lords: [Vec<PoolEntry>; 3],
    pub caps: SlotCapabilities,
    /// Exact `(side, fam_id, tier, ilvl, val)` tier table from `poe2db_1_0.json` for `ACT_UPGRADE_FM`.
    pub tier_table: Vec<(u8, u8, u8, u8, u16)>,
    /// Sorted `(fnv1a_lower_hash(poe2db_family), group_id)` lookup tables per side
    /// (`[0]` = Prefix, `[1]` = Suffix), shared across all `min_ilvl` slices for zero-hash exact family blocking.
    pub fam_hash_to_group: [Vec<(u64, u16)>; 2],
}

/// Unified, scale-invariant risk & execution-friction configuration for Expectimax,
/// Chaos-spam optimal stopping, and Essence-Desecration cycle evaluation.
///
/// Friction and actionable-gain floors are expressed in Chaos Orbs and scaled by
/// `pr.effective_cpd()` so decisions stay consistent across league Divine/Chaos ratios.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SolverRiskConfig {
    /// Mean-variance risk aversion coefficient `lambda` (multiplies spend std-dev in cycles).
    pub risk_aversion_lambda: f64,
    /// Per-cycle / per-click execution friction in Chaos Orbs (`1.0c` ≈ `0.044d` at `22.5 c/d`).
    pub click_friction_chaos: f64,
    /// Minimum actionable EV gain over STOP in Chaos Orbs (`1.125c` = `0.05d` at `22.5 c/d`).
    pub min_actionable_gain_chaos: f64,
}

impl Default for SolverRiskConfig {
    fn default() -> Self {
        Self {
            risk_aversion_lambda: 0.15,
            click_friction_chaos: 1.0,
            min_actionable_gain_chaos: 1.125,
        }
    }
}

impl SolverRiskConfig {
    /// Per-click / per-cycle execution friction converted to Divine Orbs at `cpd`.
    #[inline]
    pub fn click_friction_div(&self, cpd: f64) -> f64 {
        let eff_cpd = if cpd.is_finite() && cpd >= 1.0 { cpd } else { 22.5 };
        (self.click_friction_chaos.max(0.0)) / eff_cpd
    }

    /// Minimum actionable EV gain over STOP converted to Divine Orbs at `cpd`.
    #[inline]
    pub fn min_actionable_gain_div(&self, cpd: f64) -> f64 {
        let eff_cpd = if cpd.is_finite() && cpd >= 1.0 { cpd } else { 22.5 };
        (self.min_actionable_gain_chaos.max(0.0)) / eff_cpd
    }

    /// Tight commutative tie-break band (half of [`Self::min_actionable_gain_div`]).
    #[inline]
    pub fn tie_band_div(&self, cpd: f64) -> f64 {
        0.5 * self.min_actionable_gain_div(cpd)
    }
}

#[inline]
pub(super) fn unveil_desirability(tok: u64, meta: &ItemMeta) -> u32 {
    let f = mod_fam(tok);
    let t = mod_tier(tok) as u32;
    let v = mod_val(tok) as u32;
    let is_dead = f == FAM_DEAD_P || f == FAM_DEAD_S || !mod_is_good_for_slot(tok, meta.slot_id);
    if is_dead {
        return 0;
    }
    let pure_es_armour = meta.base_es > 0 && meta.base_ev == 0 && meta.base_ar == 0;
    let base: u32 = match f {
        FAM_DESEC_CB => {
            if is_attack_weapon_slot(meta.slot_id) {
                4500 + v * 10
            } else {
                9000
            }
        }
        FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL => 8500 + v * 200,
        FAM_MS => {
            if v >= 35 {
                9400
            } else if v >= 30 {
                8900
            } else if v >= 25 {
                6800
            } else {
                return 0;
            }
        }
        FAM_GOOD_SPIRIT => 7800 + v * 20,
        FAM_FLAT_ES
        | FAM_PCT_ES
        | FAM_HYB_STUN
        | FAM_HYB_LIFE
        | FAM_HYB_MANA
        | FAM_HYB_ES_FLAT
        | FAM_PCT_AR_ES
        | FAM_PCT_EV_ES
        | FAM_PCT_AR_EV
        | FAM_PCT_AR_EV_ES => {
            if meta.base_es > 0 || meta.base_ev > 0 || meta.base_ar > 0 {
                7200 + v * 10
            } else {
                3500 + v * 5
            }
        }
        FAM_PHYS_PCT | FAM_FLAT_ATK | FAM_FLAT_ELE => 7200 + v * 10,
        FAM_SPELL_DMG | FAM_BOW_PROJ_DMG => 6800 + v * 10,
        FAM_CRIT_CHANCE | FAM_CRIT_MULTI | FAM_ATK_SPEED | FAM_CAST_SPEED => 6600 + v * 15,
        FAM_DESEC_RES_T1 | FAM_GOOD_RES_T1 | FAM_ALL_RES => 6200 + v * 10,
        FAM_DESEC_S => 5800 + v * 20,
        FAM_GOOD_CHAOS_RES => 5600 + v * 15,
        FAM_GOOD_LIFE => {
            if pure_es_armour {
                1200 + v * 2
            } else {
                5400 + v * 5
            }
        }
        FAM_GOOD_RES => 5000 + v * 10,
        FAM_GOOD_INT => 4800 + v * 10,
        FAM_ES_RECHARGE => {
            if pure_es_armour || meta.slot_id == SLOT_FOCUS {
                4700 + v * 15
            } else {
                2200 + v * 5
            }
        }
        FAM_GOOD_RARITY => 4600 + v * 10,
        FAM_GOOD_MANA => 4200 + v * 4,
        _ => 3000 + v * 5,
    };
    base.saturating_sub(t.saturating_mul(80))
}

impl ModPools {
    #[inline]
    pub(crate) fn prefix_slice(&self, min_i: u8) -> &[PoolEntry] {
        Self::select_tier_slice(&self.p0, &self.p35, &self.p40, &self.p44, &self.p50, &self.p70, min_i)
    }

    #[inline]
    pub(crate) fn suffix_slice(&self, min_i: u8) -> &[PoolEntry] {
        Self::select_tier_slice(&self.s0, &self.s35, &self.s40, &self.s44, &self.s50, &self.s70, min_i)
    }

    #[inline]
    fn select_tier_slice<'a>(
        t0: &'a [PoolEntry],
        t35: &'a [PoolEntry],
        t40: &'a [PoolEntry],
        t44: &'a [PoolEntry],
        t50: &'a [PoolEntry],
        t70: &'a [PoolEntry],
        min_i: u8,
    ) -> &'a [PoolEntry] {
        let s: &[PoolEntry] = match min_i {
            0 => t0,
            1..=35 => t35,
            36..=40 => t40,
            41..=44 => t44,
            45..=50 => t50,
            _ => t70,
        };
        if !s.is_empty() {
            s
        } else if !t50.is_empty() && min_i >= 44 {
            t50
        } else if !t35.is_empty() && min_i > 0 {
            t35
        } else {
            t0
        }
    }

    /// Resolve exact `poe2db` `group_id`s currently present on `st` on `side` (`0`=Prefix, `1`=Suffix)
    /// from `meta.root_mod_fam_hashes`. Zero heap allocation; enables exact family-level pool blocking
    /// (including distinct `Dead_S` families like `ReducedAilmentDuration` and distinct Ele Res families).
    #[inline]
    pub(crate) fn blocked_group_ids(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        side: u8,
    ) -> ([u16; 6], usize) {
        let mut out = [0u16; 6];
        let mut cnt = 0usize;
        let table = &self.fam_hash_to_group[(side as usize).min(1)];
        if table.is_empty() {
            return (out, 0);
        }
        let strip_frac = !(FLG_FRAC as u64);
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) != side || (mod_flags(m) & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                continue;
            }
            let m_key = m & strip_frac;
            for &(rm, h) in &meta.root_mod_fam_hashes {
                if h != 0 && (rm & strip_frac) == m_key {
                    if let Ok(pos) = table.binary_search_by_key(&h, |&(k, _)| k) {
                        let gid = table[pos].1;
                        if gid != 0 && !out[..cnt].contains(&gid) && cnt < 6 {
                            out[cnt] = gid;
                            cnt += 1;
                        }
                    }
                    break;
                }
            }
        }
        (out, cnt)
    }

    #[inline]
    fn is_entry_blocked(
        e: &PoolEntry,
        dead_fam: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
    ) -> bool {
        if e.group_id != 0 && blocked_groups.contains(&e.group_id) {
            return true;
        }
        let fam = mod_fam(e.mod_u64);
        fam != dead_fam && (blocked_mask & (1u64 << fam)) != 0
    }

    #[inline]
    fn unblocked_side_weight_with_groups(
        &self,
        side: u8,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
    ) -> f64 {
        let (src, dead_fam) = if side == 0 {
            (self.prefix_slice(min_i), FAM_DEAD_P)
        } else {
            (self.suffix_slice(min_i), FAM_DEAD_S)
        };
        let mut tot = 0.0f64;
        for e in src {
            if !Self::is_entry_blocked(e, dead_fam, blocked_mask, blocked_groups) {
                tot += e.weight;
            }
        }
        tot
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub(crate) fn unblocked_prefix_weight(&self, min_i: u8, blocked_mask: u64) -> f64 {
        self.unblocked_side_weight_with_groups(0, min_i, blocked_mask, &[])
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub(crate) fn unblocked_suffix_weight(&self, min_i: u8, blocked_mask: u64) -> f64 {
        self.unblocked_side_weight_with_groups(1, min_i, blocked_mask, &[])
    }

    #[inline]
    pub(crate) fn unblocked_prefix_weight_with_groups(
        &self,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
    ) -> f64 {
        self.unblocked_side_weight_with_groups(0, min_i, blocked_mask, blocked_groups)
    }

    #[inline]
    pub(crate) fn unblocked_suffix_weight_with_groups(
        &self,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
    ) -> f64 {
        self.unblocked_side_weight_with_groups(1, min_i, blocked_mask, blocked_groups)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn side_outcomes_with_groups(
        &self,
        side: u8,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        fractured: bool,
        cat_bit: u16,
        out: &mut Vec<(f64, u64)>,
    ) {
        out.clear();
        let (src, dead_fam) = if side == 0 {
            (self.prefix_slice(min_i), FAM_DEAD_P)
        } else {
            (self.suffix_slice(min_i), FAM_DEAD_S)
        };
        if src.is_empty() && side != 0 {
            let fbit = if fractured { FLG_FRAC } else { 0 };
            out.push((1.0, pack_mod(1, FAM_DEAD_S, 4, min_i.max(50), 0, fbit)));
            return;
        }
        let weight_of = |e: &PoolEntry| -> f64 {
            if cat_bit != 0 && (e.catalyst_mask & cat_bit) != 0 {
                e.weight * CATALYST_20Q_WEIGHT_MULT
            } else {
                e.weight
            }
        };
        let mut tot = 0.0f64;
        for e in src {
            if !Self::is_entry_blocked(e, dead_fam, blocked_mask, blocked_groups) {
                tot += weight_of(e);
            }
        }
        if tot <= 0.0 {
            return;
        }
        let inv = 1.0 / tot;
        let fbit = if fractured { FLG_FRAC as u64 } else { 0u64 };
        for e in src {
            if !Self::is_entry_blocked(e, dead_fam, blocked_mask, blocked_groups) {
                let tok = e.mod_u64 | fbit;
                let prob = weight_of(e) * inv;
                // `src` is sorted by `(mod_u64, group_id)` so entries sharing the same packed
                // `mod_u64` (e.g. Fire/Cold/Light Res or distinct `Dead_S` families preserved for
                // C(M,3) unveil) are contiguous and coalesce in O(1) here!
                if let Some(last) = out.last_mut()
                    && last.1 == tok
                {
                    last.0 += prob;
                } else {
                    out.push((prob, tok));
                }
            }
        }
    }

    #[inline]
    pub(crate) fn prefix_outcomes(
        &self,
        min_i: u8,
        blocked_mask: u64,
        fractured: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(0, min_i, blocked_mask, &[], fractured, 0, out);
    }

    #[inline]
    pub(crate) fn suffix_outcomes(
        &self,
        min_i: u8,
        blocked_mask: u64,
        fractured: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(1, min_i, blocked_mask, &[], fractured, 0, out);
    }

    #[inline]
    pub(crate) fn prefix_outcomes_with_groups(
        &self,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        fractured: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(0, min_i, blocked_mask, blocked_groups, fractured, 0, out);
    }

    #[inline]
    pub(crate) fn suffix_outcomes_with_groups(
        &self,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        fractured: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(1, min_i, blocked_mask, blocked_groups, fractured, 0, out);
    }

    /// Boost mods matching a specific PoE2 1.0 Catalyst tag bitmask (from `poe2db_1_0.json` `tags`).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub(crate) fn prefix_outcomes_catalysed(
        &self,
        min_i: u8,
        blocked_mask: u64,
        cat_bit: u16,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(0, min_i, blocked_mask, &[], false, cat_bit, out);
    }

    /// Boost mods matching a specific PoE2 1.0 Catalyst tag bitmask (from `poe2db_1_0.json` `tags`).
    #[inline]
    pub(crate) fn prefix_outcomes_catalysed_with_groups(
        &self,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        cat_bit: u16,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(0, min_i, blocked_mask, blocked_groups, false, cat_bit, out);
    }

    /// Boost mods matching a specific PoE2 1.0 Catalyst tag bitmask (from `poe2db_1_0.json` `tags`).
    #[inline]
    pub(crate) fn suffix_outcomes_catalysed_with_groups(
        &self,
        min_i: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        cat_bit: u16,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.side_outcomes_with_groups(1, min_i, blocked_mask, blocked_groups, false, cat_bit, out);
    }

    /// Return true if at least one unblocked mod in `prefix_slice(min_i)` / `suffix_slice(min_i)`
    /// carries the given `poe2db_1_0.json` Catalyst tag bit.
    #[inline]
    pub(crate) fn has_catalyst_target(&self, side: u8, min_i: u8, blocked_mask: u64, cat_bit: u16) -> bool {
        if cat_bit == 0 {
            return false;
        }
        let dead = if side == 0 { FAM_DEAD_P } else { FAM_DEAD_S };
        let src = if side == 0 {
            self.prefix_slice(min_i)
        } else {
            self.suffix_slice(min_i)
        };
        src.iter().any(|e| {
            let fam = mod_fam(e.mod_u64);
            fam != dead
                && (blocked_mask & (1u64 << fam)) == 0
                && (e.catalyst_mask & cat_bit) != 0
        })
    }

    /// Data-driven `+1 tier` lookup from `poe2db_1_0.json` (`tier_table`, falling back to `p0`/`s0`)
    /// for Upgrading Forgemarks (`ACT_UPGRADE_FM`), replacing the hardcoded `1.18x` hack.
    pub fn next_tier_upgrade(
        &self,
        side: u8,
        fam: u8,
        current_tier: u8,
        current_val: u16,
    ) -> Option<(u8, u8, u16)> {
        if current_tier < 2 {
            return None;
        }
        let target_tier = current_tier.saturating_sub(1).max(1);
        // 1. Exact tier match in `tier_table` built from `poe2db_1_0.json`
        if let Some(&(_, _, t, ilvl, val)) = self
            .tier_table
            .iter()
            .find(|&&(s, f, t, _, _)| s == side && f == fam && t == target_tier)
        {
            return Some((t, ilvl.max(1), val.max(current_val)));
        }
        // 2. Nearest better tier (`t < current_tier`) in `tier_table`
        if let Some(&(_, _, t, ilvl, val)) = self
            .tier_table
            .iter()
            .filter(|&&(s, f, t, _, _)| s == side && f == fam && t < current_tier)
            .max_by_key(|&&(_, _, t, _, _)| t)
        {
            return Some((t, ilvl.max(1), val.max(current_val)));
        }
        // 3. Fallback to `p0`/`s0` pool entries if `tier_table` is empty (synthetic tests)
        let pool = if side == 0 { &self.p0 } else { &self.s0 };
        if let Some(best) = pool
            .iter()
            .filter(|e| mod_fam(e.mod_u64) == fam && mod_tier(e.mod_u64) < current_tier)
            .max_by_key(|e| mod_tier(e.mod_u64))
        {
            let m = best.mod_u64;
            return Some((
                mod_tier(m).max(1),
                mod_ilvl(m).max(1),
                mod_val(m).max(current_val),
            ));
        }
        // 4. Minimal fallback for completely empty synthetic fixtures (skill levels +1)
        if matches!(
            fam,
            FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL
        ) {
            return Some((target_tier, 45, current_val.saturating_add(1).min(5)));
        }
        None
    }

    /// Count `(unblocked_normal_families, unblocked_abyssal_entries)` available for Well of Souls unveil.
    pub fn unveil_pool_counts(&self, side: u8, blocked_mask: u64, max_ilvl: u8) -> (usize, usize) {
        let dead_fam = if side == 0 { FAM_DEAD_P } else { FAM_DEAD_S };
        let reg_src = if side == 0 { &self.p0 } else { &self.s0 };
        let desec_src = if side == 0 {
            &self.desec_p
        } else {
            &self.desec_s
        };
        let mut norm_groups: Vec<u16> = Vec::new();
        for e in reg_src {
            let fam = mod_fam(e.mod_u64);
            if fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0 {
                let g = if e.group_id > 0 {
                    e.group_id
                } else {
                    (fam as u16) + 1
                };
                if !norm_groups.contains(&g) {
                    norm_groups.push(g);
                }
            }
        }
        let desec_cnt = desec_src
            .iter()
            .filter(|e| {
                let fam = mod_fam(e.mod_u64);
                mod_ilvl(e.mod_u64) <= max_ilvl
                    && (fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0)
            })
            .count();
        (norm_groups.len(), desec_cnt)
    }

    /// Exact weighted top-of-K (K=3 distinct mod families without replacement when no echo,
    /// K=6 via exact 2-draw order statistic with Abyssal Echoes) unveil distribution over real
    /// `meta.ilvl`-capped `p0`/`s0` (or `p40`/`s40` with Family Retention for Ancient bones) +
    /// `desec_p`/`desec_s` pools respecting `blocked_mask` and optional Abyssal Lord filter
    /// (`0=Ulaman`, `1=Amanamu`, `2=Kurgal`).
    #[cfg(test)]
    pub(crate) fn unveil_outcomes(
        &self,
        side: u8,
        blocked_mask: u64,
        meta: &ItemMeta,
        is_echo: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.unveil_outcomes_with_opts(side, blocked_mask, &[], meta, is_echo, 0, None, out);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn unveil_outcomes_with_opts(
        &self,
        side: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        meta: &ItemMeta,
        is_echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.unveil_outcomes_with_scorer(
            side,
            blocked_mask,
            blocked_groups,
            meta,
            is_echo,
            min_ilvl,
            lord_idx,
            |tok| unveil_desirability(tok, meta) as f64,
            out,
        );
    }

    /// Valuator-backed Well of Souls unveil distribution: ranks every 3-choice tuple strictly
    /// by `valuator.eval_state(&base.with_added(tok), meta).1` (using `unveil_desirability`
    /// ONLY as tie-breaker when two choices have equal value within `1e-4`), preserving all
    /// distinct candidate tokens without collapsing `score == 0` into `dead_tok`.
    #[allow(clippy::too_many_arguments)]
    pub fn unveil_outcomes_with_valuator(
        &self,
        base: &CraftState,
        side: u8,
        meta: &ItemMeta,
        is_echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
        valuator: &dyn LeafValuator,
        out: &mut Vec<(f64, u64)>,
    ) {
        let blk = if side == 0 {
            base.prefix_blocked_mask_for(meta.slot_id)
        } else {
            base.suffix_blocked_mask()
        };
        let (bg, bgn) = self.blocked_group_ids(base, meta, side);
        self.unveil_outcomes_with_scorer(
            side,
            blk,
            &bg[..bgn],
            meta,
            is_echo,
            min_ilvl,
            lord_idx,
            |tok| valuator.eval_state(&base.with_added(tok), meta).1,
            out,
        );
    }

    /// Core Well of Souls unveil distribution parameterized by an exact `f64` scorer
    /// `score_tok(tok)` (called at most once per distinct candidate token).
    ///
    /// Ranks every 3-choice tuple strictly by quantized `f64` score (`1e-4` ticks for a
    /// strictly transitive total order), breaking exact ties via `unveil_desirability` and
    /// deterministic token order — never collapsing non-dead tokens to `dead_tok`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn unveil_outcomes_with_scorer<F>(
        &self,
        side: u8,
        blocked_mask: u64,
        blocked_groups: &[u16],
        meta: &ItemMeta,
        is_echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
        mut score_tok: F,
        out: &mut Vec<(f64, u64)>,
    ) where
        F: FnMut(u64) -> f64,
    {
        out.clear();
        let dead_fam = if side == 0 { FAM_DEAD_P } else { FAM_DEAD_S };
        let reg_src = if side == 0 {
            self.prefix_slice(min_ilvl)
        } else {
            self.suffix_slice(min_ilvl)
        };
        let desec_src: &[PoolEntry] = match (side, lord_idx) {
            (0, Some(li)) if li < 3 && !self.desec_p_lords[li].is_empty() => {
                &self.desec_p_lords[li]
            }
            (1, Some(li)) if li < 3 && !self.desec_s_lords[li].is_empty() => {
                &self.desec_s_lords[li]
            }
            (0, _) => &self.desec_p,
            (_, _) => &self.desec_s,
        };

        let dead_tok = pack_mod(side, dead_fam, 4, meta.ilvl.min(65), 0, FLG_DESEC);

        // Pass 1: collect raw `(group_key, weight, canon_tok)` into ONE flat buffer (zero per-group
        // heap allocations on the common `m > 10` path!) while counting distinct `group_key`s.
        let mut raw_entries: Vec<(u16, f64, u64)> = Vec::with_capacity(reg_src.len() + desec_src.len());
        let mut distinct_gkeys: Vec<u16> = Vec::with_capacity(24);
        let mut push_raw = |group_key: u16, w: f64, tok: u64| {
            if w <= 0.0 {
                return;
            }
            // Only canonicalize truly dead placeholders (`FAM_DEAD_P` / `FAM_DEAD_S`), NEVER
            // collapsing real/dynamic modifier tokens into `dead_tok`!
            let canon = if mod_fam(tok) == dead_fam {
                dead_tok
            } else {
                tok
            };
            if !distinct_gkeys.contains(&group_key) {
                distinct_gkeys.push(group_key);
            }
            raw_entries.push((group_key, w, canon));
        };

        let mut desec_raw_tot = 0.0f64;
        for e in desec_src {
            if mod_ilvl(e.mod_u64) <= meta.ilvl
                && !Self::is_entry_blocked(e, dead_fam, blocked_mask, blocked_groups)
            {
                desec_raw_tot += e.weight;
            }
        }

        let mut reg_tot = 0.0f64;
        // In PoE2 1.0, an Abyssal Lord Omen (`Omen of the Sovereign` / `Liege` / `Blackblooded`)
        // guarantees unveiling a modifier from that Abyssal Lord's exclusive desecrated pool —
        // do NOT dilute with normal `reg_src` modifiers!
        if lord_idx.is_none() {
            for e in reg_src {
                let fam = mod_fam(e.mod_u64);
                if !Self::is_entry_blocked(e, dead_fam, blocked_mask, blocked_groups) {
                    let tok = e.mod_u64 | (FLG_DESEC as u64);
                    let gkey = if e.group_id > 0 {
                        e.group_id
                    } else {
                        (fam as u16) + 1
                    };
                    reg_tot += e.weight;
                    push_raw(gkey, e.weight, tok);
                }
            }
        }

        // Add slot-specific desecrated mods from poe2db (capped at meta.ilvl).
        // Real datamined `poe2db_1_0.json` pools ALREADY store exact relative weights for every
        // desecrated modifier (`desec_raw_tot >= 100.0`), so use them verbatim (`desec_scale = 1.0`).
        // Only apply the 33% fallback share for tiny synthetic unit-test pools (`desec_raw_tot < 100.0`).
        if desec_raw_tot > 0.0 {
            let desec_scale = if reg_tot > 0.0 && desec_raw_tot < 100.0 {
                (0.50 * reg_tot) / desec_raw_tot // synthetic-pool fallback only
            } else {
                1.0
            };
            for (di, e) in desec_src.iter().enumerate() {
                if mod_ilvl(e.mod_u64) <= meta.ilvl
                    && !Self::is_entry_blocked(e, dead_fam, blocked_mask, blocked_groups)
                {
                    let tok = e.mod_u64 | (FLG_DESEC as u64);
                    let gkey = if e.group_id > 0 {
                        e.group_id
                    } else {
                        1000u16.saturating_add(di as u16)
                    };
                    push_raw(gkey, e.weight * desec_scale, tok);
                }
            }
        }

        if raw_entries.is_empty() {
            out.push((1.0, dead_tok));
            return;
        }

        // Cache `(tok, q_val_1e4, tie_desirability)` so `score_tok` runs at most once per
        // distinct candidate token (~15-25 calls total per unveil).
        let mut tok_scores: Vec<(u64, i64, u32)> = Vec::with_capacity(24);
        let mut score_cached = |tok: u64| -> (i64, u32) {
            if let Some(&(_, qv, tie)) = tok_scores.iter().find(|x| x.0 == tok) {
                return (qv, tie);
            }
            let raw = score_tok(tok);
            let qv = if raw.is_finite() {
                (raw * 10_000.0).round().clamp(-1e12, 1e12) as i64
            } else {
                0
            };
            let tie = unveil_desirability(tok, meta);
            tok_scores.push((tok, qv, tie));
            (qv, tie)
        };

        // Always compute the single-roll 3-distinct-family Well of Souls distribution `D_3` FIRST:
        // - Exact without-replacement 3-distinct-family when `M <= 10`,
        // - Fast zero-group-allocation top-of-3 order-statistic when `M > 10`.
        // When `is_echo == true`, transform `D_3` via exact 2-draw order statistic
        // `(1 - c_prev)^2 - (1 - c_curr)^2` (eliminating the `M <= 10` exact vs `K=6` i.i.d. inversion bug!).
        let (dead_qv, _) = score_cached(dead_tok);
        let collapse_if_zero_val = |tok: u64, qv: i64, tie: u32| -> u64 {
            if tie == 0 && qv <= dead_qv {
                dead_tok
            } else {
                tok
            }
        };
        let m = distinct_gkeys.len();
        let mut d3: Vec<(f64, u64)> = Vec::with_capacity(24);
        if m <= 10 {
            struct UnveilGroup {
                key: u16,
                total_w: f64,
                tiers: Vec<(f64, u64, i64, u32)>,
            }
            let mut groups: Vec<UnveilGroup> = Vec::with_capacity(m);
            for &(gkey, w, raw_canon) in &raw_entries {
                let (qv, tie) = score_cached(raw_canon);
                let canon = collapse_if_zero_val(raw_canon, qv, tie);
                let grp = if let Some(g) = groups.iter_mut().find(|g| g.key == gkey) {
                    g
                } else {
                    groups.push(UnveilGroup {
                        key: gkey,
                        total_w: 0.0,
                        tiers: Vec::with_capacity(4),
                    });
                    groups.last_mut().unwrap()
                };
                grp.total_w += w;
                if let Some(existing) = grp.tiers.iter_mut().find(|x| x.1 == canon) {
                    existing.0 += w;
                } else {
                    grp.tiers.push((w, canon, qv, tie));
                }
            }
            for g in &mut groups {
                let inv = if g.total_w > 0.0 { 1.0 / g.total_w } else { 0.0 };
                for t in &mut g.tiers {
                    t.0 *= inv;
                }
            }

            let mut add_tok = |p: f64, tok: u64| {
                if p <= 1e-12 {
                    return;
                }
                if let Some(ex) = d3.iter_mut().find(|x| x.1 == tok) {
                    ex.0 += p;
                } else {
                    d3.push((p, tok));
                }
            };
            let pick_best2 = |a: (u64, i64, u32), b: (u64, i64, u32)| -> (u64, i64, u32) {
                let b_better = b.1 > a.1
                    || (b.1 == a.1 && (b.2 > a.2 || (b.2 == a.2 && b.0 < a.0)));
                if b_better { b } else { a }
            };

            if m == 1 {
                for &(pt, tok, _, _) in &groups[0].tiers {
                    add_tok(pt, tok);
                }
            } else if m == 2 {
                for &(p0, t0, q0, u0) in &groups[0].tiers {
                    for &(p1, t1, q1, u1) in &groups[1].tiers {
                        let best = pick_best2((t0, q0, u0), (t1, q1, u1));
                        add_tok(p0 * p1, best.0);
                    }
                }
            } else if m == 3 {
                for &(p0, t0, q0, u0) in &groups[0].tiers {
                    for &(p1, t1, q1, u1) in &groups[1].tiers {
                        let b01 = pick_best2((t0, q0, u0), (t1, q1, u1));
                        for &(p2, t2, q2, u2) in &groups[2].tiers {
                            let best = pick_best2(b01, (t2, q2, u2));
                            add_tok(p0 * p1 * p2, best.0);
                        }
                    }
                }
            } else {
                let w_tot: f64 = groups.iter().map(|g| g.total_w).sum();
                if w_tot > 0.0 {
                    for i in 0..m {
                        let wi = groups[i].total_w;
                        for j in (i + 1)..m {
                            let wj = groups[j].total_w;
                            for k in (j + 1)..m {
                                let wk = groups[k].total_w;
                                // Sum exact sequential without-replacement probability over all 6 orderings
                                let p_ijk = (wi / w_tot)
                                    * ((wj / (w_tot - wi)) * (wk / (w_tot - wi - wj))
                                        + (wk / (w_tot - wi)) * (wj / (w_tot - wi - wk)))
                                    + (wj / w_tot)
                                        * ((wi / (w_tot - wj)) * (wk / (w_tot - wj - wi))
                                            + (wk / (w_tot - wj)) * (wi / (w_tot - wj - wk)))
                                    + (wk / w_tot)
                                        * ((wi / (w_tot - wk)) * (wj / (w_tot - wk - wi))
                                            + (wj / (w_tot - wk)) * (wi / (w_tot - wk - wj)));
                                if p_ijk <= 1e-12 {
                                    continue;
                                }
                                for &(pi, ti, qi, ui) in &groups[i].tiers {
                                    for &(pj, tj, qj, uj) in &groups[j].tiers {
                                        let bij = pick_best2((ti, qi, ui), (tj, qj, uj));
                                        let pij = p_ijk * pi * pj;
                                        for &(pk, tk, qk, uk) in &groups[k].tiers {
                                            let best = pick_best2(bij, (tk, qk, uk));
                                            add_tok(pij * pk, best.0);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        } else {
            let mut merged: Vec<(f64, u64, i64, u32)> = Vec::with_capacity(24);
            let mut total_w = 0.0f64;
            for &(_, w, raw_canon) in &raw_entries {
                total_w += w;
                let (qv, tie) = score_cached(raw_canon);
                let canon = collapse_if_zero_val(raw_canon, qv, tie);
                if let Some(existing) = merged.iter_mut().find(|x| x.1 == canon) {
                    existing.0 += w;
                } else {
                    merged.push((w, canon, qv, tie));
                }
            }
            if total_w > 0.0 {
                merged.sort_by(|a, b| {
                    b.2.cmp(&a.2)
                        .then_with(|| b.3.cmp(&a.3))
                        .then_with(|| a.1.cmp(&b.1))
                });
                let inv = 1.0 / total_w;
                let mut c_prev = 0.0f64;
                let mut tail_dead_p = 0.0f64;
                for (rank, &(w, tok, _, _)) in merged.iter().enumerate() {
                    let p_single = w * inv;
                    let c_curr = (c_prev + p_single).min(1.0);
                    let p_pick = (1.0 - c_prev).powi(3) - (1.0 - c_curr).powi(3);
                    if p_pick > 1e-9 {
                        // Keep all top-12 outcomes and any outcome >= 0.1% exact; fold ultra-rare
                        // low-rank tail (<0.1% probability) into `dead_tok` preserving sum(p) = 1.0.
                        if rank >= 12 && p_pick < 1e-3 {
                            tail_dead_p += p_pick;
                        } else {
                            d3.push((p_pick, tok));
                        }
                    }
                    c_prev = c_curr;
                }
                if tail_dead_p > 1e-9 {
                    if let Some(ex) = d3.iter_mut().find(|x| x.1 == dead_tok) {
                        ex.0 += tail_dead_p;
                    } else {
                        d3.push((tail_dead_p, dead_tok));
                    }
                }
            }
        }

        if d3.is_empty() {
            out.push((1.0, dead_tok));
            return;
        }

        if !is_echo {
            d3.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
            out.extend(d3);
            return;
        }

        // Exact 1-reroll optimal stopping distribution over `D_3` (`E[max(V1, E[V2])]`, matching
        // `expectimax.rs`): keep any Roll 1 outcome with `score >= ev_d3`, otherwise commit blindly
        // to Roll 2 (`p_echo(keep) = p1 * (1 + p_reroll)`, `p_echo(reroll) = p1 * p_reroll`).
        let mut ranked_d3: Vec<(f64, u64, i64, u32)> = d3
            .into_iter()
            .map(|(p, tok)| {
                let (qv, tie) = score_cached(tok);
                (p, tok, qv, tie)
            })
            .collect();
        let sum_p: f64 = ranked_d3.iter().map(|x| x.0).sum();
        let inv = if sum_p > 0.0 { 1.0 / sum_p } else { 1.0 };
        let ev_d3: f64 = ranked_d3
            .iter()
            .map(|&(p_raw, _, qv, _)| (p_raw * inv) * (qv as f64))
            .sum();
        let p_reroll: f64 = ranked_d3
            .iter()
            .filter(|&&(_, _, qv, _)| (qv as f64) < ev_d3 - 1e-6)
            .map(|&(p_raw, _, _, _)| p_raw * inv)
            .sum();
        ranked_d3.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.1.cmp(&b.1))
        });
        for &(p_raw, tok, qv, _) in &ranked_d3 {
            let p1 = p_raw * inv;
            let p_echo = if (qv as f64) >= ev_d3 - 1e-6 {
                p1 * (1.0 + p_reroll)
            } else {
                p1 * p_reroll
            };
            if p_echo > 1e-9 {
                out.push((p_echo, tok));
            }
        }
        out.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
    }
}

