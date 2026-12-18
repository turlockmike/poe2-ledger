//! Universal 20-Slot / 54-Class PoE2 1.0 Legal Actions, Transitions, Depth-N Expectimax, and BiCGSTAB Policy Iteration MDP.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use serde::{Deserialize, Serialize};

use crate::gbdt::{GbdtBank, N_FEATURES};
use crate::state::*;

fn default_greater_transmute() -> f64 {
    0.05
}
fn default_perfect_transmute() -> f64 {
    1.20
}
fn default_alchemy() -> f64 {
    0.15
}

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
    pub greater_augment: f64,
    pub perfect_augment: f64,
    pub greater_regal: f64,
    pub perfect_regal: f64,
    pub g_ess_opulence: f64,
    pub g_ess_haste: f64,
    pub g_ess_alacrity: f64,
    // Rune arbitrage reference prices (Chaos)
    pub greater_iron_rune: f64,
    pub masterwork_rune: f64,
    pub perfect_iron_rune: f64,
    // Normal-base crafting currencies (Chaos)
    #[serde(default = "default_greater_transmute")]
    pub greater_transmute: f64,
    #[serde(default = "default_perfect_transmute")]
    pub perfect_transmute: f64,
    #[serde(default = "default_alchemy")]
    pub alchemy: f64,
    // Diagnostics: count of prices live-resolved vs default fallback in `from_lookup`
    #[serde(default)]
    pub live_resolved: u16,
    #[serde(default)]
    pub fallback_used: u16,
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
            greater_augment: 0.07,
            perfect_augment: 4.37,
            greater_regal: 0.25,
            perfect_regal: 3.35,
            g_ess_opulence: 3.70,
            g_ess_haste: 0.80,
            g_ess_alacrity: 0.15,
            greater_iron_rune: 0.81,
            masterwork_rune: 8.00,
            perfect_iron_rune: 20.47,
            greater_transmute: default_greater_transmute(),
            perfect_transmute: default_perfect_transmute(),
            alchemy: default_alchemy(),
            live_resolved: 0,
            fallback_used: 0,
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

    /// Populate all crafting currency prices from a live Chaos-price lookup closure by canonical PoE2 name,
    /// falling back to defaults only when `lookup_chaos` returns `None` (or non-positive/NaN),
    /// and recording `live_resolved` vs `fallback_used` counts.
    pub fn from_lookup<F>(chaos_per_div: f64, ex_per_div: f64, mut lookup_chaos: F) -> Self
    where
        F: FnMut(&str) -> Option<f64>,
    {
        let mut pr = Self::from_currency_rates(chaos_per_div, ex_per_div);
        let mut live: u16 = 0;
        let mut fb: u16 = 0;

        let mut resolve = |dst: &mut f64, names: &[&str], scale: f64| {
            for &name in names {
                if let Some(v) = lookup_chaos(name)
                    && v.is_finite()
                    && v > 0.0
                {
                    *dst = v * scale;
                    live += 1;
                    return;
                }
            }
            fb += 1;
        };

        resolve(&mut pr.sinistral_exalt, &["Omen of Sinistral Exaltation"], 1.0);
        resolve(&mut pr.dextral_exalt, &["Omen of Dextral Exaltation"], 1.0);
        resolve(&mut pr.greater_exalt_omen, &["Omen of Greater Exaltation"], 1.0);
        resolve(&mut pr.greater_exalt, &["Greater Exalted Orb"], 1.0);
        resolve(&mut pr.perfect_exalt, &["Perfect Exalted Orb"], 1.0);
        resolve(&mut pr.dextral_cryst, &["Omen of Dextral Crystallisation"], 1.0);
        resolve(&mut pr.sinistral_cryst, &["Omen of Sinistral Crystallisation"], 1.0);
        resolve(&mut pr.horror, &["Essence of Horror"], 1.0);
        resolve(&mut pr.eldra, &["Bloodvial of Eldra"], 1.0);
        resolve(&mut pr.sevira, &["Bloodvial of Sevira"], 1.0);
        resolve(&mut pr.rithva, &["Bloodvial of Rithva"], 1.0);
        resolve(&mut pr.komaki, &["Bloodvial of Komaki"], 1.0);
        resolve(&mut pr.hide_35, &["Incurable Hide"], 1.0);
        resolve(&mut pr.hide_50, &["Undying Hide"], 1.0);
        resolve(&mut pr.auric_gold, &["Auric Gold"], 1.0);
        resolve(&mut pr.eternal_gold, &["Eternal Gold"], 1.0);
        resolve(&mut pr.sanguine_iron, &["Sanguine Iron"], 1.0);
        resolve(&mut pr.sovereign_iron, &["Sovereign Iron"], 1.0);
        resolve(&mut pr.raw_bloodstone, &["Raw Bloodstone"], 1.0);
        resolve(&mut pr.dextral_necro, &["Omen of Dextral Necromancy"], 1.0);
        resolve(&mut pr.sinistral_necro, &["Omen of Sinistral Necromancy"], 1.0);
        resolve(&mut pr.rib, &["Preserved Rib"], 1.0);
        resolve(&mut pr.collarbone, &["Preserved Collarbone"], 1.0);
        resolve(&mut pr.jawbone, &["Preserved Jawbone"], 1.0);
        resolve(&mut pr.echoes, &["Omen of Abyssal Echoes"], 1.0);
        resolve(&mut pr.whittling, &["Omen of Whittling"], 1.0);
        resolve(&mut pr.greater_chaos, &["Greater Chaos Orb"], 1.0);
        resolve(&mut pr.perfect_chaos, &["Perfect Chaos Orb"], 1.0);
        resolve(&mut pr.annul, &["Orb of Annulment"], 1.0);
        resolve(&mut pr.fracturing_orb, &["Fracturing Orb"], 1.0);
        resolve(&mut pr.crimson_leather, &["Sanguar Thread", "Crimson Leather"], 1.0);
        resolve(&mut pr.crimson_silver, &["Sanguar Oil", "Crimson Silver"], 1.0);
        resolve(&mut pr.crimson_copper, &["Sanguar Resin", "Crimson Copper"], 1.0);
        resolve(&mut pr.omen_of_light, &["Omen of Light"], 1.0);
        resolve(&mut pr.sinistral_erasure, &["Omen of Sinistral Erasure"], 1.0);
        resolve(&mut pr.dextral_erasure, &["Omen of Dextral Erasure"], 1.0);
        resolve(&mut pr.pe_battle, &["Perfect Essence of Battle"], 1.0);
        resolve(&mut pr.pe_sorcery, &["Perfect Essence of Sorcery"], 1.0);
        resolve(&mut pr.sovereign_alloy, &["Sovereign Alloy"], 1.0);
        resolve(&mut pr.catalysing, &["Omen of Catalysing Exaltation"], 1.0);
        resolve(
            &mut pr.catalyst_20,
            &["Flesh Catalyst", "Neural Catalyst", "Prismatic Catalyst", "Adaptive Catalyst"],
            20.0,
        );
        resolve(&mut pr.greater_augment, &["Greater Orb of Augmentation"], 1.0);
        resolve(&mut pr.perfect_augment, &["Perfect Orb of Augmentation"], 1.0);
        resolve(&mut pr.greater_transmute, &["Greater Orb of Transmutation"], 1.0);
        resolve(&mut pr.perfect_transmute, &["Perfect Orb of Transmutation"], 1.0);
        resolve(&mut pr.greater_regal, &["Greater Regal Orb"], 1.0);
        resolve(&mut pr.perfect_regal, &["Perfect Regal Orb"], 1.0);
        resolve(&mut pr.alchemy, &["Orb of Alchemy"], 1.0);
        resolve(&mut pr.g_ess_opulence, &["Greater Essence of Opulence"], 1.0);
        resolve(&mut pr.g_ess_haste, &["Greater Essence of Haste"], 1.0);
        resolve(&mut pr.g_ess_alacrity, &["Greater Essence of Alacrity"], 1.0);
        resolve(&mut pr.greater_iron_rune, &["Greater Iron Rune"], 1.0);
        resolve(&mut pr.masterwork_rune, &["Masterwork Rune"], 1.0);
        resolve(&mut pr.perfect_iron_rune, &["Perfect Iron Rune"], 1.0);

        pr.live_resolved = live;
        pr.fallback_used = fb;
        pr
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum GreaterEssenceKind {
    Opulence,
    Haste,
    Alacrity,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct GreaterEssenceCap {
    pub kind: GreaterEssenceKind,
    pub side: u8,
    pub fam: u8,
    pub tier: u8,
    pub ilvl: u8,
    pub val: u16,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct EssenceCap {
    pub side: u8,
    pub fam: u8,
    pub tier: u8,
    pub ilvl: u8,
    pub val: u16,
}

/// Data-driven PoE2 1.0 per-slot capabilities populated from `poe2db_1_0.json`
/// (with exact PoE2 1.0 fallback for synthetic fixtures lacking capability tables).
#[derive(Clone, Debug, Default)]
pub struct SlotCapabilities {
    pub initialized: bool,
    pub from_poe2db: bool,
    pub g_essence: Option<GreaterEssenceCap>,
    pub horror: Option<EssenceCap>,
    pub pe_battle: Option<EssenceCap>,
    pub pe_sorcery: Option<EssenceCap>,
    pub sov_alloy: Option<EssenceCap>,
    pub bloodmark_count: u8,
    pub bloodmark_min_ilvl: u8,
    pub bloodmark_outcomes: Vec<(f64, u64)>,
}

impl SlotCapabilities {
    /// Exact PoE2 1.0 fallback when `poe2db_1_0.json` capability tables are not present.
    pub fn fallback(slot_id: u8, slot_key: Option<&str>) -> Self {
        let is_claw = slot_key == Some("Claw");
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

        let g_essence = if is_claw {
            None
        } else if matches!(
            slot_id,
            SLOT_HELMET | SLOT_BOOTS | SLOT_GLOVES | SLOT_RING | SLOT_AMULET
        ) {
            Some(GreaterEssenceCap {
                kind: GreaterEssenceKind::Opulence,
                side: 1,
                fam: FAM_GOOD_RARITY,
                tier: 2,
                ilvl: 40,
                val: 17,
            })
        } else if matches!(slot_id, SLOT_WAND | SLOT_FOCUS) {
            Some(GreaterEssenceCap {
                kind: GreaterEssenceKind::Alacrity,
                side: 1,
                fam: FAM_CAST_SPEED,
                tier: 2,
                ilvl: 60,
                val: 23,
            })
        } else if slot_id == SLOT_STAFF {
            Some(GreaterEssenceCap {
                kind: GreaterEssenceKind::Alacrity,
                side: 1,
                fam: FAM_CAST_SPEED,
                tier: 2,
                ilvl: 60,
                val: 36,
            })
        } else if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW) {
            Some(GreaterEssenceCap {
                kind: GreaterEssenceKind::Haste,
                side: 1,
                fam: FAM_ATK_SPEED,
                tier: 2,
                ilvl: 30,
                val: 15,
            })
        } else if is_attack_weapon_slot(slot_id) {
            Some(GreaterEssenceCap {
                kind: GreaterEssenceKind::Haste,
                side: 1,
                fam: FAM_ATK_SPEED,
                tier: 2,
                ilvl: 60,
                val: 24,
            })
        } else {
            None
        };

        let horror = if matches!(slot_id, SLOT_BOOTS | SLOT_GLOVES) {
            Some(EssenceCap {
                side: 1,
                fam: FAM_HORROR,
                tier: 1,
                ilvl: 1,
                val: 60,
            })
        } else {
            None
        };

        let pe_battle = if is_attack_weapon_slot(slot_id) && !is_claw {
            let fam = if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW) {
                FAM_PROJ_LVL
            } else {
                FAM_MELEE_LVL
            };
            Some(EssenceCap {
                side: 1,
                fam,
                tier: 1,
                ilvl: 72,
                val: if is_2h_martial { 3 } else { 2 },
            })
        } else {
            None
        };

        let pe_sorcery = if slot_id == SLOT_WAND {
            Some(EssenceCap {
                side: 0,
                fam: FAM_SPELL_LVL,
                tier: 1,
                ilvl: 72,
                val: 2,
            })
        } else if slot_id == SLOT_STAFF {
            Some(EssenceCap {
                side: 0,
                fam: FAM_SPELL_LVL,
                tier: 1,
                ilvl: 72,
                val: 3,
            })
        } else {
            None
        };

        let sov_alloy = if is_attack_weapon_slot(slot_id) && !is_claw {
            Some(EssenceCap {
                side: 1,
                fam: FAM_HORROR,
                tier: 1,
                ilvl: 65,
                val: 25,
            })
        } else {
            None
        };

        let (bloodmark_count, bloodmark_min_ilvl, bloodmark_outcomes) = if slot_id == SLOT_BOOTS {
            (
                3,
                65,
                vec![
                    (2.0 / 3.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)),
                    (1.0 / 3.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if slot_id == SLOT_BELT {
            (
                8,
                75,
                vec![
                    (3.0 / 8.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)),
                    (1.0 / 8.0, pack_mod(1, FAM_CHARM_SLOTS, 1, 65, 1, FLG_FRAC)),
                    (4.0 / 8.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if matches!(
            slot_id,
            SLOT_SCEPTRE | SLOT_FOCUS | SLOT_SHIELD | SLOT_QUIVER | SLOT_JEWEL
        ) || is_claw
            || is_axe_or_flail
        {
            (0, 0, Vec::new())
        } else if matches!(slot_id, SLOT_HELMET | SLOT_GLOVES) {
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

        Self {
            initialized: true,
            from_poe2db: false,
            g_essence,
            horror,
            pe_battle,
            pe_sorcery,
            sov_alloy,
            bloodmark_count,
            bloodmark_min_ilvl,
            bloodmark_outcomes,
        }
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
    pub caps: SlotCapabilities,
}

#[inline]
fn catalyst_group_id(fam: u8) -> u8 {
    match fam {
        FAM_GOOD_RES_T1 | FAM_GOOD_RES => FAM_GOOD_RES_T1, // Prismatic Catalyst
        FAM_FLAT_ES | FAM_PCT_ES | FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA => FAM_FLAT_ES, // Defence Catalyst
        _ => fam,
    }
}

#[inline]
fn catalyst_priority(side: u8, fam: u8) -> u8 {
    if side == 0 {
        match fam {
            FAM_GOOD_SPIRIT => 10,
            FAM_SPELL_LVL | FAM_MINION => 9,
            FAM_FLAT_ES | FAM_PCT_ES | FAM_HYB_STUN => 8,
            FAM_FLAT_ATK | FAM_FLAT_ELE => 7,
            FAM_GOOD_LIFE => 6,
            FAM_SPELL_DMG | FAM_BOW_PROJ_DMG => 5,
            FAM_GOOD_MANA => 4,
            FAM_GOOD_RARITY => 3,
            _ => 1,
        }
    } else {
        match fam {
            FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL | FAM_MINION => 10,
            FAM_CAST_SPEED | FAM_ATK_SPEED => 9,
            FAM_CRIT_CHANCE | FAM_CRIT_MULTI => 8,
            FAM_GOOD_RES_T1 | FAM_GOOD_RES => 7,
            FAM_GOOD_CHAOS_RES => 6,
            FAM_GOOD_INT => 5,
            FAM_GOOD_RARITY => 4,
            _ => 1,
        }
    }
}

#[inline]
fn unveil_desirability(tok: u64, meta: &ItemMeta) -> u32 {
    let f = mod_fam(tok);
    let t = mod_tier(tok) as u32;
    let v = mod_val(tok) as u32;
    let is_dead = f == FAM_DEAD_P || f == FAM_DEAD_S || !mod_is_good_for_slot(tok, meta.slot_id);
    if is_dead {
        return 0;
    }
    let base: u32 = match f {
        FAM_DESEC_CB => 9000,
        FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL => 8500 + v * 200,
        FAM_MS => 8000 + v * 40,
        FAM_GOOD_SPIRIT => 7800 + v * 20,
        FAM_FLAT_ES
        | FAM_PCT_ES
        | FAM_HYB_STUN
        | FAM_HYB_LIFE
        | FAM_HYB_MANA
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
        FAM_DESEC_RES_T1 | FAM_GOOD_RES_T1 => 6200 + v * 10,
        FAM_DESEC_S => 5800 + v * 20,
        FAM_GOOD_CHAOS_RES => 5600 + v * 15,
        FAM_GOOD_LIFE => 5400 + v * 5,
        FAM_GOOD_RES => 5000 + v * 10,
        FAM_GOOD_INT => 4800 + v * 10,
        FAM_GOOD_RARITY => 4600 + v * 10,
        FAM_GOOD_MANA => 4200 + v * 4,
        _ => 3000 + v * 5,
    };
    base.saturating_sub(t.saturating_mul(80))
}

impl ModPools {
    #[inline]
    fn prefix_slice(&self, min_i: u8) -> &[PoolEntry] {
        let s: &[PoolEntry] = match min_i {
            0 => &self.p0,
            1..=35 => &self.p35,
            36..=40 => &self.p40,
            41..=44 => &self.p44,
            45..=50 => &self.p50,
            _ => &self.p70,
        };
        if !s.is_empty() {
            s
        } else if !self.p50.is_empty() && min_i >= 44 {
            &self.p50
        } else if !self.p35.is_empty() && min_i > 0 {
            &self.p35
        } else {
            &self.p0
        }
    }

    #[inline]
    fn suffix_slice(&self, min_i: u8) -> &[PoolEntry] {
        let s: &[PoolEntry] = match min_i {
            0 => &self.s0,
            1..=35 => &self.s35,
            36..=40 => &self.s40,
            41..=44 => &self.s44,
            45..=50 => &self.s50,
            _ => &self.s70,
        };
        if !s.is_empty() {
            s
        } else if !self.s50.is_empty() && min_i >= 44 {
            &self.s50
        } else if !self.s35.is_empty() && min_i > 0 {
            &self.s35
        } else {
            &self.s0
        }
    }

    #[inline]
    fn unblocked_prefix_weight(&self, min_i: u8, blocked_mask: u64) -> f64 {
        let mut tot = 0.0f64;
        for e in self.prefix_slice(min_i) {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                tot += e.weight;
            }
        }
        tot
    }

    #[inline]
    fn unblocked_suffix_weight(&self, min_i: u8, blocked_mask: u64) -> f64 {
        let mut tot = 0.0f64;
        for e in self.suffix_slice(min_i) {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_S || (blocked_mask & (1u64 << fam)) == 0 {
                tot += e.weight;
            }
        }
        tot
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

    /// Boost ONLY ONE dominant unblocked catalyst family by 3.5x (PoE2 1.0 single-catalyst rule).
    #[inline]
    fn prefix_outcomes_catalysed(&self, min_i: u8, blocked_mask: u64, out: &mut Vec<(f64, u64)>) {
        out.clear();
        let src = self.prefix_slice(min_i);
        let mut best_group: Option<u8> = None;
        let mut best_prio: u8 = 0;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam != FAM_DEAD_P
                && (blocked_mask & (1u64 << fam)) == 0
                && mod_is_good(e.mod_u64)
            {
                let p = catalyst_priority(0, fam);
                if p > best_prio {
                    best_prio = p;
                    best_group = Some(catalyst_group_id(fam));
                }
            }
        }
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if Some(catalyst_group_id(fam)) == best_group {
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
                let mult = if Some(catalyst_group_id(fam)) == best_group {
                    3.5
                } else {
                    1.0
                };
                out.push((e.weight * mult * inv, e.mod_u64));
            }
        }
    }

    /// Boost ONLY ONE dominant unblocked catalyst family by 3.5x (PoE2 1.0 single-catalyst rule).
    #[inline]
    fn suffix_outcomes_catalysed(&self, min_i: u8, blocked_mask: u64, out: &mut Vec<(f64, u64)>) {
        out.clear();
        let src = self.suffix_slice(min_i);
        if src.is_empty() {
            out.push((1.0, pack_mod(1, FAM_DEAD_S, 4, min_i.max(50), 0, 0)));
            return;
        }
        let mut best_group: Option<u8> = None;
        let mut best_prio: u8 = 0;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam != FAM_DEAD_S
                && (blocked_mask & (1u64 << fam)) == 0
                && mod_is_good(e.mod_u64)
            {
                let p = catalyst_priority(1, fam);
                if p > best_prio {
                    best_prio = p;
                    best_group = Some(catalyst_group_id(fam));
                }
            }
        }
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_S || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if Some(catalyst_group_id(fam)) == best_group {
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
                let mult = if Some(catalyst_group_id(fam)) == best_group {
                    3.5
                } else {
                    1.0
                };
                out.push((e.weight * mult * inv, e.mod_u64));
            }
        }
    }

    /// Exact weighted top-of-K (K=3 no echo, K=6 echo) unveil distribution over real `meta.ilvl`-capped
    /// `p0`/`s0` + `desec_p`/`desec_s` pools respecting `blocked_mask`.
    fn unveil_outcomes(
        &self,
        side: u8,
        blocked_mask: u64,
        meta: &ItemMeta,
        is_echo: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        out.clear();
        let dead_fam = if side == 0 { FAM_DEAD_P } else { FAM_DEAD_S };
        let reg_src = if side == 0 { &self.p0 } else { &self.s0 };
        let desec_src = if side == 0 {
            &self.desec_p
        } else {
            &self.desec_s
        };

        let mut combined: Vec<(f64, u64)> = Vec::with_capacity(reg_src.len() + desec_src.len());
        let mut reg_tot = 0.0f64;
        for e in reg_src {
            let fam = mod_fam(e.mod_u64);
            if fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0 {
                let tok = e.mod_u64 | (FLG_DESEC as u64);
                reg_tot += e.weight;
                combined.push((e.weight, tok));
            }
        }

        // Add slot-specific desecrated mods from poe2db (capped at meta.ilvl, ~33% of total unveil pool weight)
        let mut desec_raw_tot = 0.0f64;
        for e in desec_src {
            let fam = mod_fam(e.mod_u64);
            if mod_ilvl(e.mod_u64) <= meta.ilvl
                && (fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0)
            {
                desec_raw_tot += e.weight;
            }
        }
        if desec_raw_tot > 0.0 {
            let desec_scale = if reg_tot > 0.0 {
                (0.50 * reg_tot) / desec_raw_tot // 0.50 / 1.50 = 33.3% desecrated-exclusive share
            } else {
                1.0
            };
            for e in desec_src {
                let fam = mod_fam(e.mod_u64);
                if mod_ilvl(e.mod_u64) <= meta.ilvl
                    && (fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0)
                {
                    let tok = e.mod_u64 | (FLG_DESEC as u64);
                    combined.push((e.weight * desec_scale, tok));
                }
            }
        }

        if combined.is_empty() {
            out.push((
                1.0,
                pack_mod(side, dead_fam, 4, meta.ilvl.min(65), 0, FLG_DESEC),
            ));
            return;
        }

        // Merge duplicate tokens and collapse all dead buckets into one dead token
        let dead_tok = pack_mod(side, dead_fam, 4, meta.ilvl.min(65), 0, FLG_DESEC);
        let mut merged: Vec<(f64, u64, u32)> = Vec::with_capacity(combined.len());
        let mut total_w = 0.0f64;
        for (w, tok) in combined {
            if w <= 0.0 {
                continue;
            }
            total_w += w;
            let score = unveil_desirability(tok, meta);
            let canon = if score == 0 { dead_tok } else { tok };
            if let Some(existing) = merged.iter_mut().find(|x| x.1 == canon) {
                existing.0 += w;
            } else {
                merged.push((w, canon, score));
            }
        }
        if total_w <= 0.0 {
            out.push((1.0, dead_tok));
            return;
        }

        // Sort best-to-worst so player picks the highest-desirability offer among K choices
        merged.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));

        let k: i32 = if is_echo { 6 } else { 3 };
        let inv = 1.0 / total_w;
        let mut c_prev = 0.0f64;
        for &(w, tok, _) in &merged {
            let p_single = w * inv;
            let c_curr = (c_prev + p_single).min(1.0);
            let p_pick = (1.0 - c_prev).powi(k) - (1.0 - c_curr).powi(k);
            if p_pick > 1e-9 {
                out.push((p_pick, tok));
            }
            c_prev = c_curr;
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
pub const ACT_TRANSMUTE: u8 = 33;
pub const ACT_ALCHEMY: u8 = 34;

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
        ACT_TRANSMUTE => "TRANSMUTE",
        ACT_ALCHEMY => "ALCHEMY",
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
            "",
            "Preserved Jawbone",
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
        CAT_JEWELLERY if slot_id != SLOT_BELT => ("Sanguar Oil", pr.crimson_silver),
        CAT_WEAPON | CAT_QUIVER => ("Sanguar Resin", pr.crimson_copper),
        _ => ("Sanguar Thread", pr.crimson_leather),
    }
}

fn resolve_caps<'a>(meta: &ItemMeta, pools: Option<&'a ModPools>) -> std::borrow::Cow<'a, SlotCapabilities> {
    if let Some(p) = pools
        && p.caps.initialized
    {
        return std::borrow::Cow::Borrowed(&p.caps);
    }
    std::borrow::Cow::Owned(SlotCapabilities::fallback(meta.slot_id, None))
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
    let (open_p, open_s) = st.open_ps(meta.slot_id);
    let (fm35, fm50, bv_nm, bone_nm) = slot_forgemark_names(meta.slot_id);
    let cat = slot_category(meta.slot_id);
    let caps = resolve_caps(meta, pools);
    match act.kind {
        ACT_STOP => {
            if meta.corrupted {
                "STOP & SELL AS-IS (Corrupted — list directly)".into()
            } else if matches!(cat, CAT_JEWELLERY | CAT_QUIVER | CAT_JEWEL) {
                "STOP & SELL AS-IS (list directly — no Q20/Iron Runes)".into()
            } else {
                "STOP & SELL AS-IS (Q20 + cheap Greater Iron Runes <1c; skip Perfect Iron unless warned)".into()
            }
        }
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
        ACT_HIDE_35 => {
            if cat == CAT_JEWEL {
                format!("{fm35} (veil dead Prefix — NOT fractured until unveiled!)")
            } else {
                format!("{fm35} (i35+, veil dead Prefix — NOT fractured until unveiled!)")
            }
        }
        ACT_HIDE_50 => format!("{fm50} (i50+, veil dead Prefix — NOT fractured until unveiled!)"),
        ACT_HIDE_S_35 => {
            if cat == CAT_JEWEL {
                format!("{fm35} (veil dead Suffix — NOT fractured until unveiled!)")
            } else {
                format!("{fm35} (i35+, veil dead Suffix — NOT fractured until unveiled!)")
            }
        }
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
                if (mod_flags(m) & FLG_FRAC) == 0
                    && mod_ilvl(m) > 0
                    && mod_ilvl(m) < lo_i
                {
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
        ACT_FRACTURE => {
            let mut frac_cnt = 0usize;
            for i in 0..(st.len as usize) {
                if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED))
                    == 0
                {
                    frac_cnt += 1;
                }
            }
            format!(
                "Fracturing Orb ({:.1}c — locks 1 random mod of {} permanently)",
                pr.fracturing_orb,
                frac_cnt.max(st.len as usize)
            )
        }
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
            let lvl = caps.pe_battle.map_or(2, |c| c.val);
            format!("{tag}Perfect Essence of Battle (+{lvl} Attack Skills Suffix)")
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
        ACT_TRANSMUTE => {
            if act.grade_perfect {
                "Perfect Orb of Transmutation (Normal -> Magic + i70+ mod)".into()
            } else {
                "Greater Orb of Transmutation (Normal -> Magic + i44+ mod)".into()
            }
        }
        ACT_ALCHEMY => "Orb of Alchemy (Normal -> 4-mod Rare)".into(),
        ACT_AUGMENT => {
            if act.grade_perfect {
                "Perfect Orb of Augmentation (Magic -> adds i70+ 2nd mod)".into()
            } else {
                "Greater Orb of Augmentation (Magic -> adds i44+ 2nd mod)".into()
            }
        }
        ACT_REGAL => {
            if act.grade_perfect {
                "Perfect Regal Orb (Magic -> Rare + 1x i50+ mod)".into()
            } else {
                "Greater Regal Orb (Magic -> Rare + 1x i35+ mod)".into()
            }
        }
        ACT_G_ESSENCE => match caps.g_essence.map(|g| g.kind) {
            Some(GreaterEssenceKind::Haste) => {
                "Greater Essence of Haste (Magic -> Rare + guaranteed Attack Speed S!)".into()
            }
            Some(GreaterEssenceKind::Alacrity) => {
                "Greater Essence of Alacrity (Magic -> Rare + guaranteed Cast Speed S!)".into()
            }
            _ => "Greater Essence of Opulence (Magic -> Rare + guaranteed Rarity S!)".into(),
        },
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
            let lvl = caps.pe_sorcery.map_or(2, |c| c.val);
            format!("{tag}Perfect Essence of Sorcery (+{lvl} Spell Skills Prefix)")
        }
        _ => "STOP".into(),
    }
}

pub fn legal_actions(st: &CraftState, meta: &ItemMeta, pr: &SolverPrices, out: &mut Vec<Action>) {
    legal_actions_with_pools(st, meta, pr, None, out);
}

pub fn legal_actions_with_pools(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: Option<&ModPools>,
    out: &mut Vec<Action>,
) {
    out.clear();
    out.push(Action::stop());
    if meta.corrupted || st.is_unique() {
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
    let caps = resolve_caps(meta, pools);

    // 0a. Normal-Item Base Crafting (ONLY STOP, Greater/Perfect Transmute, Orb of Alchemy)
    if st.is_normal() {
        out.push(Action {
            kind: ACT_TRANSMUTE,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.greater_transmute / cpd,
        });
        out.push(Action {
            kind: ACT_TRANSMUTE,
            grade_perfect: true,
            target_idx: -1,
            cost_d: pr.perfect_transmute / cpd,
        });
        out.push(Action {
            kind: ACT_ALCHEMY,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.alchemy / cpd,
        });
        return;
    }

    // 0b. Magic-Item Base Crafting
    if st.is_magic() {
        if !has_crafted
            && let Some(ge) = caps.g_essence
        {
            let has_fam = (0..(st.len as usize))
                .any(|i| mod_side(st.mods[i]) == ge.side && mod_fam(st.mods[i]) == ge.fam);
            if !has_fam {
                let ge_c = match ge.kind {
                    GreaterEssenceKind::Haste => pr.g_ess_haste,
                    GreaterEssenceKind::Alacrity => pr.g_ess_alacrity,
                    GreaterEssenceKind::Opulence => pr.g_ess_opulence,
                };
                out.push(Action {
                    kind: ACT_G_ESSENCE,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: ge_c / cpd,
                });
            }
        }
        let (p_cnt, s_cnt) = st.count_ps();
        if p_cnt < 1 || s_cnt < 1 {
            out.push(Action {
                kind: ACT_AUGMENT,
                grade_perfect: false,
                target_idx: -1,
                cost_d: pr.greater_augment / cpd,
            });
            out.push(Action {
                kind: ACT_AUGMENT,
                grade_perfect: true,
                target_idx: -1,
                cost_d: pr.perfect_augment / cpd,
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
        if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET) && !has_fm_veiled {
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
        if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET) && !has_fm_veiled {
            out.push(Action {
                kind: ACT_CATALYSE_S,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (dex_c + pr.catalysing + pr.catalyst_20 + pr.greater_exalt) / cpd,
            });
        }
    }

    // 4. Essence of Horror (Boots/Gloves — data-driven from poe2db, protects FLG_FM_VEILED)
    // P1-3: Gate Horror on 1S low-ES (<140) low-MS (<25%) junk boots.
    if caps.horror.is_some() && !has_crafted {
        let allow_horror_base = if meta.slot_id == SLOT_BOOTS {
            let es_proj = projected_es(st, meta, false);
            let mut max_ms = 0u16;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_fam(m) == FAM_MS && mod_val(m) > max_ms {
                    max_ms = mod_val(m);
                }
            }
            meta.sockets >= 2 || es_proj >= 140 || max_ms >= 25
        } else {
            true
        };
        let mut unfrac_s = 0u8;
        if allow_horror_base {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac_s += 1;
                }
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

    // 4b. Martial Weapon Crafted Finishers (data-driven, excludes Claw, protects FLG_FM_VEILED)
    if is_martial_weapon(meta.slot_id)
        && !has_crafted
        && (caps.pe_battle.is_some() || caps.sov_alloy.is_some())
    {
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
            if caps.pe_battle.is_some() && !has_skill_s {
                out.push(Action {
                    kind: ACT_PE_BATTLE,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (pr.pe_battle + dex_c) / cpd,
                });
            }
            if caps.sov_alloy.is_some() {
                out.push(Action {
                    kind: ACT_SOV_ALLOY,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (pr.sovereign_alloy + dex_c) / cpd,
                });
            }
        }
    }

    // 4c. Caster Weapon Crafted Finisher (data-driven, protects FLG_FM_VEILED)
    if caps.pe_sorcery.is_some() && !has_crafted {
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
        let (c35, c50, cbv, has_i50) = if meta.slot_id == SLOT_BELT {
            (pr.hide_35, pr.hide_50, pr.sevira, true)
        } else {
            match cat {
                CAT_JEWELLERY => (pr.auric_gold, pr.eternal_gold, pr.rithva, true),
                CAT_WEAPON => (pr.sanguine_iron, pr.sovereign_iron, pr.komaki, true),
                CAT_QUIVER => (pr.sanguine_iron, pr.sovereign_iron, pr.komaki, true),
                CAT_JEWEL => (pr.raw_bloodstone, pr.raw_bloodstone, 0.0, false),
                _ => (pr.hide_35, pr.hide_50, pr.eldra, true),
            }
        };
        let bv_min_ilvl = if caps.bloodmark_min_ilvl > 0 {
            caps.bloodmark_min_ilvl
        } else if meta.slot_id == SLOT_BELT {
            75
        } else {
            65
        };
        let has_bv_slot = caps.bloodmark_count > 0 && meta.ilvl >= bv_min_ilvl;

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
                if !mod_is_good_for_slot(m, meta.slot_id)
                    && (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0
                {
                    let is_d = (mf & FLG_DESEC) != 0;
                    if dead_s_idx < 0 || (is_d && !dead_s_is_desec) {
                        dead_s_idx = i as i8;
                        dead_s_is_desec = is_d;
                    }
                }
            } else if !mod_is_good_for_slot(m, meta.slot_id)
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
        if dead_s_idx >= 0 {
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
        // 5b. Upgrading Forgemarks (ilvl <= 35, strictly requires mod_tier >= 2!)
        if meta.ilvl <= 35 && !has_fm_veiled && cat != CAT_JEWEL {
            let mut upg_idx: i8 = -1;
            let mut best_prio: u8 = 0;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let mf = mod_flags(m);
                let f = mod_fam(m);
                if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0
                    && mod_is_good_for_slot(m, meta.slot_id)
                    && mod_tier(m) >= 2
                {
                    let prio = if matches!(
                        f,
                        FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL
                    ) {
                        3
                    } else if f == FAM_GOOD_SPIRIT {
                        2
                    } else {
                        1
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

    // 6. Abyssal Desecration (Quiver uses Jawbone; replacement ONLY when item is full!)
    if !has_desecrated && cat != CAT_JEWEL {
        let bone_c = match cat {
            CAT_JEWELLERY => pr.collarbone,
            CAT_WEAPON | CAT_QUIVER => pr.jawbone,
            _ => pr.rib,
        };
        let mut can_replace_s = false;
        let mut can_replace_p = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & FLG_FRAC) == 0 {
                if mod_side(m) == 1 {
                    can_replace_s = true;
                } else {
                    can_replace_p = true;
                }
            }
        }
        let is_full = open_p == 0 && open_s == 0;
        if open_s > 0 || (is_full && can_replace_s) {
            let need_dex = !(open_s > 0 && open_p == 0);
            out.push(Action {
                kind: ACT_RIB_S,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (bone_c + if need_dex { pr.dextral_necro } else { 0.0 }) / cpd,
            });
        }
        if open_p > 0 || (is_full && can_replace_p) {
            let need_sin = !(open_p > 0 && open_s == 0);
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
        if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) > 0 && mod_ilvl(m) < lo_i
        {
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
                if !mod_is_good_for_slot(m, meta.slot_id) {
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
                    if mod_is_good_for_slot(m, meta.slot_id) {
                        unfrac_p_good += 1;
                    } else {
                        unfrac_p_dead += 1;
                    }
                } else if mod_is_good_for_slot(m, meta.slot_id) {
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

    // 7c. Omen of Light + Annul (P2-4: only when an unfractured Desecrated mod exists)
    let has_removable_desecrated = (0..(st.len as usize)).any(|i| {
        let f = mod_flags(st.mods[i]);
        (f & FLG_DESEC) != 0 && (f & FLG_FRAC) == 0
    });
    if has_removable_desecrated && !has_veiled && !has_fm_veiled && cat != CAT_JEWEL {
        out.push(Action {
            kind: ACT_OMEN_LIGHT,
            grade_perfect: false,
            target_idx: -1,
            cost_d: (pr.omen_of_light + pr.annul) / cpd,
        });
    }

    // 8. Orb of Annulment (unrevealed Bloodmarks/Forgemarks ARE removable — only FLG_FRAC is immune!)
    let mut unfrac_cnt = 0u8;
    for i in 0..(st.len as usize) {
        if (mod_flags(st.mods[i]) & FLG_FRAC) == 0 {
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

    // 9. Fracturing Orb (Armour, Jewellery, Weapon, Quiver — >= 4 fracturable non-desecrated mods)
    let mut fracturable_cnt = 0u8;
    for i in 0..(st.len as usize) {
        if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
            fracturable_cnt += 1;
        }
    }
    if !fractured && !has_fm_veiled && cat != CAT_JEWEL && fracturable_cnt >= 4 {
        out.push(Action {
            kind: ACT_FRACTURE,
            grade_perfect: false,
            target_idx: -1,
            cost_d: pr.fracturing_orb / cpd,
        });
    }

    // 10. Honest 1c Chaos Orb reroll (P0-3: replaces phantom ACT_CHAOS_LOOP shortcut)
    let mut has_35 = false;
    let mut has_good_unfrac = false;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if mod_side(m) == 0 && mod_fam(m) == FAM_MS && mod_val(m) >= 35 {
            has_35 = true;
        }
        if (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 && mod_is_good_for_slot(m, meta.slot_id) {
            has_good_unfrac = true;
        }
    }
    let allow_chaos_2mod = st.len == 2
        && !fractured
        && (!has_good_unfrac
            || (meta.slot_id == SLOT_BOOTS
                && meta.sockets >= 2
                && meta.ilvl >= 82
                && meta.base_es >= 50
                && !has_35));
    if !has_veiled
        && !has_fm_veiled
        && st.len >= 1
        && ((!fractured && (st.len == 1 || allow_chaos_2mod))
            || (fractured && unfrac_cnt == 1))
    {
        out.push(Action {
            kind: ACT_CHAOS_1C,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 1.0 / cpd,
        });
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

#[inline]
fn prune_states_top_k(states: &mut Vec<(f64, CraftState)>, max_k: usize) {
    if states.len() <= max_k {
        return;
    }
    states.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
    states.truncate(max_k);
    let tot: f64 = states.iter().map(|&(p, _)| p).sum();
    if tot > 0.0 {
        let inv = 1.0 / tot;
        for item in states.iter_mut() {
            item.0 *= inv;
        }
    }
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
    let caps = resolve_caps(meta, Some(pools));

    match act.kind {
        ACT_STOP => {
            out.push((1.0, *st));
        }
        ACT_TRANSMUTE => {
            // PoE2 1.0: Greater Transmute = i44+, Perfect Transmute = i70+ (Normal -> 1-mod Magic)
            let tr_min_i: u8 = if act.grade_perfect { 70 } else { 44 };
            let magic = st.as_magic();
            let blk = magic.prefix_blocked_mask();
            let sblk = magic.suffix_blocked_mask();
            pools.prefix_outcomes(tr_min_i, blk, false, pbuf);
            pools.suffix_outcomes(tr_min_i, sblk, false, pbuf2);
            let p_share = if !pbuf.is_empty() && !pbuf2.is_empty() {
                0.50
            } else if !pbuf.is_empty() {
                1.0
            } else {
                0.0
            };
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, p_share * pr, magic.with_added(tok));
            }
            for &(pr, tok) in pbuf2.iter() {
                add_trans(out, (1.0 - p_share) * pr, magic.with_added(tok));
            }
        }
        ACT_ALCHEMY => {
            // PoE2 1.0: Orb of Alchemy upgrades Normal -> 4-mod Rare (2P+2S on Jewels; 50% 2P+2S / 25% 3P+1S / 25% 1P+3S on 6-mod gear)
            let rare = st.as_rare();
            let (max_p, max_s) = slot_max_ps(meta.slot_id);
            let combos: &[(f64, u8, u8)] = if max_p >= 3 && max_s >= 3 {
                &[(0.50, 2, 2), (0.25, 3, 1), (0.25, 1, 3)]
            } else {
                &[(1.0, 2, 2)]
            };
            let mut cur: Vec<(f64, CraftState)> = Vec::with_capacity(16);
            let mut nxt: Vec<(f64, CraftState)> = Vec::with_capacity(64);
            for &(combo_p, np, ns) in combos {
                cur.clear();
                cur.push((1.0, rare));
                for _ in 0..np {
                    nxt.clear();
                    for &(p0, s0) in &cur {
                        let blk = s0.prefix_blocked_mask();
                        pools.prefix_outcomes(0, blk, false, pbuf);
                        for &(dp, tok) in pbuf.iter() {
                            add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                        }
                    }
                    prune_states_top_k(&mut nxt, 10);
                    std::mem::swap(&mut cur, &mut nxt);
                }
                for _ in 0..ns {
                    nxt.clear();
                    for &(p0, s0) in &cur {
                        let sblk = s0.suffix_blocked_mask();
                        pools.suffix_outcomes(0, sblk, false, pbuf);
                        for &(dp, tok) in pbuf.iter() {
                            add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                        }
                    }
                    prune_states_top_k(&mut nxt, 12);
                    std::mem::swap(&mut cur, &mut nxt);
                }
                for &(p_st, s_fin) in &cur {
                    add_trans(out, combo_p * p_st, s_fin);
                }
            }
            prune_states_top_k(out, 24);
        }
        ACT_ANNUL => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                // PoE2 1.0: only already-fractured mods (FLG_FRAC) are immune to Annulment;
                // unrevealed Bloodmarks/Forgemarks (FLG_FM_VEILED) CAN be deleted!
                if (mod_flags(st.mods[i]) & FLG_FRAC) == 0 {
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
            let mut idxs = [0usize; 6];
            let mut cnt = 0usize;
            for k in 0..(st.len as usize) {
                let m = st.mods[k];
                if (mod_flags(m) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                    idxs[cnt] = k;
                    cnt += 1;
                }
            }
            if cnt < 4 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &k in idxs.iter().take(cnt) {
                let m = st.mods[k];
                add_trans(out, pr, st.with_replaced(k, m | (FLG_FRAC as u64)));
            }
        }
        ACT_CHAOS_LOOP => {
            // Disabled phantom shortcut (P0-3); kept only for enum/const compatibility.
        }
        ACT_CHAOS_1C => {
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                if (mod_flags(st.mods[i]) & FLG_FRAC) == 0 {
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
                let sblk = tmp.suffix_blocked_mask();
                let p_tot = if p_open {
                    pools.unblocked_prefix_weight(0, blk)
                } else {
                    0.0
                };
                let s_tot = if s_open {
                    pools.unblocked_suffix_weight(0, sblk)
                } else {
                    0.0
                };
                let tot = p_tot + s_tot;
                if tot <= 0.0 {
                    continue;
                }
                if p_tot > 0.0 {
                    let ps = p_tot / tot;
                    pools.prefix_outcomes(0, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * ps * pr, tmp.with_added(tok));
                    }
                }
                if s_tot > 0.0 {
                    let ss = s_tot / tot;
                    pools.suffix_outcomes(0, sblk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * ss * pr, tmp.with_added(tok));
                    }
                }
            }
            prune_states_top_k(out, 28);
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
                    || fam1 == FAM_FLAT_ELE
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
            let (ilvl, val) = caps.horror.map_or((1, 60), |c| (c.ilvl, c.val));
            let hor = pack_mod(1, FAM_HORROR, 1, ilvl, val, FLG_CRAFTED);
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
                    if !caps.bloodmark_outcomes.is_empty() {
                        for &(p0, s0) in &cur {
                            for &(dp, tok) in &caps.bloodmark_outcomes {
                                add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                            }
                        }
                    } else {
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
                    }
                } else if mod_side(vm) == 1 {
                    let mi = if cat == CAT_JEWEL {
                        0
                    } else if vfam == FAM_HIDE50_VEIL {
                        50
                    } else {
                        35
                    };
                    for &(p0, s0) in &cur {
                        let sblk = s0.suffix_blocked_mask();
                        pools.suffix_outcomes(mi, sblk, true, pbuf);
                        for &(dp, tok) in pbuf.iter() {
                            add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                        }
                    }
                } else {
                    let mi = if cat == CAT_JEWEL {
                        0
                    } else if vfam == FAM_HIDE50_VEIL {
                        50
                    } else {
                        35
                    };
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
            let (open_p, open_s) = st.open_ps(meta.slot_id);
            if open_p > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            if open_s > 0 {
                return;
            }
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
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, veil));
            }
        }
        ACT_RIB_S => {
            let veil = pack_mod(1, FAM_DESEC_VEIL, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (open_p, open_s) = st.open_ps(meta.slot_id);
            if open_s > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            if open_p > 0 {
                return;
            }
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
            let side = mod_side(vm);
            let blk = if side == 0 {
                base.prefix_blocked_mask()
            } else {
                base.suffix_blocked_mask()
            };
            pools.unveil_outcomes(side, blk, meta, is_echo, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, base.with_added(tok));
            }
        }
        ACT_WHITTLE_G | ACT_WHITTLE_P => {
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0
                    && mod_ilvl(m) > 0
                    && mod_ilvl(m) < lo_i
                {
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
                let blk = tmp.prefix_blocked_mask();
                let sblk = tmp.suffix_blocked_mask();
                let p_share = if p_open && !s_open {
                    1.0
                } else if !p_open {
                    0.0
                } else {
                    let p_w = pools.unblocked_prefix_weight(min_i, blk);
                    let s_w = pools.unblocked_suffix_weight(min_i, sblk);
                    let tot_w = p_w + s_w;
                    if tot_w > 0.0 { p_w / tot_w } else { 0.5 }
                };
                if p_share > 0.0 {
                    pools.prefix_outcomes(min_i, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * p_share * pr, tmp.with_added(tok));
                    }
                }
                if 1.0 - p_share > 0.0 {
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
                if mod_side(m) == target_side && (mod_flags(m) & FLG_FRAC) == 0 {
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
                let blk = tmp.prefix_blocked_mask();
                let sblk = tmp.suffix_blocked_mask();
                let p_share = if p_open && !s_open {
                    1.0
                } else if !p_open {
                    0.0
                } else {
                    let p_w = pools.unblocked_prefix_weight(35, blk);
                    let s_w = pools.unblocked_suffix_weight(35, sblk);
                    let tot_w = p_w + s_w;
                    if tot_w > 0.0 { p_w / tot_w } else { 0.5 }
                };
                if p_share > 0.0 {
                    pools.prefix_outcomes(35, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * p_share * pr, tmp.with_added(tok));
                    }
                }
                if 1.0 - p_share > 0.0 {
                    pools.suffix_outcomes(35, sblk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * (1.0 - p_share) * pr, tmp.with_added(tok));
                    }
                }
            }
        }
        ACT_PE_BATTLE => {
            let Some(cap) = caps.pe_battle else {
                return;
            };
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
            let tok = pack_mod(cap.side, cap.fam, cap.tier, cap.ilvl, cap.val, FLG_CRAFTED);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, tok));
            }
        }
        ACT_SOV_ALLOY => {
            let Some(cap) = caps.sov_alloy else {
                return;
            };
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
            let tok = pack_mod(cap.side, cap.fam, cap.tier, cap.ilvl, cap.val, FLG_CRAFTED);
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
            if mod_tier(m) < 2 {
                return;
            }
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
            // PoE2 1.0: Greater Augment = i44+, Perfect Augment = i70+ (with Family Retention in ModPools!)
            let aug_min_i: u8 = if act.grade_perfect { 70 } else { 44 };
            let (p_cnt, s_cnt) = st.count_ps();
            if p_cnt < 1 {
                let blk = st.prefix_blocked_mask();
                pools.prefix_outcomes(aug_min_i, blk, false, pbuf);
                if pbuf.is_empty() && aug_min_i > 0 {
                    pools.prefix_outcomes(0, blk, false, pbuf);
                }
                for &(pr, tok) in pbuf.iter() {
                    add_trans(out, pr, st.with_added(tok));
                }
            } else if s_cnt < 1 {
                let sblk = st.suffix_blocked_mask();
                pools.suffix_outcomes(aug_min_i, sblk, false, pbuf);
                if pbuf.is_empty() && aug_min_i > 0 {
                    pools.suffix_outcomes(0, sblk, false, pbuf);
                }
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
            let Some(ge) = caps.g_essence else {
                return;
            };
            let rare = st.as_rare();
            let tok = pack_mod(ge.side, ge.fam, ge.tier, ge.ilvl, ge.val, FLG_CRAFTED);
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
            let Some(cap) = caps.pe_sorcery else {
                return;
            };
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
            let tok = pack_mod(cap.side, cap.fam, cap.tier, cap.ilvl, cap.val, FLG_CRAFTED);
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
            || (FAM_FLAT_EV..=FAM_FLAT_ELE).contains(&f)
        {
            if f == FAM_FLAT_ES && mod_tier(m) >= 5 {
                let il = if mod_ilvl(m) < 20 { 8 } else { 35 };
                return pack_mod(0, FAM_FLAT_ES, 6, il, mod_val(m), flg);
            }
            return m;
        }
        let il = if !collapse_s_ilvl {
            mod_ilvl(m)
        } else if mod_ilvl(m) < 45 {
            35
        } else {
            60
        };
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
    let il = if !collapse_s_ilvl {
        mod_ilvl(m)
    } else if (flg & FLG_FRAC) == 0 {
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
    let mut has_whittle_target = false;
    let n = st.len as usize;
    for i in 0..n {
        let m = st.mods[i];
        if (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 && !mod_is_good(m) {
            let il = mod_ilvl(m);
            if il > 0 && il <= 55 {
                has_whittle_target = true;
                break;
            }
        }
    }
    let collapse = !has_whittle_target;
    let mut ns = CraftState::empty();
    ns.len = st.len;
    ns.rarity = st.rarity;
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
    pools: &ModPools,
    is_root: bool,
    out: &mut Vec<Action>,
) {
    legal_actions_with_pools(st, meta, pr, Some(pools), out);
    if meta.corrupted || st.is_unique() || st.is_normal() || st.is_magic() {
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
                ACT_STOP | ACT_ANNUL | ACT_CHAOS_1C => true,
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
        && !out.iter().any(|a| a.kind == ACT_CHAOS_1C)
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
            if (mod_flags(st.mods[i]) & FLG_FRAC) == 0 {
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
            let sblk = tmp.suffix_blocked_mask();
            let p_tot = if p_open {
                pools.unblocked_prefix_weight(0, blk)
            } else {
                0.0
            };
            let s_tot = if s_open {
                pools.unblocked_suffix_weight(0, sblk)
            } else {
                0.0
            };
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
    if matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) && out.len() > 48 {
        let mut kept_sum = 0.0f64;
        out.retain(|&(p, _)| {
            if p >= 0.0005 {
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
        legal_actions_with_pools(&st, &self.meta, &self.pr, Some(self.pools), &mut acts);

        let (op, os) = st.open_ps(self.meta.slot_id);
        if st.is_rare()
            && self.meta.slot_id == SLOT_BOOTS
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
                    a.kind == ACT_STOP || a.kind == ACT_ANNUL || a.kind == ACT_CHAOS_1C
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
            let next_d = if matches!(
                act.kind,
                ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO | ACT_UNVEIL_FM | ACT_TRANSMUTE | ACT_AUGMENT
            ) {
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
    legal_actions_with_pools(&root, &meta, &pr, Some(pools), &mut root_acts);

    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(64);
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(root_acts.len());

    for act in root_acts {
        let lbl = action_label_with_pools(&root, &act, &meta, &pr, Some(pools));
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
        let root_next_d = if matches!(
            act.kind,
            ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO | ACT_UNVEIL_FM | ACT_TRANSMUTE | ACT_AUGMENT
        ) {
            depth
        } else {
            depth.saturating_sub(1)
        };
        let mut ev = -act.cost_d;
        let mut outs = Vec::with_capacity(trans.len().min(6));
        for &(p, ns) in &trans {
            let (sv, sa) = eng.solve(ns, root_next_d);
            ev += p * sv;
            if outs.len() < 6 {
                let nb = if sa.kind == ACT_STOP {
                    "STOP".to_string()
                } else {
                    action_label_with_pools(&ns, &sa, &meta, &pr, Some(pools))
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

struct MdpFrontierExpectimax<'a> {
    meta: ItemMeta,
    pr: SolverPrices,
    pools: &'a ModPools,
    bank: Option<&'a GbdtBank>,
    eval_cache: FastMap<(u64, u64), (f64, f64)>,
    memo: FastMap<ExpKey, f64>,
    scratch: MdpScratch,
    nodes_left: usize,
}

impl<'a> MdpFrontierExpectimax<'a> {
    #[inline]
    fn eval_q50(&mut self, st: &CraftState) -> f64 {
        let fh = eval_feature_hash(st, &self.meta);
        if let Some(&(_, p50)) = self.eval_cache.get(fh, fh.0) {
            return p50;
        }
        let v = eval_state_quantiles(st, &self.meta, self.bank);
        self.eval_cache.insert(fh, fh.0, v, |k| k.0);
        v.1
    }

    fn solve(&mut self, st: CraftState, d: u8) -> f64 {
        if d == 0 || self.nodes_left == 0 {
            return self.eval_q50(&st);
        }
        let ek = ExpKey { st, d };
        let eh = ek.hash();
        if let Some(&v) = self.memo.get(ek, eh) {
            return v;
        }
        self.nodes_left -= 1;
        let mut best_v = self.eval_q50(&st);
        let mut acts = Vec::with_capacity(20);
        mdp_legal_actions(&st, &self.meta, &self.pr, self.pools, false, &mut acts);
        let mut trans = Vec::with_capacity(32);

        for act in acts {
            if act.kind == ACT_STOP {
                continue;
            }
            mdp_transitions(&st, &act, &self.meta, self.pools, &mut self.scratch, &mut trans);
            if trans.is_empty() {
                continue;
            }
            let next_d = if matches!(act.kind, ACT_TRANSMUTE | ACT_AUGMENT) {
                d
            } else {
                d - 1
            };
            let mut ev = -act.cost_d;
            if next_d == 0 {
                for &(p, ns) in &trans {
                    ev += p * self.eval_q50(&ns);
                }
            } else {
                for &(p, ns) in &trans {
                    ev += p * self.solve(ns, next_d);
                }
            }
            if ev > best_v + 1e-6 {
                best_v = ev;
            }
        }
        self.memo.insert(ek, eh, best_v, |k| k.hash());
        best_v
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
    let mut depth_of: Vec<u8> = Vec::with_capacity(max_states);
    depth_of.push(0);
    let mut mass_of: Vec<u64> = Vec::with_capacity(max_states);
    mass_of.push(1_000_000_000u64);
    let mut idx_of: FastMap<CraftState, usize> =
        FastMap::with_capacity(max_states, CraftState::empty(), 0);
    idx_of.insert(r0, r0.fx_hash(), 0, |k| k.fx_hash());
    let mut adj: Vec<Vec<ActionEdges>> = vec![Vec::new(); max_states];
    let mut expanded: Vec<bool> = vec![false; max_states];
    let mut truncated: Vec<bool> = vec![false; max_states];
    // Priority key: (depth_tier, mass_u, sid) so ALL depth-1 children of root expand before
    // deep subtrees can starve low-branching vs high-branching root actions (P0-4).
    let mut heap: BinaryHeap<(u8, u64, usize)> = BinaryHeap::with_capacity(max_states);
    heap.push((u8::MAX, 1_000_000_000u64, 0usize));

    let mut acts = Vec::with_capacity(24);
    let mut scratch = MdpScratch {
        pbuf: Vec::with_capacity(28),
        pbuf2: Vec::with_capacity(28),
        raw: Vec::with_capacity(64),
    };
    let mut trans = Vec::with_capacity(64);

    while let Some((_tier, mass_u, sid)) = heap.pop() {
        if expanded[sid] {
            continue;
        }
        expanded[sid] = true;
        if states.len() >= max_states && depth_of[sid] >= 2 {
            truncated[sid] = true;
            continue;
        }
        let st = states[sid];
        mdp_legal_actions(&st, &meta, &pr, pools, sid == 0, &mut acts);
        acts.sort_by_key(|a| match a.kind {
            ACT_STOP
            | ACT_TRANSMUTE
            | ACT_AUGMENT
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
            // On a 1-mod Magic root (sid == 0), do not penalize AUGMENT with an extra Rare-crafting
            // depth hop so AUGMENT->REGAL/G_ESSENCE competes at the exact same BFS tier (depth 1)
            // as direct REGAL/G_ESSENCE without blowing up Normal->Transmute->Augment fan-out!
            let edge_depth = if sid == 0 && act.kind == ACT_AUGMENT {
                0
            } else {
                depth_of[sid].saturating_add(1)
            };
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
                    depth_of.push(edge_depth);
                    let child_tier = if ns.is_normal() || ns.is_magic() {
                        u8::MAX.saturating_sub(edge_depth.min(2))
                    } else {
                        u8::MAX.saturating_sub(edge_depth.saturating_add(1).min(3))
                    };
                    let p_prio = if depth_of[sid] <= 1 { p.sqrt() } else { p };
                    let cm = ((mass_f * p_prio * 0.90) * 1e9).round() as u64;
                    let cm_clamped = cm.max(1);
                    mass_of.push(cm_clamped);
                    heap.push((child_tier, cm_clamped, id));
                    id
                };
                edges.push((p, nid));
            }
            if overflow {
                truncated[sid] = true;
            } else if !edges.is_empty() {
                acts_out.push((act, edges));
            }
        }
        adj[sid] = acts_out;
    }

    let stop_act = Action::stop();
    let n = states.len();
    adj.truncate(n);
    expanded.truncate(n);
    truncated.truncate(n);
    for (s, slot) in adj.iter_mut().enumerate() {
        if !expanded[s] {
            truncated[s] = true;
        }
        if slot.is_empty() {
            slot.push((stop_act, Vec::new()));
        }
    }

    let mut q30_vals = vec![0.0f64; n];
    let mut q50_vals = vec![0.0f64; n];
    let mut eval_cache: FastMap<(u64, u64), (f64, f64)> =
        FastMap::with_capacity(4096, (u64::MAX, u64::MAX), (0.0, 0.0));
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

    // P0-4: Evaluate truncated frontier states with a fast shared-memo bounded Expectimax fallback
    // (depth = 2) so budget truncation NEVER collapses frontier states to immediate STOP value.
    let mut term_q50 = q50_vals.clone();
    let mut term_q30 = q30_vals.clone();
    let any_truncated = (1..n).any(|s| truncated[s]);
    if any_truncated {
        let mut f_eng = MdpFrontierExpectimax {
            meta,
            pr,
            pools,
            bank,
            eval_cache,
            memo: FastMap::with_capacity(
                16384,
                ExpKey {
                    st: CraftState::empty(),
                    d: 255,
                },
                0.0,
            ),
            scratch,
            nodes_left: 20_000,
        };
        let mut frontier: Vec<usize> = (1..n).filter(|&s| truncated[s]).collect();
        // Evaluate highest-probability shallow frontier states FIRST so budget never runs out
        // on low-mass tail states while starving AUGMENT -> G_ESSENCE / REGAL branches!
        frontier.sort_unstable_by(|&a, &b| {
            depth_of[a]
                .cmp(&depth_of[b])
                .then_with(|| mass_of[b].cmp(&mass_of[a]))
                .then_with(|| states[a].len.cmp(&states[b].len))
        });
        for s in frontier {
            if f_eng.nodes_left == 0 {
                break;
            }
            let st_s = states[s];
            // Normal/Magic states and shallow Rare states (depth <= 1, len <= 3) get d=2;
            // deeper/larger Rare frontier states get fast 1-step lookahead (d=1) so the 20k
            // budget covers hundreds of high-mass branches instead of burning out on 50 tail states.
            let fallback_d = if st_s.is_normal() || st_s.is_magic() || (depth_of[s] <= 1 && st_s.len <= 3) {
                2u8
            } else {
                1u8
            };
            let fv = f_eng.solve(st_s, fallback_d);
            if fv > term_q50[s] + 1e-6 {
                let ratio = if q50_vals[s] > 1e-6 {
                    (q30_vals[s] / q50_vals[s]).clamp(0.5, 1.0)
                } else {
                    0.75
                };
                term_q50[s] = fv;
                term_q30[s] = q30_vals[s].max((fv * ratio).min(fv));
            }
        }
    }

    let mut pol_idx: Vec<usize> = (0..n)
        .map(|s| {
            adj[s]
                .iter()
                .position(|(a, _)| a.kind == ACT_STOP)
                .unwrap_or(0)
        })
        .collect();
    let mut v = term_q50.clone();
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
                    term_q50[s]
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
                    term_q50[s]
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
                term_q50[s]
            } else {
                -act.cost_d
            };
        }
        solve_linear_policy(n, &adj, &pol_idx, &rhs, &mut v);
    }

    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        rhs[s] = if act.kind == ACT_STOP || edges.is_empty() {
            term_q50[s]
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
            m2_rhs[s] = term_q50[s] * term_q50[s];
            fl_rhs[s] = term_q30[s];
        } else {
            let r = -act.cost_d;
            c_rhs[s] = act.cost_d;
            m2_rhs[s] = 2.0 * r * v[s] - r * r;
            fl_rhs[s] = r;
        }
    }
    let mut c_vec = vec![0.0f64; n];
    let mut m2_vec: Vec<f64> = v.iter().map(|&x| x * x).collect();
    let mut v_floor = term_q30.clone();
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
            let ex = term_q50[cur];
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
        let lbl = action_label_with_pools(&states[0], act, &meta, &pr, Some(pools));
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
                action_label_with_pools(&states[ns], nb_act, &meta, &pr, Some(pools))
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

    #[test]
    fn test_p0_1_rarity_normal_unique_mirrored_unidentified() {
        let pdb = crate::poe2db::Poe2Db::empty();
        let pr = SolverPrices::default();
        let mut acts = Vec::new();

        let normal_txt = "Item Class: Boots\nRarity: Normal\nSuperior Sekhema Sandals\n--------\nEnergy Shield: 83\nItem Level: 82\n";
        let parsed_n = crate::parser::parse_poe2_item(normal_txt, &pdb).unwrap();
        assert_eq!(parsed_n.base_type, "Sekhema Sandals");
        let (st_n, meta_n) = crate::parser::state_from_parsed(&parsed_n);
        assert!(st_n.is_normal());
        assert!(!st_n.is_magic());
        assert!(!meta_n.corrupted);
        legal_actions(&st_n, &meta_n, &pr, &mut acts);
        let kinds: Vec<u8> = acts.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, vec![ACT_STOP, ACT_TRANSMUTE, ACT_TRANSMUTE, ACT_ALCHEMY]);

        for bad_txt in [
            "Item Class: Boots\nRarity: Unique\nWanderlust\nWrapped Sandals\n--------\nItem Level: 82\n",
            "Item Class: Boots\nRarity: Rare\nDoom Stride\nSekhema Sandals\n--------\nItem Level: 82\n--------\nMirrored\n",
            "Item Class: Boots\nRarity: Rare\nSekhema Sandals\n--------\nItem Level: 82\n--------\nUnidentified\n",
        ] {
            let p = crate::parser::parse_poe2_item(bad_txt, &pdb).unwrap();
            let (st, meta) = crate::parser::state_from_parsed(&p);
            assert!(meta.corrupted, "must be uncraftable: {bad_txt}");
            legal_actions(&st, &meta, &pr, &mut acts);
            assert_eq!(acts.len(), 1);
            assert_eq!(acts[0].kind, ACT_STOP);
        }
    }

    #[test]
    fn test_p0_2_family_retention_p70() {
        let json = r#"{
          "Boots (INT)": {
            "prefix": [
              {
                "family": "BaseLocalDefences",
                "tiers": [
                  {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Resplendent"},
                  {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "+(20—30) to maximum Energy Shield", "name": "Shining"}
                ]
              },
              {
                "family": "MovementVelocity",
                "tiers": [
                  {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
                  {"ilvl": 44, "weight": 1000, "weight_known": true, "str": "25% increased Movement Speed", "name": "Sprinter's"}
                ]
              }
            ],
            "suffix": []
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
        // Family retention: BaseLocalDefences max tier is i60 (< 70), MUST stay in p70!
        let mut out = Vec::new();
        pools.prefix_outcomes(70, 0, false, &mut out);
        assert!(
            out.iter().any(|&(_, m)| mod_fam(m) == FAM_FLAT_ES),
            "p70 must retain BaseLocalDefences family via PoE2 Family-Retention Rule!"
        );
        assert!(out.iter().any(|&(_, m)| mod_fam(m) == FAM_MS && mod_val(m) == 35));
    }

    #[test]
    fn test_p0_3_greater_essence_rules_and_talisman() {
        assert_eq!(slot_key_to_short("Talisman"), "quarterstaff");
        assert!(is_attack_weapon_slot(slot_key_to_id("Talisman")));

        let pr = SolverPrices::default();
        let mut acts = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();

        // Magic Ring with 1 prefix -> Opulence legal, sets FLG_CRAFTED, val=17, ilvl=40
        let ring_magic = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0)])
            .with_rarity(RARITY_MAGIC);
        let ring_meta = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 82,
            ..ItemMeta::default()
        };
        let ring_pools = ModPools {
            caps: SlotCapabilities::fallback(SLOT_RING, Some("Ring")),
            ..ModPools::default()
        };
        legal_actions_with_pools(&ring_magic, &ring_meta, &pr, Some(&ring_pools), &mut acts);
        let ge_act = acts.iter().find(|a| a.kind == ACT_G_ESSENCE).copied().expect("Opulence legal on Magic Ring");
        transitions(&ring_magic, &ge_act, &ring_meta, &ring_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let ns = trans[0].1;
        assert!(ns.is_rare());
        let added = (0..(ns.len as usize))
            .map(|i| ns.mods[i])
            .find(|&m| mod_fam(m) == FAM_GOOD_RARITY)
            .expect("Opulence added rarity");
        assert_ne!(mod_flags(added) & FLG_CRAFTED, 0, "must set FLG_CRAFTED");
        assert_eq!(mod_val(added), 17);
        assert_eq!(mod_ilvl(added), 40);

        // Already has Rarity -> Opulence blocked!
        let ring_has_rar = CraftState::from_slice(&[pack_mod(1, FAM_GOOD_RARITY, 2, 40, 17, 0)])
            .with_rarity(RARITY_MAGIC);
        legal_actions_with_pools(&ring_has_rar, &ring_meta, &pr, Some(&ring_pools), &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_G_ESSENCE));

        // Body Armour / Belt / Sceptre / Claw -> NO ACT_G_ESSENCE!
        for (sk, sid) in [
            ("Body Armour (INT)", SLOT_BODY),
            ("Belt", SLOT_BELT),
            ("Sceptre", SLOT_SCEPTRE),
            ("Claw", SLOT_SWORD),
            ("Quiver", SLOT_QUIVER),
        ] {
            let st = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0)])
                .with_rarity(RARITY_MAGIC);
            let meta = ItemMeta { slot_id: sid, ilvl: 82, ..ItemMeta::default() };
            let pools = ModPools {
                caps: SlotCapabilities::fallback(sid, Some(sk)),
                ..ModPools::default()
            };
            legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
            assert!(!acts.iter().any(|a| a.kind == ACT_G_ESSENCE), "{sk} must NOT allow G_ESSENCE");
        }
    }

    #[test]
    fn test_p0_5_p0_6_p0_7_p0_8_p0_9_p0_10_core_mechanics() {
        let pr = SolverPrices::default();
        let mut acts = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();

        // P0-5: Quiver uses Jawbone; non-full 4-mod Rare (1P+3S) cannot replace suffix via ACT_RIB_S
        let q_st = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ATK, 1, 60, 20, 0),
            pack_mod(1, FAM_DEAD_S, 4, 40, 0, 0),
            pack_mod(1, FAM_GOOD_RES, 3, 50, 30, 0),
            pack_mod(1, FAM_GOOD_INT, 2, 50, 25, 0),
        ]);
        let q_meta = ItemMeta { slot_id: SLOT_QUIVER, ilvl: 82, ..ItemMeta::default() };
        let q_pools = ModPools {
            caps: SlotCapabilities::fallback(SLOT_QUIVER, Some("Quiver")),
            ..ModPools::default()
        };
        legal_actions_with_pools(&q_st, &q_meta, &pr, Some(&q_pools), &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_RIB_S), "4-mod Rare with open P must NOT replace suffix via RIB_S");
        let rib_p = acts.iter().find(|a| a.kind == ACT_RIB_P).expect("open P allows RIB_P");
        assert!(action_label(&q_st, rib_p, &q_meta, &pr).contains("Preserved Jawbone"));

        // P0-6: Belt cannot Catalyse; Ring can
        let belt_st = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 90, 0)]);
        let belt_meta = ItemMeta { slot_id: SLOT_BELT, ilvl: 74, ..ItemMeta::default() };
        legal_actions(&belt_st, &belt_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_CATALYSE_P || a.kind == ACT_CATALYSE_S));

        // P0-7: Belt Sevira blocked at ilvl 74, legal at ilvl 75; ACT_HIDE_S_35 always legal with dead suffix
        let belt_dead_s = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_LIFE, 1, 60, 90, 0),
            pack_mod(1, FAM_DEAD_S, 4, 40, 0, 0),
        ]);
        legal_actions(&belt_dead_s, &belt_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira blocked at ilvl 74");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_35), "HIDE_S_35 always allowed when dead_s exists");
        let belt_meta75 = ItemMeta { slot_id: SLOT_BELT, ilvl: 75, ..ItemMeta::default() };
        legal_actions(&belt_dead_s, &belt_meta75, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira legal at ilvl 75");

        // PoE2 1.0 Invariant: unrevealed FLG_FM_VEILED is NOT fractured yet, so ACT_ANNUL & ACT_HORROR
        // CAN remove/overwrite it; once unveiled (FLG_FRAC), it IS strictly immune!
        let fm_only_s = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED),
        ]);
        let boot_meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 82, sockets: 2, base_es: 83, ..ItemMeta::default() };
        legal_actions(&fm_only_s, &boot_meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_HORROR), "Horror CAN overwrite unrevealed FLG_FM_VEILED (not fractured yet!)");
        let annul_act = Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: 0.25 };
        let boot_pools = ModPools { caps: SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)")), ..ModPools::default() };
        transitions(&fm_only_s, &annul_act, &boot_meta, &boot_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 2, "Annul on 1 normal + 1 unrevealed Bloodmark must have 2 equal outcomes (50% deletes Bloodmark!)");

        let frac_only_s = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC),
        ]);
        legal_actions(&frac_only_s, &boot_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_HORROR), "Horror must NOT replace unveiled FLG_FRAC!");
        transitions(&frac_only_s, &annul_act, &boot_meta, &boot_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1, "Annul must NOT delete unveiled FLG_FRAC (only 1 non-fractured mod removable)");

        let wand_st = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)]);
        let wand_meta = ItemMeta { slot_id: SLOT_WAND, ilvl: 82, ..ItemMeta::default() };
        let wand_pools = ModPools { caps: SlotCapabilities::fallback(SLOT_WAND, Some("Wand")), ..ModPools::default() };
        let sorc = Action { kind: ACT_PE_SORCERY, grade_perfect: false, target_idx: -1, cost_d: 0.1 };
        transitions(&wand_st, &sorc, &wand_meta, &wand_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(mod_val(trans[0].1.mods[0]), 2);
        assert_eq!(mod_ilvl(trans[0].1.mods[0]), 72);

        // P0-9 / P0-3: Phantom Chaos Loop shortcut is eliminated everywhere; honest 1c Chaos Orb is emitted instead
        let g_meta = ItemMeta { slot_id: SLOT_GLOVES, ilvl: 82, sockets: 2, base_es: 57, ..ItemMeta::default() };
        let one_mod = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)]);
        legal_actions(&one_mod, &g_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP), "Chaos Loop must NOT appear on Gloves");
        let b81 = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 81, sockets: 2, base_es: 83, ..ItemMeta::default() };
        legal_actions(&one_mod, &b81, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP), "Chaos Loop must NOT appear on ilvl 81 Boots");
        legal_actions(&one_mod, &boot_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP), "Phantom ACT_CHAOS_LOOP must be eliminated on Boots");
        assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C), "Honest ACT_CHAOS_1C must be emitted on 1-mod Rare Boots");

        // P0-10: Fracturing Orb legal on Armour (>=4 mods), Upgrade FM rejects T1 skill mod
        let four_mod_boot = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_FLAT_ES, 1, 60, 54, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 40, 0),
            pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
        ]);
        legal_actions(&four_mod_boot, &boot_meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_FRACTURE), "Fracturing Orb must be legal on 4-mod Armour!");

        let t1_skill = CraftState::from_slice(&[pack_mod(0, FAM_SPELL_LVL, 1, 30, 3, 0)]);
        let low_wand = ItemMeta { slot_id: SLOT_WAND, ilvl: 35, ..ItemMeta::default() };
        legal_actions(&t1_skill, &low_wand, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_UPGRADE_FM), "Upgrade FM must NOT upgrade already-T1 skill!");
        let t2_skill = CraftState::from_slice(&[pack_mod(0, FAM_SPELL_LVL, 2, 30, 2, 0)]);
        legal_actions(&t2_skill, &low_wand, &pr, &mut acts);
        let upg = acts.iter().find(|a| a.kind == ACT_UPGRADE_FM).expect("T2 skill can upgrade");
        assert!(action_label(&t2_skill, upg, &low_wand, &pr).contains("Sanguar Resin"));
    }

    #[test]
    fn test_p0_11_parser_hardening_and_smell_1_3() {
        let pdb = crate::poe2db::Poe2Db::empty();

        // Compound header `{ Fractured Desecrated Suffix ... }` + rune ES subtraction + Twilight Tiara
        let tiara_txt = concat!(
            "Item Class: Helmets\nRarity: Rare\nMind Crown\nTwilight Tiara\n--------\n",
            "Energy Shield: 99 (augmented)\nSockets: S\nItem Level: 82\n--------\n",
            "18% increased Armour, Evasion and Energy Shield (rune)\n--------\n",
            "{ Fractured Desecrated Suffix Modifier \"of Amanamu\" (Tier: 1) }\n",
            "+15(13-17)% to Fire and Chaos Resistances\n",
            "{ Crafted Suffix Modifier \"of the Alloy\" (Tier: 1) }\n",
            "25(20-30)% increased effect of Socketed Augment Items\n",
        );
        let parsed = crate::parser::parse_poe2_item(tiara_txt, &pdb).unwrap();
        assert_eq!(parsed.mods.len(), 2);
        assert!(parsed.mods[0].fractured && parsed.mods[0].desecrated);
        assert_eq!(parsed.rune_es_inc, 18);
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        assert_eq!(meta.base_es, 84, "Twilight Tiara base ES must be 84, not 99");
        // Sovereign Alloy 25% -> val=25, ilvl=65 (not 60 / i1!)
        let sov_tok = (0..(st.len as usize))
            .map(|i| st.mods[i])
            .find(|&m| mod_fam(m) == FAM_HORROR)
            .expect("Sovereign Alloy parsed");
        assert_eq!(mod_val(sov_tok), 25);
        assert_eq!(mod_ilvl(sov_tok), 65);

        // Corrupted Q0 0-socket item stays Q0 0-socket
        let corr_txt = concat!(
            "Item Class: Foci\nRarity: Rare\nDoom Ward\nTasalian Focus\n--------\n",
            "Energy Shield: 120\nItem Level: 82\n--------\nCorrupted\n",
        );
        let p_corr = crate::parser::parse_poe2_item(corr_txt, &pdb).unwrap();
        let (_, m_corr) = crate::parser::state_from_parsed(&p_corr);
        assert!(m_corr.corrupted);
        assert_eq!(m_corr.base_es, 120);
        assert_eq!(m_corr.quality, 0);
        assert_eq!(m_corr.sockets, 0);

        // Plain Ctrl+C skips bonded:/Requires: and infers Rarity/ES Recharge/Leech/Skills properly
        let plain_txt = concat!(
            "Item Class: Amulets\nRarity: Rare\nSoul Charm\nSolar Amulet\n--------\n",
            "Item Level: 82\n--------\nRequires: Level 65\n--------\n",
            "Bonded: +10 to Intelligence\n",
            "+3 to Level of all Spell Skills\n",
            "20% increased Rarity of Items found\n",
            "25% increased Energy Shield Recharge Rate\n",
            "Minions have +25% to Fire Resistance\n",
        );
        let p_plain = crate::parser::parse_poe2_item(plain_txt, &pdb).unwrap();
        assert_eq!(p_plain.mods.len(), 4);
        assert_eq!(p_plain.mods[0].side, "suffix", "Amulet +Skills is suffix");
        assert_eq!(p_plain.mods[1].side, "suffix", "Rarity is suffix");
        assert_eq!(p_plain.mods[2].side, "suffix", "ES Recharge is suffix");
        let (st_p, meta_p) = crate::parser::state_from_parsed(&p_plain);
        let x = build_feature_vec(&st_p, &meta_p);
        assert_eq!(x[9], 0.0, "minion resistance must NOT inflate player ele_res");

        // Smell #3: SolverPrices::from_lookup
        let prices = SolverPrices::from_lookup(30.0, 300.0, |name| match name {
            "Omen of Whittling" => Some(99.5),
            "Sanguar Thread" => Some(0.5),
            _ => None,
        });
        assert_eq!(prices.cpd, 30.0);
        assert_eq!(prices.whittling, 99.5);
        assert_eq!(prices.crimson_leather, 0.5);
        assert_eq!(prices.live_resolved, 2);
        assert!(prices.fallback_used >= 50);
    }

    #[test]
    fn test_p0_4_live_dead_i68_iron_ring_depth3_returns_vendor() {
        let Some(la) = std::env::var("LOCALAPPDATA").ok() else {
            return;
        };
        let dir = std::path::PathBuf::from(la)
            .join("poe2-ledger")
            .join("leagues")
            .join("conquerors_of_wraeclast");
        let gp = dir.join("eval_trees_1_0.bin");
        let dp = dir.join("poe2db_1_0.json");
        if !gp.exists() || !dp.exists() {
            return;
        }
        let mut eng = crate::CraftSolverEngine::load(&gp, &dp).expect("load live artifacts");
        let dead_ring = concat!(
            "Item Class: Rings\nRarity: Rare\nBlight Coil\nIron Ring\n--------\n",
            "Item Level: 68\n--------\n",
            "{ Prefix Modifier \"Shining\" (Tier: 7) }\n+12 to Light Radius\n",
            "{ Prefix Modifier \"Sturdy\" (Tier: 8) }\n+18 to Accuracy Rating\n",
            "{ Prefix Modifier \"Lizard's\" (Tier: 7) }\n+14 to maximum Life\n",
            "{ Suffix Modifier \"of the Newt\" (Tier: 7) }\n2.1 Life Regeneration per second\n",
            "{ Suffix Modifier \"of the Brute\" (Tier: 7) }\n+7 to Strength\n",
            "{ Suffix Modifier \"of the Worthy\" (Tier: 7) }\n15% reduced Attribute Requirements\n",
        );
        let rep = eng.solve_item(dead_ring, 3, false).expect("solve dead i68 iron ring");
        let top = rep.ranked_lines.first().expect("top move");
        assert_eq!(
            top.kind, "STOP",
            "Dead 6-mod i68 Iron Ring at depth=3 MUST return STOP, got {} (ev={:.3}d, gain={:.3}d)",
            top.action, top.ev_d, top.gain_d
        );
        assert_eq!(top.short_name, "Vendor for Gold");
    }

    #[test]
    fn test_p1_1_to_6_and_eval_model_parity() {
        // P1-2: Raw Bloodstone (Jewels) unveils with min_i = 0
        let j_json = r#"{
          "Sapphire Jewel": {
            "prefix": [
              {
                "family": "SpellDmg",
                "tiers": [
                  {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(10—14)% increased Spell Damage", "name": "Glowing"}
                ]
              }
            ],
            "suffix": []
          }
        }"#;
        let j_db = crate::poe2db::Poe2Db::load_from_str(j_json).unwrap();
        let (j_pools, _) = j_db.build_mod_pools("Sapphire Jewel", 82);
        let j_meta = ItemMeta { slot_id: SLOT_JEWEL, ilvl: 82, ..ItemMeta::default() };
        let j_veiled = CraftState::from_slice(&[pack_mod(0, FAM_HIDE35_VEIL, 0, 65, 0, FLG_FM_VEILED)]);
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        let unveil_fm = Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 };
        transitions(&j_veiled, &unveil_fm, &j_meta, &j_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        assert_eq!(mod_fam(trans[0].1.mods[0]), FAM_SPELL_DMG);

        // P1-3: Catalyse boosts ONLY 1 dominant catalyst family (not all good families simultaneously)
        let cat_pools = ModPools {
            p35: vec![
                PoolEntry { weight: 100.0, mod_u64: pack_mod(0, FAM_GOOD_LIFE, 1, 50, 90, 0) },
                PoolEntry { weight: 100.0, mod_u64: pack_mod(0, FAM_GOOD_MANA, 1, 50, 120, 0) },
                PoolEntry { weight: 100.0, mod_u64: pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0) },
            ],
            ..ModPools::default()
        };
        cat_pools.prefix_outcomes_catalysed(35, 0, &mut pbuf);
        let p_life = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_GOOD_LIFE).unwrap().0;
        let p_mana = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_GOOD_MANA).unwrap().0;
        let p_dead = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_DEAD_P).unwrap().0;
        assert!((p_life / p_dead - 3.5).abs() < 1e-6, "dominant catalyst family gets 3.5x");
        assert!((p_mana / p_dead - 1.0).abs() < 1e-6, "secondary good family stays 1.0x");

        // P1-4: abstract_state preserves suffix whittle ilvls when a low-ilvl dead suffix exists
        let wh_st = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 70, 40, 0),
            pack_mod(1, FAM_DEAD_S, 6, 18, 0, 0),
        ]);
        let abs = abstract_state(&wh_st);
        let dead_s = (0..(abs.len as usize)).map(|i| abs.mods[i]).find(|&m| mod_fam(m) == FAM_DEAD_S).unwrap();
        let good_s = (0..(abs.len as usize)).map(|i| abs.mods[i]).find(|&m| mod_fam(m) == FAM_GOOD_RES_T1).unwrap();
        assert_eq!(mod_ilvl(dead_s), 18, "dead suffix whittle ilvl preserved");
        assert_eq!(mod_ilvl(good_s), 70, "good suffix ilvl preserved relative to dead suffix");

        // P1-5: Boots (INT) retains Chaos Res / Rarity / Max Life in ModPools
        let b_json = r#"{
          "Boots (INT)": {
            "prefix": [
              {"family": "IncreasedLife", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"}]}
            ],
            "suffix": [
              {"family": "ChaosResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(20—25)% to Chaos Resistance", "name": "of Bameth"}]},
              {"family": "ItemFoundRarityIncrease", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(18—24)% increased Rarity of Items found", "name": "of Excavation"}]}
            ]
          }
        }"#;
        let b_db = crate::poe2db::Poe2Db::load_from_str(b_json).unwrap();
        let (b_pools, _) = b_db.build_mod_pools("Boots (INT)", 82);
        assert!(b_pools.p0.iter().any(|e| mod_fam(e.mod_u64) == FAM_GOOD_LIFE));
        assert!(b_pools.s0.iter().any(|e| mod_fam(e.mod_u64) == FAM_GOOD_CHAOS_RES));
        assert!(b_pools.s0.iter().any(|e| mod_fam(e.mod_u64) == FAM_GOOD_RARITY));

        // P1-6: Short labels & ACT_AUGMENT highlight P0 when p_cnt == 0 / S0 when s_cnt == 0
        assert_eq!(
            crate::parser::short_action_name("EXALT_P2", "Sinistral + Omen of Greater Exaltation + Perfect Exalt (2x i50+ P)").0,
            "2× Perfect Exalt"
        );
        assert_eq!(
            crate::parser::short_action_name("PE_BATTLE", "Perfect Essence of Battle").1,
            "+2/+3 ATTACK"
        );
        assert_eq!(
            crate::parser::short_action_name("G_ESSENCE", "Greater Essence of Alacrity").0,
            "Greater Alacrity"
        );
        assert_eq!(
            crate::parser::short_action_name("AUGMENT", "Greater Orb of Augmentation").1,
            "i44+"
        );
        let magic_s_only = concat!(
            "Item Class: Boots\nRarity: Magic\nSekhema Sandals of Magma\n--------\n",
            "Energy Shield: 83\nItem Level: 82\n--------\n",
            "{ Suffix Modifier \"of Magma\" (Tier: 1) }\n+40% to Fire Resistance\n",
        );
        let parsed_m = crate::parser::parse_poe2_item(magic_s_only, &crate::poe2db::Poe2Db::empty()).unwrap();
        let (_, meta_m) = crate::parser::state_from_parsed(&parsed_m);
        let raw_aug = vec![RawRankedLine {
            action: "Greater Orb of Augmentation (Magic -> adds i44+ 2nd mod)".into(),
            kind: "AUGMENT".into(),
            cost_d: 0.01,
            ev_d: 1.0,
            floor_ev_d: None,
            gain_d: 0.5,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: vec![],
        }];
        let (_, moves) = crate::parser::build_visual_plan(&parsed_m, &meta_m, &raw_aug, 22.5, 2.0);
        assert_eq!(moves[0].target_slot_id, "P0", "1-suffix Magic Augment must highlight P0");

        // Smell #1: Shield PDR/Armour->Ele/Block, Bow +Attack Skills -> proj_lvl, sum skill lvls
        let shield_txt = concat!(
            "Item Class: Shields\nRarity: Rare\nIron Bulwark\nTower Shield\n--------\n",
            "Armour: 400\nItem Level: 82\n--------\n",
            "{ Suffix Modifier \"of Titan\" (Tier: 1) }\n8% additional Physical Damage Reduction\n",
            "{ Suffix Modifier \"of Elements\" (Tier: 1) }\n30% of Armour also applies to Elemental Damage\n",
            "{ Prefix Modifier \"Sturdy\" (Tier: 1) }\n22% increased Block chance\n",
        );
        let p_sh = crate::parser::parse_poe2_item(shield_txt, &crate::poe2db::Poe2Db::empty()).unwrap();
        let (st_sh, meta_sh) = crate::parser::state_from_parsed(&p_sh);
        let x_sh = build_feature_vec(&st_sh, &meta_sh);
        assert_eq!(x_sh[19] as i32, 8, "Shield PDR -> phys_pct");
        assert_eq!(x_sh[18] as i32, 30, "Shield Armour->Ele -> spell_dmg");
        assert_eq!(x_sh[21] as i32, 22, "Shield Block -> bow_proj_dmg");

        let bow_atk = concat!(
            "Item Class: Bows\nRarity: Rare\nWind Song\nGemini Bow\n--------\n",
            "Item Level: 82\n--------\n",
            "{ Suffix Modifier \"of Battle\" (Tier: 1) }\n+2 to Level of all Attack Skills\n",
            "{ Prefix Modifier \"of Arrows\" (Tier: 1) }\n+3 to Level of all Projectile Skills\n",
        );
        let p_bow = crate::parser::parse_poe2_item(bow_atk, &crate::poe2db::Poe2Db::empty()).unwrap();
        let (st_bow, meta_bow) = crate::parser::state_from_parsed(&p_bow);
        let x_bow = build_feature_vec(&st_bow, &meta_bow);
        assert_eq!(x_bow[16] as i32, 5, "Bow +2 Attack + +3 Proj must SUM to 5 in proj_lvl");
    }
}
