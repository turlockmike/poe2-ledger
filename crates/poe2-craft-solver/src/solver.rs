//! Universal 20-Slot / 54-Class PoE2 1.0 Legal Actions, Transitions, Depth-N Expectimax, and BiCGSTAB Policy Iteration MDP.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use serde::{Deserialize, Serialize};

use crate::gbdt::{GbdtBank, MAX_SLOT_FEATURES, N_BASE_FEATURES};
use crate::state::*;

/// Normalize a currency/essence/omen/bone name into a canonical lowercase price-map key.
#[inline]
pub fn normalize_price_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Dynamic crafting currency price map in Chaos Orbs, backed by live `poe.ninja` prices.
///
/// Missing entries return `None` from [`Self::price_chaos`], allowing the solver to gracefully
/// skip unpriced moves instead of inventing stale hardcoded defaults.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SolverPrices {
    pub cpd: f64,
    pub ex_per_div: f64,
    #[serde(default)]
    pub prices_chaos: HashMap<String, f64>,
}

impl Default for SolverPrices {
    fn default() -> Self {
        Self::empty(22.5, 250.0)
    }
}

impl SolverPrices {
    /// Construct an empty price map with the given Divine exchange rates (zero hardcoded currency prices).
    pub fn empty(chaos_per_div: f64, ex_per_div: f64) -> Self {
        let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
            chaos_per_div
        } else {
            22.5
        };
        let epd = if ex_per_div.is_finite() && ex_per_div > 0.0 {
            ex_per_div
        } else {
            250.0
        };
        Self {
            cpd,
            ex_per_div: epd,
            prices_chaos: HashMap::new(),
        }
    }

    /// Alias for [`Self::empty`] with live Divine exchange rates.
    pub fn from_currency_rates(chaos_per_div: f64, ex_per_div: f64) -> Self {
        Self::empty(chaos_per_div, ex_per_div)
    }

    /// Construct from an arbitrary `(name, chaos_price)` iterator (e.g. a live `poe.ninja` `PriceBook`).
    pub fn from_iter<I, S>(chaos_per_div: f64, ex_per_div: f64, iter: I) -> Self
    where
        I: IntoIterator<Item = (S, f64)>,
        S: AsRef<str>,
    {
        let mut pr = Self::empty(chaos_per_div, ex_per_div);
        for (name, chaos) in iter {
            pr.insert(name.as_ref(), chaos);
        }
        pr
    }

    /// Construct from a `HashMap<String, f64>` of `(currency_name, chaos_price)`.
    pub fn from_map(
        chaos_per_div: f64,
        ex_per_div: f64,
        prices_chaos: HashMap<String, f64>,
    ) -> Self {
        Self::from_iter(chaos_per_div, ex_per_div, prices_chaos)
    }

    /// Insert a single currency price in Chaos Orbs (ignored if non-finite or `<= 0`).
    pub fn insert(&mut self, name: &str, chaos: f64) {
        if chaos.is_finite() && chaos > 0.0 {
            let key = normalize_price_key(name);
            if !key.is_empty() {
                self.prices_chaos.insert(key, chaos);
            }
        }
    }

    /// Builder-style helper for inserting a single currency price in Chaos Orbs.
    pub fn with_price(mut self, name: &str, chaos: f64) -> Self {
        self.insert(name, chaos);
        self
    }

    /// Effective Chaos-per-Divine exchange rate (`>= 1.0`).
    #[inline]
    pub fn effective_cpd(&self) -> f64 {
        if self.cpd.is_finite() && self.cpd > 0.0 {
            self.cpd
        } else {
            22.5
        }
    }

    /// Effective Exalted-per-Divine exchange rate (`>= 1.0`).
    #[inline]
    pub fn effective_epd(&self) -> f64 {
        if self.ex_per_div.is_finite() && self.ex_per_div > 0.0 {
            self.ex_per_div
        } else {
            250.0
        }
    }

    /// Number of live-priced currencies currently loaded in the map.
    #[inline]
    pub fn live_count(&self) -> usize {
        self.prices_chaos.len()
    }

    /// Look up a currency's Chaos price by canonical PoE2 name (case-insensitive).
    /// Returns `None` if unpriced (except `"Chaos Orb"` which is `1.0` Chaos by definition).
    pub fn price_chaos(&self, name: &str) -> Option<f64> {
        let key = normalize_price_key(name);
        if key.is_empty() {
            return None;
        }
        if let Some(&v) = self.prices_chaos.get(&key)
            && v.is_finite()
            && v > 0.0
        {
            return Some(v);
        }
        if key == "chaos orb" {
            return Some(1.0);
        }
        None
    }

    /// Look up the first available Chaos price among a list of alias names.
    pub fn price_chaos_any(&self, names: &[&str]) -> Option<f64> {
        for &name in names {
            if let Some(v) = self.price_chaos(name) {
                return Some(v);
            }
        }
        None
    }

    /// Look up a currency's Divine price (`price_chaos / effective_cpd`).
    pub fn price_div(&self, name: &str) -> Option<f64> {
        self.price_chaos(name).map(|c| c / self.effective_cpd())
    }

    /// Sum Chaos prices for all required currencies; returns `None` if ANY currency is unpriced.
    pub fn sum_chaos(&self, names: &[&str]) -> Option<f64> {
        let mut total = 0.0f64;
        for &name in names {
            total += self.price_chaos(name)?;
        }
        Some(total)
    }

    /// Deterministic self-contained fixture for unit & regression tests (never used as a live fallback).
    pub fn test_fixture() -> Self {
        Self::from_iter(
            22.5,
            250.0,
            [
                ("Omen of Sinistral Exaltation", 0.90),
                ("Omen of Dextral Exaltation", 1.70),
                ("Omen of Greater Exaltation", 0.87),
                ("Greater Exalted Orb", 1.70),
                ("Perfect Exalted Orb", 36.50),
                ("Omen of Dextral Crystallisation", 8.90),
                ("Omen of Sinistral Crystallisation", 5.20),
                ("Essence of Horror", 5.50),
                ("Bloodvial of Eldra", 5.60),
                ("Bloodvial of Sevira", 11.33),
                ("Bloodvial of Rithva", 2.60),
                ("Bloodvial of Komaki", 8.00),
                ("Incurable Hide", 7.90),
                ("Undying Hide", 78.60),
                ("Scarlet Hide", 0.12),
                ("Auric Gold", 35.00),
                ("Eternal Gold", 120.00),
                ("Vermilion Gold", 0.55),
                ("Sanguine Iron", 20.00),
                ("Sovereign Iron", 95.00),
                ("Crimson Iron", 0.11),
                ("Raw Bloodstone", 3.63),
                ("Omen of Dextral Necromancy", 2.14),
                ("Omen of Sinistral Necromancy", 8.59),
                ("Preserved Rib", 1.35),
                ("Preserved Collarbone", 1.50),
                ("Preserved Jawbone", 1.80),
                ("Preserved Cranium", 3.00),
                ("Ancient Rib", 36.90),
                ("Ancient Collarbone", 39.60),
                ("Ancient Jawbone", 100.80),
                ("Gnawed Rib", 0.50),
                ("Gnawed Collarbone", 1.05),
                ("Gnawed Jawbone", 0.55),
                ("Omen of Abyssal Echoes", 63.00),
                ("Omen of Whittling", 61.00),
                ("Greater Chaos Orb", 2.65),
                ("Perfect Chaos Orb", 33.00),
                ("Orb of Annulment", 4.90),
                ("Omen of Sinistral Annulment", 84.80),
                ("Omen of Dextral Annulment", 106.90),
                ("Omen of the Sovereign", 0.06),
                ("Omen of the Liege", 0.08),
                ("Omen of the Blackblooded", 0.85),
                ("Void Flux", 3.15),
                ("Blazing Flux", 2.25),
                ("Chilling Flux", 2.15),
                ("Crackling Flux", 2.12),
                ("Fracturing Orb", 85.00),
                ("Sanguar Thread", 0.10),
                ("Sanguar Oil", 1.54),
                ("Sanguar Resin", 0.43),
                ("Omen of Light", 227.00),
                ("Omen of Sinistral Erasure", 60.50),
                ("Omen of Dextral Erasure", 80.80),
                ("Perfect Essence of Battle", 10.10),
                ("Perfect Essence of Sorcery", 0.30),
                ("Sovereign Alloy", 3.90),
                ("Omen of Catalysing Exaltation", 2.30),
                ("Flesh Catalyst", 0.25),
                ("Neural Catalyst", 0.25),
                ("Carapace Catalyst", 0.25),
                ("Reaver Catalyst", 0.25),
                ("Sibilant Catalyst", 0.25),
                ("Skittering Catalyst", 0.25),
                ("Adaptive Catalyst", 0.25),
                ("Chayula's Catalyst", 0.25),
                ("Uul-Netol's Catalyst", 0.25),
                ("Xoph's Catalyst", 0.25),
                ("Tul's Catalyst", 0.25),
                ("Esh's Catalyst", 0.25),
                ("Greater Orb of Augmentation", 0.07),
                ("Perfect Orb of Augmentation", 4.37),
                ("Greater Orb of Transmutation", 0.05),
                ("Perfect Orb of Transmutation", 1.20),
                ("Greater Regal Orb", 0.25),
                ("Perfect Regal Orb", 3.35),
                ("Armourer's Scrap", 0.15),
                ("Arcanist's Etcher", 0.80),
                ("Blacksmith's Whetstone", 0.15),
                ("Greater Iron Rune", 0.35),
                ("Artificer's Orb", 0.45),
                ("Orb of Alchemy", 0.15),
                ("Greater Essence of Opulence", 3.70),
                ("Greater Essence of Haste", 0.80),
                ("Greater Essence of Alacrity", 0.15),
                ("Greater Essence of Abrasion", 0.50),
                ("Greater Essence of Seeking", 0.50),
                ("Greater Essence of Flames", 0.40),
                ("Greater Essence of Ice", 0.40),
                ("Greater Essence of Electricity", 0.40),
                ("Greater Iron Rune", 0.81),
                ("Masterwork Rune", 8.00),
                ("Perfect Iron Rune", 20.47),
            ],
        )
    }
}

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

/// Data-driven PoE2 1.0 per-slot capabilities populated from `poe2db_1_0.json`
/// (with minimal fallback only for synthetic unit-test fixtures lacking capability tables).
#[derive(Clone, Debug, Default)]
pub struct SlotCapabilities {
    pub initialized: bool,
    pub from_poe2db: bool,
    pub essences: Vec<EssenceEntry>,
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
            } else if matches!(slot_id, SLOT_WAND | SLOT_FOCUS) {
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
        if matches!(slot_id, SLOT_WAND | SLOT_STAFF) {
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

        Self {
            initialized: true,
            from_poe2db: false,
            essences,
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
    let pure_es_armour = meta.base_es > 0 && meta.base_ev == 0 && meta.base_ar == 0;
    let base: u32 = match f {
        FAM_DESEC_CB => 9000,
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
        FAM_DESEC_RES_T1 | FAM_GOOD_RES_T1 => 6200 + v * 10,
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

    /// Boost mods matching a specific PoE2 1.0 Catalyst tag bitmask (from `poe2db_1_0.json` `tags`).
    #[inline]
    fn prefix_outcomes_catalysed(
        &self,
        min_i: u8,
        blocked_mask: u64,
        cat_bit: u16,
        out: &mut Vec<(f64, u64)>,
    ) {
        out.clear();
        let src = self.prefix_slice(min_i);
        let mut tot = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == FAM_DEAD_P || (blocked_mask & (1u64 << fam)) == 0 {
                let mult = if cat_bit != 0 && (e.catalyst_mask & cat_bit) != 0 {
                    CATALYST_20Q_WEIGHT_MULT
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
                let mult = if cat_bit != 0 && (e.catalyst_mask & cat_bit) != 0 {
                    CATALYST_20Q_WEIGHT_MULT
                } else {
                    1.0
                };
                out.push((e.weight * mult * inv, e.mod_u64));
            }
        }
    }

    /// Boost mods matching a specific PoE2 1.0 Catalyst tag bitmask (from `poe2db_1_0.json` `tags`).
    #[inline]
    fn suffix_outcomes_catalysed(
        &self,
        min_i: u8,
        blocked_mask: u64,
        cat_bit: u16,
        out: &mut Vec<(f64, u64)>,
    ) {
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
                let mult = if cat_bit != 0 && (e.catalyst_mask & cat_bit) != 0 {
                    CATALYST_20Q_WEIGHT_MULT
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
                let mult = if cat_bit != 0 && (e.catalyst_mask & cat_bit) != 0 {
                    CATALYST_20Q_WEIGHT_MULT
                } else {
                    1.0
                };
                out.push((e.weight * mult * inv, e.mod_u64));
            }
        }
    }

    /// Return true if at least one unblocked mod in `prefix_slice(min_i)` / `suffix_slice(min_i)`
    /// carries the given `poe2db_1_0.json` Catalyst tag bit.
    #[inline]
    fn has_catalyst_target(&self, side: u8, min_i: u8, blocked_mask: u64, cat_bit: u16) -> bool {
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
    /// K=6 with Abyssal Echoes) unveil distribution over real `meta.ilvl`-capped
    /// `p0`/`s0` (or `p40`/`s40` with Family Retention for Ancient bones) + `desec_p`/`desec_s`
    /// pools respecting `blocked_mask` and optional Abyssal Lord filter (`0=Ulaman`, `1=Amanamu`, `2=Kurgal`).
    #[cfg(test)]
    pub(crate) fn unveil_outcomes(
        &self,
        side: u8,
        blocked_mask: u64,
        meta: &ItemMeta,
        is_echo: bool,
        out: &mut Vec<(f64, u64)>,
    ) {
        self.unveil_outcomes_with_opts(side, blocked_mask, meta, is_echo, 0, None, out);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn unveil_outcomes_with_opts(
        &self,
        side: u8,
        blocked_mask: u64,
        meta: &ItemMeta,
        is_echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
        out: &mut Vec<(f64, u64)>,
    ) {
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

        // Build per-family groups `(group_key, total_weight, Vec<(weight, canon_tok, desirability)>)`
        // so 3 distinct mod families are drawn WITHOUT replacement (exact PoE2 1.0 Well of Souls math!).
        struct UnveilGroup {
            key: u16,
            total_w: f64,
            tiers: Vec<(f64, u64, u32)>,
        }
        let mut groups: Vec<UnveilGroup> = Vec::with_capacity(16);
        let mut push_entry = |group_key: u16, w: f64, tok: u64| {
            if w <= 0.0 {
                return;
            }
            let score = unveil_desirability(tok, meta);
            let canon = if score == 0 { dead_tok } else { tok };
            let grp = if let Some(g) = groups.iter_mut().find(|g| g.key == group_key) {
                g
            } else {
                groups.push(UnveilGroup {
                    key: group_key,
                    total_w: 0.0,
                    tiers: Vec::with_capacity(4),
                });
                groups.last_mut().unwrap()
            };
            grp.total_w += w;
            if let Some(existing) = grp.tiers.iter_mut().find(|x| x.1 == canon) {
                existing.0 += w;
            } else {
                grp.tiers.push((w, canon, score));
            }
        };

        let mut desec_raw_tot = 0.0f64;
        for e in desec_src {
            let fam = mod_fam(e.mod_u64);
            if mod_ilvl(e.mod_u64) <= meta.ilvl
                && (fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0)
            {
                desec_raw_tot += e.weight;
            }
        }

        let mut reg_tot = 0.0f64;
        for e in reg_src {
            let fam = mod_fam(e.mod_u64);
            if fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0 {
                let tok = e.mod_u64 | (FLG_DESEC as u64);
                let gkey = if e.group_id > 0 {
                    e.group_id
                } else {
                    (fam as u16) + 1
                };
                reg_tot += e.weight;
                push_entry(gkey, e.weight, tok);
            }
        }

        // Add slot-specific desecrated mods from poe2db (capped at meta.ilvl, ~33% of total unveil pool weight;
        // when an Abyssal Lord Omen is active, restrict the desecrated slice to that lord's exclusive mods).
        if desec_raw_tot > 0.0 {
            let desec_scale = if reg_tot > 0.0 {
                (0.50 * reg_tot) / desec_raw_tot // 0.50 / 1.50 = 33.3% desecrated-exclusive share
            } else {
                1.0
            };
            for (di, e) in desec_src.iter().enumerate() {
                let fam = mod_fam(e.mod_u64);
                if mod_ilvl(e.mod_u64) <= meta.ilvl
                    && (fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0)
                {
                    let tok = e.mod_u64 | (FLG_DESEC as u64);
                    let gkey = if e.group_id > 0 {
                        e.group_id
                    } else {
                        1000u16.saturating_add(di as u16)
                    };
                    push_entry(gkey, e.weight * desec_scale, tok);
                }
            }
        }

        if groups.is_empty() {
            out.push((1.0, dead_tok));
            return;
        }

        // Normalize internal tier probabilities within each family group
        for g in &mut groups {
            let inv = if g.total_w > 0.0 { 1.0 / g.total_w } else { 0.0 };
            for t in &mut g.tiers {
                t.0 *= inv;
            }
        }

        // Exact without-replacement 3-distinct-family Well of Souls unveil when M <= 10!
        // E.g. on Boots (INT) Prefixes with MS + Hybrid blocked, M=4 -> C(4,3)=4 triples ->
        // 100.0% guaranteed to see Flat ES or %ES (never 2x Mana or 2x Life)!
        let m = groups.len();
        if !is_echo && m <= 10 {
            let mut accum: Vec<(f64, u64)> = Vec::with_capacity(24);
            let mut add_tok = |p: f64, tok: u64| {
                if p <= 1e-12 {
                    return;
                }
                if let Some(ex) = accum.iter_mut().find(|x| x.1 == tok) {
                    ex.0 += p;
                } else {
                    accum.push((p, tok));
                }
            };
            let pick_best2 = |a: (u64, u32), b: (u64, u32)| -> (u64, u32) {
                if b.1 > a.1 || (b.1 == a.1 && b.0 < a.0) {
                    b
                } else {
                    a
                }
            };

            if m == 1 {
                for &(pt, tok, _) in &groups[0].tiers {
                    add_tok(pt, tok);
                }
            } else if m == 2 {
                for &(p0, t0, s0) in &groups[0].tiers {
                    for &(p1, t1, s1) in &groups[1].tiers {
                        let best = pick_best2((t0, s0), (t1, s1));
                        add_tok(p0 * p1, best.0);
                    }
                }
            } else if m == 3 {
                for &(p0, t0, s0) in &groups[0].tiers {
                    for &(p1, t1, s1) in &groups[1].tiers {
                        let b01 = pick_best2((t0, s0), (t1, s1));
                        for &(p2, t2, s2) in &groups[2].tiers {
                            let best = pick_best2(b01, (t2, s2));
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
                                for &(pi, ti, si) in &groups[i].tiers {
                                    for &(pj, tj, sj) in &groups[j].tiers {
                                        let bij = pick_best2((ti, si), (tj, sj));
                                        let pij = p_ijk * pi * pj;
                                        for &(pk, tk, sk) in &groups[k].tiers {
                                            let best = pick_best2(bij, (tk, sk));
                                            add_tok(pij * pk, best.0);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if accum.is_empty() {
                out.push((1.0, dead_tok));
            } else {
                accum.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
                out.extend(accum);
            }
            return;
        }

        // Fallback for large pools (M > 10) or Echoes (K=6): fast top-of-K order-statistic formula
        let mut merged: Vec<(f64, u64, u32)> = Vec::with_capacity(groups.len() * 2);
        let mut total_w = 0.0f64;
        for g in &groups {
            for &(pt, tok, score) in &g.tiers {
                let w = pt * g.total_w;
                if w <= 0.0 {
                    continue;
                }
                total_w += w;
                if let Some(existing) = merged.iter_mut().find(|x| x.1 == tok) {
                    existing.0 += w;
                } else {
                    merged.push((w, tok, score));
                }
            }
        }
        if total_w <= 0.0 {
            out.push((1.0, dead_tok));
            return;
        }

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
/// Data-driven Rare-item Greater/Perfect Essence or Alloy (`target_idx` indexes `caps.essences`;
/// `grade_perfect == true` means paired with `Omen of Dextral/Sinistral Crystallisation`).
pub const ACT_ESSENCE_RARE: u8 = 8;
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
pub const ACT_UPGRADE_FM: u8 = 26;
pub const ACT_AUGMENT: u8 = 27;
pub const ACT_REGAL: u8 = 28;
/// Data-driven Magic -> Rare Greater Essence (`target_idx` indexes `caps.essences`).
pub const ACT_G_ESSENCE: u8 = 29;
pub const ACT_CATALYSE_P: u8 = 30;
pub const ACT_CATALYSE_S: u8 = 31;
pub const ACT_TRANSMUTE: u8 = 33;
pub const ACT_ALCHEMY: u8 = 34;
pub const ACT_HIDE_S_50: u8 = 35;
pub const ACT_HIDE_1: u8 = 36;
pub const ACT_HIDE_S_1: u8 = 37;
pub const ACT_ANCIENT_RIB_S: u8 = 38;
pub const ACT_ANCIENT_RIB_P: u8 = 39;
pub const ACT_GNAWED_RIB_S: u8 = 40;
pub const ACT_GNAWED_RIB_P: u8 = 41;
pub const ACT_VOID_FLUX: u8 = 42;
pub const ACT_BLAZING_FLUX: u8 = 43;
pub const ACT_CHILLING_FLUX: u8 = 44;
pub const ACT_CRACKLING_FLUX: u8 = 45;
pub const ACT_ANNUL_P: u8 = 46;
pub const ACT_ANNUL_S: u8 = 47;
/// Abyssal Lord Desecration Omen (`target_idx`: 0=Sovereign/Ulaman, 1=Liege/Amanamu, 2=Blackblooded/Kurgal;
/// `grade_perfect`: false=Prefix, true=Suffix). Strictly Weapons, Quivers & Jewellery ONLY!
pub const ACT_LORD_DESEC: u8 = 48;
/// Stacked `Omen of Whittling` + `Omen of Sinistral Erasure` (`grade_perfect`: false=Greater Chaos i35, true=Perfect Chaos i50).
/// Targets strictly the lowest-`ilvl` unfractured Prefix while ignoring lower-`ilvl` Suffixes (verified live 1.0).
pub const ACT_WHITTLE_ERASURE_P: u8 = 49;
/// Stacked `Omen of Whittling` + `Omen of Dextral Erasure` (`grade_perfect`: false=Greater Chaos i35, true=Perfect Chaos i50).
/// Targets strictly the lowest-`ilvl` unfractured Suffix while ignoring lower-`ilvl` Prefixes (verified live 1.0).
pub const ACT_WHITTLE_ERASURE_S: u8 = 50;

/// Default Expectimax search depth shared by both Desktop UI and CLI (`pcb advise`).
pub const DEFAULT_SOLVE_DEPTH: u8 = 3;

/// Canonical shared depth policy ensuring UI/CLI parity and automatic Depth-4 lookahead
/// on full `max_p/max_s` (`3P/3S`) uncorrupted, unfractured, undesecrated Rare items without pending veils.
#[inline]
pub fn recommended_search_depth(st: &CraftState, meta: &ItemMeta, requested: u8) -> u8 {
    let clamped = requested.clamp(1, 4);
    if st.is_normal() {
        return clamped.min(2);
    }
    if clamped == DEFAULT_SOLVE_DEPTH && st.is_rare() && !meta.corrupted && !meta.fractured_item {
        let (p_cnt, s_cnt) = st.count_ps();
        let (max_p, max_s) = slot_max_ps(meta.slot_id);
        let flg = st.flags_union();
        if p_cnt == max_p
            && s_cnt >= max_s.saturating_sub(1)
            && (flg & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0
        {
            return 4;
        }
    }
    clamped
}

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
        ACT_ESSENCE_RARE => "ESSENCE_RARE",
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
        ACT_WHITTLE_ERASURE_P => "WHITTLE_ERASURE_P",
        ACT_WHITTLE_ERASURE_S => "WHITTLE_ERASURE_S",
        ACT_UPGRADE_FM => "UPGRADE_FM",
        ACT_AUGMENT => "AUGMENT",
        ACT_REGAL => "REGAL",
        ACT_G_ESSENCE => "G_ESSENCE",
        ACT_CATALYSE_P => "CATALYSE_P",
        ACT_CATALYSE_S => "CATALYSE_S",
        ACT_TRANSMUTE => "TRANSMUTE",
        ACT_ALCHEMY => "ALCHEMY",
        ACT_HIDE_S_50 => "HIDE_S_50",
        ACT_HIDE_1 => "HIDE_1",
        ACT_HIDE_S_1 => "HIDE_S_1",
        ACT_ANCIENT_RIB_S => "ANCIENT_RIB_S",
        ACT_ANCIENT_RIB_P => "ANCIENT_RIB_P",
        ACT_GNAWED_RIB_S => "GNAWED_RIB_S",
        ACT_GNAWED_RIB_P => "GNAWED_RIB_P",
        ACT_VOID_FLUX => "VOID_FLUX",
        ACT_BLAZING_FLUX => "BLAZING_FLUX",
        ACT_CHILLING_FLUX => "CHILLING_FLUX",
        ACT_CRACKLING_FLUX => "CRACKLING_FLUX",
        ACT_ANNUL_P => "ANNUL_P",
        ACT_ANNUL_S => "ANNUL_S",
        ACT_LORD_DESEC => "LORD_DESEC",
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
    if matches!(slot_id, SLOT_FOCUS | SLOT_SHIELD) {
        return ("Incurable Hide", "Undying Hide", "", "Preserved Rib");
    }
    if slot_id == SLOT_SCEPTRE {
        return ("Sanguine Iron", "Sovereign Iron", "", "Preserved Jawbone");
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
        CAT_JEWEL => ("Raw Bloodstone", "Raw Bloodstone", "", "Preserved Cranium"),
        _ => (
            "Incurable Hide",
            "Undying Hide",
            "Bloodvial of Eldra",
            "Preserved Rib",
        ),
    }
}

fn slot_scarlet_fm_name(slot_id: u8) -> &'static str {
    if slot_id == SLOT_BELT {
        return "Scarlet Hide";
    }
    match slot_category(slot_id) {
        CAT_JEWELLERY => "Vermilion Gold",
        CAT_WEAPON | CAT_QUIVER => "Crimson Iron",
        CAT_JEWEL => "",
        _ => "Scarlet Hide",
    }
}

/// Return `(preserved_bone, ancient_bone, gnawed_bone)` names for `slot_id`.
fn slot_bone_names(slot_id: u8) -> (&'static str, &'static str, &'static str) {
    match slot_category(slot_id) {
        CAT_JEWELLERY => ("Preserved Collarbone", "Ancient Collarbone", "Gnawed Collarbone"),
        CAT_WEAPON | CAT_QUIVER => ("Preserved Jawbone", "Ancient Jawbone", "Gnawed Jawbone"),
        CAT_JEWEL => ("Preserved Cranium", "", ""),
        _ => ("Preserved Rib", "Ancient Rib", "Gnawed Rib"),
    }
}

const ABYSSAL_LORD_OMENS: &[(&str, &str)] = &[
    ("Omen of the Sovereign", "Ulaman"),
    ("Omen of the Liege", "Amanamu"),
    ("Omen of the Blackblooded", "Kurgal"),
];

fn slot_upgrade_fm_names(slot_id: u8) -> (&'static str, &'static [&'static str]) {
    match slot_category(slot_id) {
        CAT_JEWELLERY if slot_id != SLOT_BELT => ("Sanguar Oil", &["Sanguar Oil", "Crimson Silver"]),
        CAT_WEAPON | CAT_QUIVER => ("Sanguar Resin", &["Sanguar Resin", "Crimson Copper"]),
        _ => ("Sanguar Thread", &["Sanguar Thread", "Crimson Leather"]),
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
        ACT_UNVEIL_ECHO => format!(
            "Omen of Abyssal Echoes ({:.1}c) + Unveil",
            pr.price_chaos("Omen of Abyssal Echoes").unwrap_or(0.0)
        ),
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
        ACT_ESSENCE_RARE => {
            if let Some(e) = caps.essences.get(act.target_idx.max(0) as usize) {
                let side_ch = if e.side == 0 { 'P' } else { 'S' };
                let open_same = if e.side == 0 { open_p } else { open_s };
                let tag = if act.grade_perfect {
                    if e.side == 0 {
                        "Omen of Sinistral Crystallisation + "
                    } else {
                        "Omen of Dextral Crystallisation + "
                    }
                } else if open_same == 0 {
                    if e.side == 0 {
                        "[NO Omen — 3/3 P full] "
                    } else {
                        "[NO Omen — 3/3 S full] "
                    }
                } else {
                    "[NO Omen] "
                };
                if e.mod_text.is_empty() {
                    format!("{tag}{} ({side_ch})", e.name)
                } else {
                    format!("{tag}{} ({})", e.name, e.mod_text)
                }
            } else {
                "Essence / Alloy".into()
            }
        }
        ACT_ELDRA => {
            let nm = if meta.slot_id == SLOT_AMULET && act.grade_perfect {
                "Bloodvial of Sevira"
            } else {
                bv_nm
            };
            format!("{nm} (choose dead Suffix — NOT fractured until unveiled!)")
        }
        ACT_HIDE_1 => {
            let fm1 = slot_scarlet_fm_name(meta.slot_id);
            format!("{fm1} (i1+, veil dead Prefix — NOT fractured until unveiled!)")
        }
        ACT_HIDE_S_1 => {
            let fm1 = slot_scarlet_fm_name(meta.slot_id);
            format!("{fm1} (i1+, veil dead Suffix — NOT fractured until unveiled!)")
        }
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
        ACT_HIDE_S_50 => format!("{fm50} (i50+, veil dead Suffix — NOT fractured until unveiled!)"),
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
        ACT_ANCIENT_RIB_S => {
            let (_, anc_nm, _) = slot_bone_names(meta.slot_id);
            let tag = if open_s > 0 && open_p == 0 {
                "[NO Omen] "
            } else {
                "Dextral Necromancy + "
            };
            format!("{tag}{anc_nm} (i40+ Desecrate Suffix)")
        }
        ACT_ANCIENT_RIB_P => {
            let (_, anc_nm, _) = slot_bone_names(meta.slot_id);
            let tag = if open_p > 0 && open_s == 0 {
                "[NO Omen] "
            } else {
                "Sinistral Necromancy + "
            };
            format!("{tag}{anc_nm} (i40+ Desecrate Prefix)")
        }
        ACT_GNAWED_RIB_S => {
            let (_, _, gn_nm) = slot_bone_names(meta.slot_id);
            let tag = if open_s > 0 && open_p == 0 {
                "[NO Omen] "
            } else {
                "Dextral Necromancy + "
            };
            format!("{tag}{gn_nm} (i<=64 Desecrate Suffix)")
        }
        ACT_GNAWED_RIB_P => {
            let (_, _, gn_nm) = slot_bone_names(meta.slot_id);
            let tag = if open_p > 0 && open_s == 0 {
                "[NO Omen] "
            } else {
                "Sinistral Necromancy + "
            };
            format!("{tag}{gn_nm} (i<=64 Desecrate Prefix)")
        }
        ACT_LORD_DESEC => {
            let (omen_nm, lord_nm) = ABYSSAL_LORD_OMENS
                .get(act.target_idx.max(0) as usize)
                .copied()
                .unwrap_or(("Omen of the Sovereign", "Ulaman"));
            let side_str = if act.grade_perfect { "Suffix" } else { "Prefix" };
            format!("{omen_nm} + {bone_nm} ({lord_nm} {side_str} Desecration)")
        }
        ACT_VOID_FLUX => format!(
            "Void Flux ({:.1}c — converts 1 explicit Ele Res -> Chaos Res at same tier)",
            pr.price_chaos("Void Flux").unwrap_or(0.0)
        ),
        ACT_BLAZING_FLUX => format!(
            "Blazing Flux ({:.1}c — converts 1 other Ele Res -> Fire Res at same tier)",
            pr.price_chaos("Blazing Flux").unwrap_or(0.0)
        ),
        ACT_CHILLING_FLUX => format!(
            "Chilling Flux ({:.1}c — converts 1 other Ele Res -> Cold Res at same tier)",
            pr.price_chaos("Chilling Flux").unwrap_or(0.0)
        ),
        ACT_CRACKLING_FLUX => format!(
            "Crackling Flux ({:.1}c — converts 1 other Ele Res -> Lightning Res at same tier)",
            pr.price_chaos("Crackling Flux").unwrap_or(0.0)
        ),
        ACT_ANNUL_P => format!(
            "Omen of Sinistral Annulment + Orb of Annulment ({:.1}c — removes 1 random Prefix)",
            pr.price_chaos("Omen of Sinistral Annulment").unwrap_or(0.0)
                + pr.price_chaos("Orb of Annulment").unwrap_or(0.0)
        ),
        ACT_ANNUL_S => format!(
            "Omen of Dextral Annulment + Orb of Annulment ({:.1}c — removes 1 random Suffix)",
            pr.price_chaos("Omen of Dextral Annulment").unwrap_or(0.0)
                + pr.price_chaos("Orb of Annulment").unwrap_or(0.0)
        ),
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
            pr.price_chaos("Orb of Annulment").unwrap_or(0.0),
            st.len.saturating_sub(1)
        ),
        ACT_CHAOS_LOOP => {
            if st.len == 1 {
                "Roll 1c Chaos Loop from 1-mod CLEAN".into()
            } else {
                format!("Roll 1c Chaos Loop from {}-mod", st.len)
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
                pr.price_chaos("Fracturing Orb").unwrap_or(0.0),
                frac_cnt.max(1)
            )
        }
        ACT_OMEN_LIGHT => format!(
            "Omen of Light ({:.1}c) + Annul (100% safely removes Desecrated mod!)",
            pr.price_chaos("Omen of Light").unwrap_or(0.0)
        ),
        ACT_ERASURE_P => {
            let tag = if open_s == 0 {
                " [100% forced P]"
            } else {
                " [WARN: S open!]"
            };
            let orb = if act.grade_perfect { "Perfect Chaos" } else { "Greater Chaos" };
            format!("Omen of Sinistral Erasure + {orb} (rerolls 1 random Prefix, ignores ilvl){tag}")
        }
        ACT_ERASURE_S => {
            let tag = if open_p == 0 {
                " [100% forced S]"
            } else {
                " [WARN: P open!]"
            };
            let orb = if act.grade_perfect { "Perfect Chaos" } else { "Greater Chaos" };
            format!("Omen of Dextral Erasure + {orb} (rerolls 1 random Suffix, ignores ilvl){tag}")
        }
        ACT_WHITTLE_ERASURE_P | ACT_WHITTLE_ERASURE_S => {
            let target_side = if act.kind == ACT_WHITTLE_ERASURE_P { 0u8 } else { 1u8 };
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == target_side
                    && (mod_flags(m) & FLG_FRAC) == 0
                    && mod_ilvl(m) > 0
                    && mod_ilvl(m) < lo_i
                {
                    lo_i = mod_ilvl(m);
                }
            }
            let orb = if act.grade_perfect { "Perfect Chaos" } else { "Greater Chaos" };
            if target_side == 0 {
                let tag = if open_s == 0 { " [100% forced P]" } else { " [WARN: S open!]" };
                format!("Omen of Whittling + Sinistral Erasure + {orb} (snipes lowest P i{lo_i}){tag}")
            } else {
                let tag = if open_p == 0 { " [100% forced S]" } else { " [WARN: P open!]" };
                format!("Omen of Whittling + Dextral Erasure + {orb} (snipes lowest S i{lo_i}){tag}")
            }
        }
        ACT_UPGRADE_FM => {
            let (unm, _) = slot_upgrade_fm_names(meta.slot_id);
            format!("{unm} (i<=35 Upgrading Forgemark: +1 tier ignoring ilvl cap & Fractures!)")
        }
        ACT_TRANSMUTE => {
            if act.grade_perfect {
                "Perfect Orb of Transmutation (Normal -> Magic + i70+ mod)".into()
            } else {
                "Greater Orb of Transmutation (Normal -> Magic + i44+ mod)".into()
            }
        }
        ACT_ALCHEMY => "Orb of Alchemy (Normal/Magic -> 4-mod Rare)".into(),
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
        ACT_G_ESSENCE => {
            if let Some(e) = caps.essences.get(act.target_idx.max(0) as usize) {
                if e.mod_text.is_empty() {
                    format!("{} (Magic -> Rare + guaranteed mod)", e.name)
                } else {
                    format!("{} (Magic -> Rare + {})", e.name, e.mod_text)
                }
            } else {
                "Greater Essence (Magic -> Rare)".into()
            }
        }
        ACT_CATALYSE_P => {
            let tag = if open_s > 0 {
                "Sinistral + "
            } else {
                "[NO Omen] "
            };
            let cat_nm = CATALYST_SPECS
                .get(act.target_idx.max(0) as usize)
                .map_or("Catalyst", |&(_, n)| n);
            format!("{tag}Omen of Catalysing Exaltation + 20x {cat_nm} + Greater Exalt (Prefix)")
        }
        ACT_CATALYSE_S => {
            let tag = if open_p > 0 {
                "Dextral + "
            } else {
                "[NO Omen] "
            };
            let cat_nm = CATALYST_SPECS
                .get(act.target_idx.max(0) as usize)
                .map_or("Catalyst", |&(_, n)| n);
            format!("{tag}Omen of Catalysing Exaltation + 20x {cat_nm} + Greater Exalt (Suffix)")
        }
        _ => "STOP".into(),
    }
}

/// Concise, human-scannable crafting step name preserving critical Omen requirements
/// (used in per-branch `next_steps` continuations).
pub fn concise_action_label(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: Option<&ModPools>,
) -> String {
    let (open_p, open_s) = st.open_ps(meta.slot_id);
    let (fm35, fm50, bv_nm, bone_nm) = slot_forgemark_names(meta.slot_id);
    let caps = resolve_caps(meta, pools);
    match act.kind {
        ACT_STOP => "Sell As-Is".into(),
        ACT_UNVEIL_NO_ECHO => "Unveil Desecration".into(),
        ACT_UNVEIL_ECHO => "Abyssal Echoes + Unveil".into(),
        ACT_UNVEIL_FM => "Reveal Forgemark".into(),
        ACT_EXALT_P2 => {
            let tag = if open_s > 0 { "Sinistral + " } else { "" };
            if act.grade_perfect {
                format!("{tag}Greater Exaltation + Perfect Exalt")
            } else {
                format!("{tag}Greater Exaltation + Greater Exalt")
            }
        }
        ACT_EXALT_P => {
            let tag = if open_s > 0 { "Sinistral + " } else { "" };
            if act.grade_perfect {
                format!("{tag}Perfect Exalt")
            } else {
                format!("{tag}Greater Exalt")
            }
        }
        ACT_EXALT_S2 => {
            let tag = if open_p > 0 { "Dextral + " } else { "" };
            if act.grade_perfect {
                format!("{tag}Greater Exaltation + Perfect Exalt")
            } else {
                format!("{tag}Greater Exaltation + Greater Exalt")
            }
        }
        ACT_EXALT_S => {
            let tag = if open_p > 0 { "Dextral + " } else { "" };
            if act.grade_perfect {
                format!("{tag}Perfect Exalt")
            } else {
                format!("{tag}Greater Exalt")
            }
        }
        ACT_ESSENCE_RARE => {
            if let Some(e) = caps.essences.get(act.target_idx.max(0) as usize) {
                if act.grade_perfect {
                    if e.side == 0 {
                        format!("Sinistral Crystallisation + {}", e.name)
                    } else {
                        format!("Dextral Crystallisation + {}", e.name)
                    }
                } else {
                    e.name.clone()
                }
            } else {
                "Essence / Alloy".into()
            }
        }
        ACT_ELDRA => {
            if meta.slot_id == SLOT_AMULET && act.grade_perfect {
                "Bloodvial of Sevira".into()
            } else {
                bv_nm.into()
            }
        }
        ACT_HIDE_1 | ACT_HIDE_S_1 => {
            let nm = slot_scarlet_fm_name(meta.slot_id);
            if act.target_idx >= 0 && (act.target_idx as usize) < (st.len as usize) {
                format!(
                    "{nm} ({})",
                    describe_mod_token(st.mods[act.target_idx as usize], meta.slot_id)
                )
            } else {
                nm.into()
            }
        }
        ACT_HIDE_35 | ACT_HIDE_S_35 => {
            if act.target_idx >= 0 && (act.target_idx as usize) < (st.len as usize) {
                format!(
                    "{fm35} ({})",
                    describe_mod_token(st.mods[act.target_idx as usize], meta.slot_id)
                )
            } else {
                fm35.into()
            }
        }
        ACT_HIDE_50 | ACT_HIDE_S_50 => {
            if act.target_idx >= 0 && (act.target_idx as usize) < (st.len as usize) {
                format!(
                    "{fm50} ({})",
                    describe_mod_token(st.mods[act.target_idx as usize], meta.slot_id)
                )
            } else {
                fm50.into()
            }
        }
        ACT_RIB_S => {
            if open_s > 0 && open_p == 0 {
                bone_nm.into()
            } else {
                format!("Dextral Necromancy + {bone_nm}")
            }
        }
        ACT_RIB_P => {
            if open_p > 0 && open_s == 0 {
                bone_nm.into()
            } else {
                format!("Sinistral Necromancy + {bone_nm}")
            }
        }
        ACT_ANCIENT_RIB_S => {
            let (_, anc_nm, _) = slot_bone_names(meta.slot_id);
            if open_s > 0 && open_p == 0 {
                anc_nm.into()
            } else {
                format!("Dextral Necromancy + {anc_nm}")
            }
        }
        ACT_ANCIENT_RIB_P => {
            let (_, anc_nm, _) = slot_bone_names(meta.slot_id);
            if open_p > 0 && open_s == 0 {
                anc_nm.into()
            } else {
                format!("Sinistral Necromancy + {anc_nm}")
            }
        }
        ACT_GNAWED_RIB_S => {
            let (_, _, gn_nm) = slot_bone_names(meta.slot_id);
            if open_s > 0 && open_p == 0 {
                gn_nm.into()
            } else {
                format!("Dextral Necromancy + {gn_nm}")
            }
        }
        ACT_GNAWED_RIB_P => {
            let (_, _, gn_nm) = slot_bone_names(meta.slot_id);
            if open_p > 0 && open_s == 0 {
                gn_nm.into()
            } else {
                format!("Sinistral Necromancy + {gn_nm}")
            }
        }
        ACT_LORD_DESEC => {
            let (omen_nm, _) = ABYSSAL_LORD_OMENS
                .get(act.target_idx.max(0) as usize)
                .copied()
                .unwrap_or(("Omen of the Sovereign", "Ulaman"));
            format!("{omen_nm} + {bone_nm}")
        }
        ACT_VOID_FLUX => "Void Flux".into(),
        ACT_BLAZING_FLUX => "Blazing Flux".into(),
        ACT_CHILLING_FLUX => "Chilling Flux".into(),
        ACT_CRACKLING_FLUX => "Crackling Flux".into(),
        ACT_ANNUL_P => "Sinistral Annul".into(),
        ACT_ANNUL_S => "Dextral Annul".into(),
        ACT_ANNUL => "Orb of Annulment".into(),
        ACT_OMEN_LIGHT => "Omen of Light + Annul".into(),
        ACT_WHITTLE_G => "Whittling + Greater Chaos".into(),
        ACT_WHITTLE_P => "Whittling + Perfect Chaos".into(),
        ACT_CHAOS_LOOP | ACT_CHAOS_1C => "Chaos Orb".into(),
        ACT_FRACTURE => "Fracturing Orb".into(),
        ACT_ERASURE_P => if act.grade_perfect { "Sinistral Erasure + Perfect Chaos" } else { "Sinistral Erasure" }.into(),
        ACT_ERASURE_S => if act.grade_perfect { "Dextral Erasure + Perfect Chaos" } else { "Dextral Erasure" }.into(),
        ACT_WHITTLE_ERASURE_P => if act.grade_perfect { "Whittling + Sinistral Erasure + Perfect Chaos" } else { "Whittling + Sinistral Erasure + Greater Chaos" }.into(),
        ACT_WHITTLE_ERASURE_S => if act.grade_perfect { "Whittling + Dextral Erasure + Perfect Chaos" } else { "Whittling + Dextral Erasure + Greater Chaos" }.into(),
        ACT_UPGRADE_FM => slot_upgrade_fm_names(meta.slot_id).0.into(),
        ACT_TRANSMUTE => {
            if act.grade_perfect {
                "Perfect Transmute".into()
            } else {
                "Greater Transmute".into()
            }
        }
        ACT_ALCHEMY => "Orb of Alchemy".into(),
        ACT_AUGMENT => {
            if act.grade_perfect {
                "Perfect Augment".into()
            } else {
                "Greater Augment".into()
            }
        }
        ACT_REGAL => {
            if act.grade_perfect {
                "Perfect Regal".into()
            } else {
                "Greater Regal".into()
            }
        }
        ACT_G_ESSENCE => caps
            .essences
            .get(act.target_idx.max(0) as usize)
            .map_or_else(|| "Greater Essence".into(), |e| e.name.clone()),
        ACT_CATALYSE_P => {
            let tag = if open_s > 0 { "Sinistral + " } else { "" };
            let cat_nm = CATALYST_SPECS
                .get(act.target_idx.max(0) as usize)
                .map_or("Catalyst", |&(_, n)| n);
            format!("{tag}Catalysing Exalt ({cat_nm})")
        }
        ACT_CATALYSE_S => {
            let tag = if open_p > 0 { "Dextral + " } else { "" };
            let cat_nm = CATALYST_SPECS
                .get(act.target_idx.max(0) as usize)
                .map_or("Catalyst", |&(_, n)| n);
            format!("{tag}Catalysing Exalt ({cat_nm})")
        }
        _ => "Sell As-Is".into(),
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
        _ => None,
    }
}

/// Multiset diff of packed mod tokens between `before` and `after`.
fn diff_craft_states(before: &CraftState, after: &CraftState) -> (Vec<u64>, Vec<u64>) {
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
        ACT_ESSENCE_RARE => match (removed.first(), added.first()) {
            (Some(&rem), Some(&add)) => format!(
                "Removes {} -> Adds {}",
                describe_mod_token(rem, meta.slot_id),
                describe_mod_token(add, meta.slot_id)
            ),
            (None, Some(&add)) => format!("Adds {}", describe_mod_token(add, meta.slot_id)),
            _ => "Applies Essence".into(),
        },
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

struct RawOutcomeEntry {
    prob: f64,
    es_proj: i32,
    ev_from_here_d: f64,
    next_best: String,
    next_steps: Vec<String>,
    removed: Vec<u64>,
    added: Vec<u64>,
}

fn summarize_raw_outcomes(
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
                let removed_mod = if r.removed.len() == 1 {
                    Some(r.removed[0])
                } else {
                    None
                };
                let added_mod = if r.added.len() == 1 {
                    Some(r.added[0])
                } else {
                    None
                };
                ActionOutcome {
                    prob: (r.prob * 10000.0).round() * 0.0001,
                    label,
                    es_proj: r.es_proj,
                    ev_from_here_d: (r.ev_from_here_d * 100.0).round() * 0.01,
                    next_best: r.next_best,
                    next_steps: r.next_steps,
                    removed_mod,
                    added_mod,
                }
            })
            .collect();
    }

    // Large stochastic pool (Exalts, Chaos, Whittling, Erasure, Augment, Regal, Unveil):
    // partition ALL transitions by `(is_hit_vs_baseline, primary_next_step)` so 100% of
    // probability mass and exact weighted EV are preserved in 2–5 crisp buckets!
    struct Bucket {
        is_hit: bool,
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
    let mean_ev: f64 = {
        let p_tot: f64 = raw.iter().map(|r| r.prob).sum();
        if p_tot > 0.0 {
            raw.iter().map(|r| r.prob * r.ev_from_here_d).sum::<f64>() / p_tot
        } else {
            cur_val
        }
    };
    let ev_spread = raw[0].ev_from_here_d - raw.last().map_or(raw[0].ev_from_here_d, |r| r.ev_from_here_d);
    let unique_primary_nexts = {
        let mut seen: Vec<&str> = Vec::new();
        for r in &raw {
            let p_next = r.next_steps.first().map_or("Sell As-Is", String::as_str);
            if !seen.contains(&p_next) {
                seen.push(p_next);
            }
        }
        seen.len()
    };
    let all_same_hit_flag = raw
        .iter()
        .all(|r| (r.ev_from_here_d >= cur_val - 0.05) == (raw[0].ev_from_here_d >= cur_val - 0.05));
    // If every transition shares the same `(is_hit, primary_next)` (e.g. an Exalt where every roll
    // stops and sells as-is), split by value/quality tier so random multi-outcome steps never
    // collapse into a single "100% deterministic" bucket!
    let split_by_tier = unique_primary_nexts == 1 && all_same_hit_flag && ev_spread > 0.25;

    for r in &raw {
        let has_dead_add = !r.added.is_empty()
            && r.added
                .iter()
                .all(|&m| mod_group_name(m, meta.slot_id).is_none());
        let is_hit = if split_by_tier {
            !has_dead_add && r.ev_from_here_d >= mean_ev - 0.05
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
        let b_idx = if let Some(pos) = buckets
            .iter()
            .position(|b| b.is_hit == is_hit && b.primary_next == primary_next)
        {
            pos
        } else {
            buckets.push(Bucket {
                is_hit,
                primary_next: primary_next.clone(),
                prob: 0.0,
                ev_wsum: 0.0,
                es_wsum: 0.0,
                best_next_prob: -1.0,
                next_best: r.next_best.clone(),
                next_steps: r.next_steps.clone(),
                fam_weights: Vec::new(),
                member_count: 0,
                single_removed: if r.removed.len() == 1 {
                    Some(r.removed[0])
                } else {
                    None
                },
                same_removed: r.removed.len() == 1,
                single_added: if r.added.len() == 1 {
                    Some(r.added[0])
                } else {
                    None
                },
                single_label: None,
            });
            buckets.len() - 1
        };

        let b = &mut buckets[b_idx];
        b.prob += r.prob;
        b.ev_wsum += r.prob * r.ev_from_here_d;
        b.es_wsum += r.prob * (r.es_proj as f64);
        b.member_count += 1;
        if b.member_count == 1 {
            b.single_label = Some(describe_single_transition(act, &r.removed, &r.added, meta));
        } else {
            b.single_label = None;
            b.single_added = None;
            if !b.same_removed || r.removed.len() != 1 || b.single_removed != Some(r.removed[0]) {
                b.same_removed = false;
                b.single_removed = None;
            }
        }
        if r.prob > b.best_next_prob {
            b.best_next_prob = r.prob;
            b.next_best = r.next_best.clone();
            b.next_steps = r.next_steps.clone();
        }
        for &m in &r.added {
            if let Some(gn) = mod_group_name(m, meta.slot_id) {
                if let Some(entry) = b.fam_weights.iter_mut().find(|(nm, _)| *nm == gn) {
                    entry.1 += r.prob;
                } else {
                    b.fam_weights.push((gn, r.prob));
                }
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
            last.single_label = None;
            last.single_added = None;
            if !last.same_removed || !tail.same_removed || last.single_removed != tail.single_removed
            {
                last.same_removed = false;
                last.single_removed = None;
            }
            for (gn, w) in tail.fam_weights {
                if let Some(entry) = last.fam_weights.iter_mut().find(|(nm, _)| *nm == gn) {
                    entry.1 += w;
                } else {
                    last.fam_weights.push((gn, w));
                }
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
            let label = if let Some(lbl) = b.single_label {
                lbl
            } else {
                b.fam_weights.sort_by(|x, y| y.1.total_cmp(&x.1));
                let top_fams: Vec<&str> = b
                    .fam_weights
                    .iter()
                    .filter(|(_, w)| *w >= b.prob * 0.12)
                    .take(3)
                    .map(|(nm, _)| *nm)
                    .collect();
                let rem_prefix = if b.same_removed {
                    b.single_removed
                        .map(|tok| format!("Rerolls {} -> ", describe_mod_token(tok, meta.slot_id)))
                } else {
                    None
                };
                if let Some(rp) = rem_prefix {
                    if !b.is_hit && top_fams.is_empty() {
                        format!("{rp}low-tier brick")
                    } else if top_fams.is_empty() {
                        format!("{rp}off-stat roll")
                    } else if !b.is_hit {
                        format!("{rp}{} (low tier)", top_fams.join(" / "))
                    } else {
                        format!("{rp}{}", top_fams.join(" / "))
                    }
                } else if !b.is_hit {
                    if top_fams.is_empty() {
                        if is_reroll {
                            "Hits low-tier brick reroll".into()
                        } else {
                            "Hits low-tier / off-stat".into()
                        }
                    } else {
                        format!("Hits low-tier ({})", top_fams.join(" / "))
                    }
                } else if top_fams.is_empty() {
                    if is_reroll {
                        "Rerolls into off-stat mod".into()
                    } else {
                        "Hits off-stat mod".into()
                    }
                } else if is_reroll {
                    format!("Rerolls into {}", top_fams.join(" / "))
                } else {
                    format!("Hits {}", top_fams.join(" / "))
                }
            };
            ActionOutcome {
                prob: (b.prob * 10000.0).round() * 0.0001,
                label,
                es_proj: es_avg,
                ev_from_here_d: (ev_avg * 100.0).round() * 0.01,
                next_best: b.next_best,
                next_steps: b.next_steps,
                removed_mod: if b.same_removed { b.single_removed } else { None },
                added_mod: b.single_added,
            }
        })
        .collect()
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
    let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
    let crafted_cap = meta.crafted_mod_cap.max(1);
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    let can_add_crafted = crafted_cnt < crafted_cap;
    let has_desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;
    let cpd = pr.effective_cpd();
    let caps = resolve_caps(meta, pools);

    // 0a. Normal-Item Base Crafting (ONLY STOP, Greater/Perfect Transmute, Orb of Alchemy)
    if st.is_normal() {
        if meta.ilvl >= 44
            && let Some(c) = pr.price_chaos("Greater Orb of Transmutation")
        {
            out.push(Action {
                kind: ACT_TRANSMUTE,
                grade_perfect: false,
                target_idx: -1,
                cost_d: c / cpd,
            });
        }
        if meta.ilvl >= 70
            && let Some(c) = pr.price_chaos("Perfect Orb of Transmutation")
        {
            out.push(Action {
                kind: ACT_TRANSMUTE,
                grade_perfect: true,
                target_idx: -1,
                cost_d: c / cpd,
            });
        }
        if let Some(c) = pr.price_chaos("Orb of Alchemy") {
            out.push(Action {
                kind: ACT_ALCHEMY,
                grade_perfect: false,
                target_idx: -1,
                cost_d: c / cpd,
            });
        }
        return;
    }

    // 0b. Magic-Item Base Crafting (Greater Essences, Augment, Regal, Alchemy, Targeted Annulment)
    if st.is_magic() {
        if can_add_crafted {
            for (idx, ge) in caps.essences.iter().enumerate() {
                if !ge.is_greater || idx > i8::MAX as usize {
                    continue;
                }
                let has_fam = (0..(st.len as usize)).any(|i| {
                    mod_side(st.mods[i]) == ge.side && mod_fams_collide(mod_fam(st.mods[i]), ge.fam)
                });
                if !has_fam
                    && let Some(ge_c) = pr.price_chaos(&ge.name)
                {
                    out.push(Action {
                        kind: ACT_G_ESSENCE,
                        grade_perfect: false,
                        target_idx: idx as i8,
                        cost_d: ge_c / cpd,
                    });
                }
            }
        }
        let (p_cnt, s_cnt) = st.count_ps();
        // PoE2 1.0: Magic items cap at 2 explicit mods total (1P + 1S).
        // Augmentation is ONLY legal on a 1-mod Magic item (`p_cnt + s_cnt < 2`).
        if (p_cnt + s_cnt) < 2 && (p_cnt < 1 || s_cnt < 1) {
            if meta.ilvl >= 44
                && let Some(c) = pr.price_chaos("Greater Orb of Augmentation")
            {
                out.push(Action {
                    kind: ACT_AUGMENT,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: c / cpd,
                });
            }
            if meta.ilvl >= 70
                && let Some(c) = pr.price_chaos("Perfect Orb of Augmentation")
            {
                out.push(Action {
                    kind: ACT_AUGMENT,
                    grade_perfect: true,
                    target_idx: -1,
                    cost_d: c / cpd,
                });
            }
        }
        if meta.ilvl >= 35
            && let Some(c) = pr.price_chaos("Greater Regal Orb")
        {
            out.push(Action {
                kind: ACT_REGAL,
                grade_perfect: false,
                target_idx: -1,
                cost_d: c / cpd,
            });
        }
        if meta.ilvl >= 50
            && let Some(c) = pr.price_chaos("Perfect Regal Orb")
        {
            out.push(Action {
                kind: ACT_REGAL,
                grade_perfect: true,
                target_idx: -1,
                cost_d: c / cpd,
            });
        }
        // PoE2 1.0: Orb of Alchemy is legal on Normal OR Magic items (-> 4-mod Rare)
        if let Some(c) = pr.price_chaos("Orb of Alchemy") {
            out.push(Action {
                kind: ACT_ALCHEMY,
                grade_perfect: false,
                target_idx: -1,
                cost_d: c / cpd,
            });
        }
        // Targeted Annulment Omens on Magic items (requires >= 1 unfractured Prefix/Suffix)
        if let Some(an_c) = pr.price_chaos("Orb of Annulment") {
            let unfrac_p = (0..(st.len as usize))
                .any(|i| mod_side(st.mods[i]) == 0 && (mod_flags(st.mods[i]) & FLG_FRAC) == 0);
            let unfrac_s = (0..(st.len as usize))
                .any(|i| mod_side(st.mods[i]) == 1 && (mod_flags(st.mods[i]) & FLG_FRAC) == 0);
            if unfrac_p
                && let Some(sa_c) = pr.price_chaos("Omen of Sinistral Annulment")
            {
                out.push(Action {
                    kind: ACT_ANNUL_P,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (sa_c + an_c) / cpd,
                });
            }
            if unfrac_s
                && let Some(da_c) = pr.price_chaos("Omen of Dextral Annulment")
            {
                out.push(Action {
                    kind: ACT_ANNUL_S,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (da_c + an_c) / cpd,
                });
            }
        }
        return;
    }

    if has_veiled {
        out.push(Action {
            kind: ACT_UNVEIL_NO_ECHO,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 0.0,
        });
        if let Some(echoes_c) = pr.price_chaos("Omen of Abyssal Echoes") {
            out.push(Action {
                kind: ACT_UNVEIL_ECHO,
                grade_perfect: false,
                target_idx: -1,
                cost_d: echoes_c / cpd,
            });
        }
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
    let g_ex_c = pr.price_chaos("Greater Exalted Orb");
    let p_ex_c = pr.price_chaos("Perfect Exalted Orb");
    let g_ex_omen_c = pr.price_chaos("Omen of Greater Exaltation");
    let cat_omen_c = pr.price_chaos("Omen of Catalysing Exaltation");

    // 2. Open Prefix slams (hard meta.ilvl >= 35 for Greater Exalt / >= 50 for Perfect Exalt)
    if open_p > 0 {
        let sin_c_opt = if open_s > 0 {
            pr.price_chaos("Omen of Sinistral Exaltation")
        } else {
            Some(0.0)
        };
        if let Some(sin_c) = sin_c_opt {
            if open_p >= 2
                && let Some(go) = g_ex_omen_c
            {
                if meta.ilvl >= 35
                    && let Some(ge) = g_ex_c
                {
                    out.push(Action {
                        kind: ACT_EXALT_P2,
                        grade_perfect: false,
                        target_idx: -1,
                        cost_d: (sin_c + go + ge) / cpd,
                    });
                }
                if meta.ilvl >= 50
                    && let Some(pe) = p_ex_c
                {
                    out.push(Action {
                        kind: ACT_EXALT_P2,
                        grade_perfect: true,
                        target_idx: -1,
                        cost_d: (sin_c + go + pe) / cpd,
                    });
                }
            }
            if meta.ilvl >= 35
                && let Some(ge) = g_ex_c
            {
                out.push(Action {
                    kind: ACT_EXALT_P,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (sin_c + ge) / cpd,
                });
            }
            if meta.ilvl >= 50
                && let Some(pe) = p_ex_c
            {
                out.push(Action {
                    kind: ACT_EXALT_P,
                    grade_perfect: true,
                    target_idx: -1,
                    cost_d: (sin_c + pe) / cpd,
                });
            }
            // Data-driven Catalysing Exaltation (Ring/Amulet): emit each tag-matched priced Catalyst
            if meta.ilvl >= 35
                && matches!(meta.slot_id, SLOT_RING | SLOT_AMULET)
                && !has_fm_veiled
                && let (Some(co), Some(ge), Some(p)) = (cat_omen_c, g_ex_c, pools)
            {
                let blk = st.prefix_blocked_mask();
                for (ci, &(bit, cat_name)) in CATALYST_SPECS.iter().enumerate() {
                    if p.has_catalyst_target(0, 35, blk, bit)
                        && let Some(cat_unit) = pr.price_chaos(cat_name)
                    {
                        out.push(Action {
                            kind: ACT_CATALYSE_P,
                            grade_perfect: false,
                            target_idx: ci as i8,
                            cost_d: (sin_c + co + 20.0 * cat_unit + ge) / cpd,
                        });
                    }
                }
            }
        }
    }

    // 3. Open Suffix slams (hard meta.ilvl >= 35 for Greater Exalt / >= 50 for Perfect Exalt)
    if open_s > 0 {
        let dex_c_opt = if open_p > 0 {
            pr.price_chaos("Omen of Dextral Exaltation")
        } else {
            Some(0.0)
        };
        if let Some(dex_c) = dex_c_opt {
            if open_s >= 2
                && let Some(go) = g_ex_omen_c
            {
                if meta.ilvl >= 35
                    && let Some(ge) = g_ex_c
                {
                    out.push(Action {
                        kind: ACT_EXALT_S2,
                        grade_perfect: false,
                        target_idx: -1,
                        cost_d: (dex_c + go + ge) / cpd,
                    });
                }
                if meta.ilvl >= 50
                    && let Some(pe) = p_ex_c
                {
                    out.push(Action {
                        kind: ACT_EXALT_S2,
                        grade_perfect: true,
                        target_idx: -1,
                        cost_d: (dex_c + go + pe) / cpd,
                    });
                }
            }
            if meta.ilvl >= 35
                && let Some(ge) = g_ex_c
            {
                out.push(Action {
                    kind: ACT_EXALT_S,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (dex_c + ge) / cpd,
                });
            }
            if meta.ilvl >= 50
                && let Some(pe) = p_ex_c
            {
                out.push(Action {
                    kind: ACT_EXALT_S,
                    grade_perfect: true,
                    target_idx: -1,
                    cost_d: (dex_c + pe) / cpd,
                });
            }
            if meta.ilvl >= 35
                && matches!(meta.slot_id, SLOT_RING | SLOT_AMULET)
                && !has_fm_veiled
                && let (Some(co), Some(ge), Some(p)) = (cat_omen_c, g_ex_c, pools)
            {
                let sblk = st.suffix_blocked_mask();
                for (ci, &(bit, cat_name)) in CATALYST_SPECS.iter().enumerate() {
                    if p.has_catalyst_target(1, 35, sblk, bit)
                        && let Some(cat_unit) = pr.price_chaos(cat_name)
                    {
                        out.push(Action {
                            kind: ACT_CATALYSE_S,
                            grade_perfect: false,
                            target_idx: ci as i8,
                            cost_d: (dex_c + co + 20.0 * cat_unit + ge) / cpd,
                        });
                    }
                }
            }
        }
    }

    // 4. 100% Data-Driven Greater & Perfect Essences / Alloys from `poe2db_1_0.json`
    //    (respects crafted_mod_cap `FLG_CRAFTED`, fractured immunity, and Crystallisation side-strip).
    if can_add_crafted && !caps.essences.is_empty() {
        let mut unfrac_p = 0u8;
        let mut unfrac_s = 0u8;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & FLG_FRAC) == 0 {
                if mod_side(m) == 0 {
                    unfrac_p += 1;
                } else {
                    unfrac_s += 1;
                }
            }
        }
        let dex_cryst_c = pr.price_chaos("Omen of Dextral Crystallisation");
        let sin_cryst_c = pr.price_chaos("Omen of Sinistral Crystallisation");

        for (idx, ess) in caps.essences.iter().enumerate() {
            // PoE2 1.0 rule: Greater Essences (`essence` bucket) ONLY upgrade Magic -> Rare!
            // Rare -> Rare augmentation is STRICTLY `perfect_essence` (Perfect/Corrupted Essences & Alloys).
            if !ess.is_perfect || idx > i8::MAX as usize {
                continue;
            }
            let (unfrac_same, unfrac_other, open_same, cryst_c_opt) = if ess.side == 0 {
                (unfrac_p, unfrac_s, open_p, sin_cryst_c)
            } else {
                (unfrac_s, unfrac_p, open_s, dex_cryst_c)
            };
            if unfrac_same == 0 {
                continue;
            }
            // Skip if item already has this mod family/group on the target side
            let already_has = (0..(st.len as usize)).any(|i| {
                let m = st.mods[i];
                mod_side(m) == ess.side && mod_fams_collide(mod_fam(m), ess.fam)
            });
            if already_has {
                continue;
            }
            let Some(ess_c) = pr.price_chaos(&ess.name) else {
                continue;
            };
            let need_omen = open_same > 0 && unfrac_other > 0;
            if need_omen {
                if let Some(omen_c) = cryst_c_opt {
                    out.push(Action {
                        kind: ACT_ESSENCE_RARE,
                        grade_perfect: true,
                        target_idx: idx as i8,
                        cost_d: (ess_c + omen_c) / cpd,
                    });
                }
            } else {
                out.push(Action {
                    kind: ACT_ESSENCE_RARE,
                    grade_perfect: false,
                    target_idx: idx as i8,
                    cost_d: ess_c / cpd,
                });
            }
        }
    }

    // 5. Targeted Conquerors Forgemarks & Bloodvials (gated by poe2db `bloodmark`, hard ilvl >= min_ilvl, & live prices)
    if !fractured {
        let (fm35_nm, fm50_nm, bv_nm, _) = slot_forgemark_names(meta.slot_id);
        let fm1_nm = slot_scarlet_fm_name(meta.slot_id);
        let has_i50 = cat != CAT_JEWEL && !fm50_nm.is_empty() && fm50_nm != fm35_nm;
        let bv_min_ilvl = if caps.bloodmark_min_ilvl > 0 {
            caps.bloodmark_min_ilvl
        } else if meta.slot_id == SLOT_BELT {
            75
        } else {
            65
        };
        let has_bv_slot = caps.bloodmark_count > 0 && meta.ilvl >= bv_min_ilvl && !bv_nm.is_empty();
        let sevira_min_ilvl = if caps.sevira_bloodmark_min_ilvl > 0 {
            caps.sevira_bloodmark_min_ilvl
        } else {
            65
        };
        let has_amulet_sevira = meta.slot_id == SLOT_AMULET
            && caps.sevira_bloodmark_count > 0
            && meta.ilvl >= sevira_min_ilvl;

        let mut dead_s_idx: i8 = -1;
        let mut dead_s_key: (u8, u16, i16) = (u8::MAX, u16::MAX, i16::MAX);
        let mut weak_s_idx: i8 = -1;
        let mut weak_s_key: (i16, u16) = (i16::MAX, u16::MAX);
        let mut has_bv_veil = false;
        let mut dead_p_idx: i8 = -1;
        let mut dead_p_key: (u8, u16, i16) = (u8::MAX, u16::MAX, i16::MAX);
        let mut weak_p_idx: i8 = -1;
        let mut weak_p_key: (i16, u16) = (i16::MAX, u16::MAX);
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let mf = mod_flags(m);
            let mfam = mod_fam(m);
            if mfam == FAM_ELDRA_VEIL || mfam == FAM_SEVIRA_VEIL {
                has_bv_veil = true;
            }
            if (mf & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) != 0 {
                continue;
            }
            if mod_is_good_for_slot(m, meta.slot_id) {
                // Priority 1 fallback (ONLY used when NO dead mod remains on that side):
                // allow stacking a Forgemark onto weak T4/T5+ low-tier mods (e.g. T5 +23% Res),
                // while strictly protecting chase/special families.
                let mt = mod_tier(m);
                if mt >= 4
                    && !matches!(
                        mfam,
                        FAM_HORROR
                            | FAM_MINION
                            | FAM_MS
                            | FAM_SPELL_LVL
                            | FAM_PROJ_LVL
                            | FAM_MELEE_LVL
                            | FAM_ELDRA_S
                            | FAM_CHARM_SLOTS
                    )
                {
                    let wkey = (-(mt as i16), mod_val(m));
                    if mod_side(m) == 1 {
                        if weak_s_idx < 0 || wkey < weak_s_key {
                            weak_s_idx = i as i8;
                            weak_s_key = wkey;
                        }
                    } else if weak_p_idx < 0 || wkey < weak_p_key {
                        weak_p_idx = i as i8;
                        weak_p_key = wkey;
                    }
                }
                continue;
            }
            let key = (
                mod_dead_priority(m, meta.slot_id),
                mod_val(m),
                -(mod_tier(m) as i16),
            );
            if mod_side(m) == 1 {
                if dead_s_idx < 0 || key < dead_s_key {
                    dead_s_idx = i as i8;
                    dead_s_key = key;
                }
            } else if dead_p_idx < 0 || key < dead_p_key {
                dead_p_idx = i as i8;
                dead_p_key = key;
            }
        }
        if dead_s_idx < 0 {
            dead_s_idx = weak_s_idx;
        }
        if dead_p_idx < 0 {
            dead_p_idx = weak_p_idx;
        }
        if dead_p_idx >= 0 {
            // Scarlet Hide / Vermilion Gold / Crimson Iron (min_ilvl = 1, all ilvls)
            if !fm1_nm.is_empty()
                && let Some(c1) = pr.price_chaos(fm1_nm)
            {
                out.push(Action {
                    kind: ACT_HIDE_1,
                    grade_perfect: false,
                    target_idx: dead_p_idx,
                    cost_d: c1 / cpd,
                });
            }
            // Raw Bloodstone (Jewel, min_ilvl = 1) or Incurable Hide / Auric Gold / Sanguine Iron (min_ilvl = 35)
            if (cat == CAT_JEWEL || meta.ilvl >= 35)
                && let Some(c35) = pr.price_chaos(fm35_nm)
            {
                out.push(Action {
                    kind: ACT_HIDE_35,
                    grade_perfect: false,
                    target_idx: dead_p_idx,
                    cost_d: c35 / cpd,
                });
            }
            // Undying Hide / Eternal Gold / Sovereign Iron (min_ilvl = 50)
            if has_i50
                && meta.ilvl >= 50
                && let Some(c50) = pr.price_chaos(fm50_nm)
            {
                out.push(Action {
                    kind: ACT_HIDE_50,
                    grade_perfect: false,
                    target_idx: dead_p_idx,
                    cost_d: c50 / cpd,
                });
            }
        }
        if dead_s_idx >= 0 {
            if !fm1_nm.is_empty()
                && let Some(c1) = pr.price_chaos(fm1_nm)
            {
                out.push(Action {
                    kind: ACT_HIDE_S_1,
                    grade_perfect: false,
                    target_idx: dead_s_idx,
                    cost_d: c1 / cpd,
                });
            }
            if (cat == CAT_JEWEL || meta.ilvl >= 35)
                && let Some(c35) = pr.price_chaos(fm35_nm)
            {
                out.push(Action {
                    kind: ACT_HIDE_S_35,
                    grade_perfect: false,
                    target_idx: dead_s_idx,
                    cost_d: c35 / cpd,
                });
            }
            if has_i50
                && meta.ilvl >= 50
                && let Some(c50) = pr.price_chaos(fm50_nm)
            {
                out.push(Action {
                    kind: ACT_HIDE_S_50,
                    grade_perfect: false,
                    target_idx: dead_s_idx,
                    cost_d: c50 / cpd,
                });
            }
        }
        if has_bv_slot
            && dead_s_idx >= 0
            && !has_bv_veil
            && let Some(cbv) = pr.price_chaos(bv_nm)
        {
            out.push(Action {
                kind: ACT_ELDRA,
                grade_perfect: false,
                target_idx: dead_s_idx,
                cost_d: cbv / cpd,
            });
        }
        if has_amulet_sevira
            && dead_s_idx >= 0
            && !has_bv_veil
            && let Some(csev) = pr.price_chaos("Bloodvial of Sevira")
        {
            out.push(Action {
                kind: ACT_ELDRA,
                grade_perfect: true,
                target_idx: dead_s_idx,
                cost_d: csev / cpd,
            });
        }
        // 5b. Upgrading Forgemarks (ilvl <= 35, strictly requires mod_tier >= 2; multi-stackable before Reveal!)
        if meta.ilvl <= 35
            && cat != CAT_JEWEL
            && let (_, upg_aliases) = slot_upgrade_fm_names(meta.slot_id)
            && let Some(uc) = pr.price_chaos_any(upg_aliases)
        {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let mf = mod_flags(m);
                if (mf & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0
                    && mod_is_good_for_slot(m, meta.slot_id)
                    && mod_tier(m) >= 2
                {
                    let has_upgrade = pools.is_none_or(|p| {
                        p.next_tier_upgrade(mod_side(m), mod_fam(m), mod_tier(m), mod_val(m))
                            .is_some()
                    });
                    if has_upgrade {
                        out.push(Action {
                            kind: ACT_UPGRADE_FM,
                            grade_perfect: false,
                            target_idx: i as i8,
                            cost_d: uc / cpd,
                        });
                    }
                }
            }
        }
    }

    // 6. Abyssal Desecration (Preserved / Ancient i40+ / Gnawed i<=64 / Preserved Cranium on Jewels,
    //    plus Abyssal Lord Omens STRICTLY on Weapons, Quivers & Jewellery ONLY!)
    if !has_desecrated {
        let (pres_nm, anc_nm, gn_nm) = slot_bone_names(meta.slot_id);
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
        let allow_s = !caps.from_poe2db
            || caps.has_desecrated_s
            || pools.is_some_and(|p| !p.s0.is_empty());
        let allow_p = !caps.from_poe2db
            || caps.has_desecrated_p
            || pools.is_some_and(|p| !p.p0.is_empty());

        let need_dex = !(open_s > 0 && open_p == 0);
        let dex_omen_opt = if need_dex {
            pr.price_chaos("Omen of Dextral Necromancy")
        } else {
            Some(0.0)
        };
        let need_sin = !(open_p > 0 && open_s == 0);
        let sin_omen_opt = if need_sin {
            pr.price_chaos("Omen of Sinistral Necromancy")
        } else {
            Some(0.0)
        };

        // 6a. Preserved Rib / Collarbone / Jawbone / Cranium (min_ilvl = 1, all ilvls)
        if !pres_nm.is_empty()
            && let Some(bone_c) = pr.price_chaos(pres_nm)
        {
            if allow_s
                && (open_s > 0 || can_replace_s)
                && let Some(omen_c) = dex_omen_opt
            {
                out.push(Action {
                    kind: ACT_RIB_S,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (bone_c + omen_c) / cpd,
                });
            }
            if allow_p
                && (open_p > 0 || can_replace_p)
                && let Some(omen_c) = sin_omen_opt
            {
                out.push(Action {
                    kind: ACT_RIB_P,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (bone_c + omen_c) / cpd,
                });
            }
            // 6d. Abyssal Lord Omens (Sovereign/Ulaman, Liege/Amanamu, Blackblooded/Kurgal):
            //     STRICTLY Weapons, Quivers & Jewellery ONLY — NEVER legal on Armour/Focus/Shields/Jewels!
            if matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY) {
                for (li, &(omen_nm, _)) in ABYSSAL_LORD_OMENS.iter().enumerate() {
                    if let Some(lord_c) = pr.price_chaos(omen_nm) {
                        let has_lord_p = pools.is_none_or(|p| !p.desec_p_lords[li].is_empty());
                        let has_lord_s = pools.is_none_or(|p| !p.desec_s_lords[li].is_empty());
                        if allow_p
                            && has_lord_p
                            && (open_p > 0 || can_replace_p)
                            && let Some(sin_c) = sin_omen_opt
                        {
                            out.push(Action {
                                kind: ACT_LORD_DESEC,
                                grade_perfect: false,
                                target_idx: li as i8,
                                cost_d: (bone_c + sin_c + lord_c) / cpd,
                            });
                        }
                        if allow_s
                            && has_lord_s
                            && (open_s > 0 || can_replace_s)
                            && let Some(dex_c) = dex_omen_opt
                        {
                            out.push(Action {
                                kind: ACT_LORD_DESEC,
                                grade_perfect: true,
                                target_idx: li as i8,
                                cost_d: (bone_c + dex_c + lord_c) / cpd,
                            });
                        }
                    }
                }
            }
        }
        // 6b. Ancient Rib / Collarbone / Jawbone (min_ilvl = 40 with Family Retention, legal iff ilvl >= 40)
        if meta.ilvl >= 40
            && !anc_nm.is_empty()
            && let Some(anc_c) = pr.price_chaos(anc_nm)
        {
            if allow_s
                && (open_s > 0 || can_replace_s)
                && let Some(omen_c) = dex_omen_opt
            {
                out.push(Action {
                    kind: ACT_ANCIENT_RIB_S,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (anc_c + omen_c) / cpd,
                });
            }
            if allow_p
                && (open_p > 0 || can_replace_p)
                && let Some(omen_c) = sin_omen_opt
            {
                out.push(Action {
                    kind: ACT_ANCIENT_RIB_P,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (anc_c + omen_c) / cpd,
                });
            }
        }
        // 6c. Gnawed Rib / Collarbone / Jawbone (min_ilvl = 1, max_ilvl = 64 -> legal iff ilvl <= 64)
        if meta.ilvl <= 64
            && !gn_nm.is_empty()
            && let Some(gn_c) = pr.price_chaos(gn_nm)
        {
            if allow_s
                && (open_s > 0 || can_replace_s)
                && let Some(omen_c) = dex_omen_opt
            {
                out.push(Action {
                    kind: ACT_GNAWED_RIB_S,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (gn_c + omen_c) / cpd,
                });
            }
            if allow_p
                && (open_p > 0 || can_replace_p)
                && let Some(omen_c) = sin_omen_opt
            {
                out.push(Action {
                    kind: ACT_GNAWED_RIB_P,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (gn_c + omen_c) / cpd,
                });
            }
        }
    }

    // 6e. Resistance Fluxes (PoE2 1.0 Rework: Void / Blazing / Chilling / Crackling Flux)
    if !has_veiled && !has_fm_veiled && cat != CAT_JEWEL {
        let mut n_ele_total = 0u8;
        let mut n_unfrac_ele = 0u8;
        let mut has_explicit_chaos = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let mf = mod_flags(m);
            if (mf & FLG_CRAFTED) != 0 {
                continue;
            }
            let f = mod_fam(m);
            if f == FAM_GOOD_CHAOS_RES || f == FAM_DESEC_S {
                has_explicit_chaos = true;
            } else if matches!(f, FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1) {
                n_ele_total += 1;
                if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                    n_unfrac_ele += 1;
                }
            }
        }
        if n_unfrac_ele >= 1 && !has_explicit_chaos
            && let Some(vf_c) = pr.price_chaos("Void Flux")
        {
            out.push(Action {
                kind: ACT_VOID_FLUX,
                grade_perfect: false,
                target_idx: -1,
                cost_d: vf_c / cpd,
            });
        }
        if n_unfrac_ele >= 1 {
            // Determine present & unfractured Fire/Cold/Lightning bits from `meta.explicit_ele_mask`
            // (falling back cleanly to `n_ele_total` for synthetic CraftState fixtures).
            let (present_mask, unfrac_mask) = if meta.explicit_ele_mask != 0 {
                (meta.explicit_ele_mask & 0b111, (meta.explicit_ele_mask >> 4) & 0b111)
            } else {
                let pm = match n_ele_total {
                    0 => 0u8,
                    1 => 0b001u8,
                    2 => 0b011u8,
                    _ => 0b111u8,
                };
                (pm, pm)
            };
            let ele_specs: &[(u8, u8, &str)] = &[
                (1 << 0, ACT_BLAZING_FLUX, "Blazing Flux"),
                (1 << 1, ACT_CHILLING_FLUX, "Chilling Flux"),
                (1 << 2, ACT_CRACKLING_FLUX, "Crackling Flux"),
            ];
            for &(bit, act_kind, name) in ele_specs {
                // Legal iff target element is NOT already explicitly present AND >= 1 *other* unfractured ele res exists
                let has_target = (present_mask & bit) != 0;
                let has_other_unfrac = (unfrac_mask & !bit) != 0;
                if !has_target
                    && has_other_unfrac
                    && let Some(fc) = pr.price_chaos(name)
                {
                    out.push(Action {
                        kind: act_kind,
                        grade_perfect: false,
                        target_idx: -1,
                        cost_d: fc / cpd,
                    });
                }
            }
        }
    }

    // 7. Omen of Whittling + Greater / Perfect Chaos (lowest-ilvl unfractured mod — including Desecrated! — hard ilvl >= 35 / >= 50)
    let mut lo_i = 255u8;
    let mut lo_p_i = 255u8;
    let mut lo_s_i = 255u8;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) > 0 {
            let mi = mod_ilvl(m);
            if mi < lo_i {
                lo_i = mi;
            }
            if mod_side(m) == 0 && mi < lo_p_i {
                lo_p_i = mi;
            } else if mod_side(m) == 1 && mi < lo_s_i {
                lo_s_i = mi;
            }
        }
    }
    if lo_i < 255
        && let Some(wh_c) = pr.price_chaos("Omen of Whittling")
    {
        let mut hits_horror = false;
        let mut all_top_good = true;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) == lo_i {
                if mod_fam(m) == FAM_HORROR {
                    hits_horror = true;
                }
                // Allow upgrading tier >= 4 unfractured/desecrated mods on endgame i75+ bases
                // (e.g. Desecrated P4 79% ES Dauntless ilvl 54 -> T1/T2 %ES for 2.74d vs 11.96d Omen of Light!).
                if !mod_is_good_for_slot(m, meta.slot_id)
                    || (meta.ilvl >= 75 && mod_tier(m) >= 4)
                {
                    all_top_good = false;
                }
            }
        }
        if !hits_horror && !all_top_good {
            if meta.ilvl >= 35
                && let Some(gc) = pr.price_chaos("Greater Chaos Orb")
            {
                out.push(Action {
                    kind: ACT_WHITTLE_G,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (wh_c + gc) / cpd,
                });
            }
            if meta.ilvl >= 50
                && let Some(pc) = pr.price_chaos("Perfect Chaos Orb")
            {
                out.push(Action {
                    kind: ACT_WHITTLE_P,
                    grade_perfect: true,
                    target_idx: -1,
                    cost_d: (wh_c + pc) / cpd,
                });
            }
        }
    }

    // 7b. Omen of Sinistral / Dextral Erasure (+ Greater / Perfect Chaos) AND stacked Whittling + Erasure
    if meta.ilvl >= 35
        && !has_fm_veiled
        && cat != CAT_JEWEL
    {
        let gc_opt = pr.price_chaos("Greater Chaos Orb");
        let pc_opt = if meta.ilvl >= 50 {
            pr.price_chaos("Perfect Chaos Orb")
        } else {
            None
        };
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
        if unfrac_p_dead > 0
            && unfrac_p_good <= 2
            && let Some(se) = pr.price_chaos("Omen of Sinistral Erasure")
        {
            if let Some(gc) = gc_opt {
                out.push(Action {
                    kind: ACT_ERASURE_P,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (se + gc) / cpd,
                });
            }
            if let Some(pc) = pc_opt {
                out.push(Action {
                    kind: ACT_ERASURE_P,
                    grade_perfect: true,
                    target_idx: -1,
                    cost_d: (se + pc) / cpd,
                });
            }
        }
        if unfrac_s_dead > 0
            && unfrac_s_good <= 2
            && let Some(de) = pr.price_chaos("Omen of Dextral Erasure")
        {
            if let Some(gc) = gc_opt {
                out.push(Action {
                    kind: ACT_ERASURE_S,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: (de + gc) / cpd,
                });
            }
            if let Some(pc) = pc_opt {
                out.push(Action {
                    kind: ACT_ERASURE_S,
                    grade_perfect: true,
                    target_idx: -1,
                    cost_d: (de + pc) / cpd,
                });
            }
        }
        // 7b2. Stacked Omen of Whittling + Sinistral/Dextral Erasure (verified live 1.0):
        // Only emitted when the global lowest-ilvl mod is on the OPPOSITE side (so plain Whittling
        // would hit the wrong side!), while the target side's lowest-ilvl mod is dead or tier >= 4.
        if let Some(wh_c) = pr.price_chaos("Omen of Whittling") {
            if lo_p_i < 255
                && lo_s_i < lo_p_i
                && let Some(se) = pr.price_chaos("Omen of Sinistral Erasure")
            {
                let mut hits_horror = false;
                let mut target_upgradeable = false;
                for i in 0..(st.len as usize) {
                    let m = st.mods[i];
                    if mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) == lo_p_i {
                        if mod_fam(m) == FAM_HORROR {
                            hits_horror = true;
                        }
                        if !mod_is_good_for_slot(m, meta.slot_id)
                            || (meta.ilvl >= 75 && mod_tier(m) >= 4)
                        {
                            target_upgradeable = true;
                        }
                    }
                }
                if !hits_horror && target_upgradeable {
                    if let Some(gc) = gc_opt {
                        out.push(Action {
                            kind: ACT_WHITTLE_ERASURE_P,
                            grade_perfect: false,
                            target_idx: -1,
                            cost_d: (wh_c + se + gc) / cpd,
                        });
                    }
                    if let Some(pc) = pc_opt {
                        out.push(Action {
                            kind: ACT_WHITTLE_ERASURE_P,
                            grade_perfect: true,
                            target_idx: -1,
                            cost_d: (wh_c + se + pc) / cpd,
                        });
                    }
                }
            }
            if lo_s_i < 255
                && lo_p_i < lo_s_i
                && let Some(de) = pr.price_chaos("Omen of Dextral Erasure")
            {
                let mut hits_horror = false;
                let mut target_upgradeable = false;
                for i in 0..(st.len as usize) {
                    let m = st.mods[i];
                    if mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 && mod_ilvl(m) == lo_s_i {
                        if mod_fam(m) == FAM_HORROR {
                            hits_horror = true;
                        }
                        if !mod_is_good_for_slot(m, meta.slot_id)
                            || (meta.ilvl >= 75 && mod_tier(m) >= 4)
                        {
                            target_upgradeable = true;
                        }
                    }
                }
                if !hits_horror && target_upgradeable {
                    if let Some(gc) = gc_opt {
                        out.push(Action {
                            kind: ACT_WHITTLE_ERASURE_S,
                            grade_perfect: false,
                            target_idx: -1,
                            cost_d: (wh_c + de + gc) / cpd,
                        });
                    }
                    if let Some(pc) = pc_opt {
                        out.push(Action {
                            kind: ACT_WHITTLE_ERASURE_S,
                            grade_perfect: true,
                            target_idx: -1,
                            cost_d: (wh_c + de + pc) / cpd,
                        });
                    }
                }
            }
        }
    }

    // 7c. Omen of Light + Annul (only when an unfractured Desecrated mod exists)
    let has_removable_desecrated = (0..(st.len as usize)).any(|i| {
        let f = mod_flags(st.mods[i]);
        (f & FLG_DESEC) != 0 && (f & FLG_FRAC) == 0
    });
    if has_removable_desecrated
        && !has_veiled
        && !has_fm_veiled
        && let (Some(ol), Some(an)) = (
            pr.price_chaos("Omen of Light"),
            pr.price_chaos("Orb of Annulment"),
        )
    {
        out.push(Action {
            kind: ACT_OMEN_LIGHT,
            grade_perfect: false,
            target_idx: -1,
            cost_d: (ol + an) / cpd,
        });
    }

    // 8. Orb of Annulment + Targeted Annulment Omens (Sinistral / Dextral Annulment)
    //    (unrevealed Bloodmarks/Forgemarks ARE removable — only FLG_FRAC is immune!)
    let mut unfrac_cnt = 0u8;
    let mut unfrac_p_cnt = 0u8;
    let mut unfrac_s_cnt = 0u8;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FRAC) == 0 {
            unfrac_cnt += 1;
            if mod_side(m) == 0 {
                unfrac_p_cnt += 1;
            } else {
                unfrac_s_cnt += 1;
            }
        }
    }
    if let Some(an) = pr.price_chaos("Orb of Annulment") {
        if unfrac_cnt >= 2 || (unfrac_cnt == 1 && st.len >= 2) {
            out.push(Action {
                kind: ACT_ANNUL,
                grade_perfect: false,
                target_idx: -1,
                cost_d: an / cpd,
            });
        }
        if unfrac_p_cnt >= 1
            && let Some(sa) = pr.price_chaos("Omen of Sinistral Annulment")
        {
            out.push(Action {
                kind: ACT_ANNUL_P,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (sa + an) / cpd,
            });
        }
        if unfrac_s_cnt >= 1
            && let Some(da) = pr.price_chaos("Omen of Dextral Annulment")
        {
            out.push(Action {
                kind: ACT_ANNUL_S,
                grade_perfect: false,
                target_idx: -1,
                cost_d: (da + an) / cpd,
            });
        }
    }

    // 9. Fracturing Orb (Armour, Jewellery, Weapon, Quiver — >= 4 fracturable non-desecrated mods)
    let mut fracturable_cnt = 0u8;
    for i in 0..(st.len as usize) {
        if (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
            fracturable_cnt += 1;
        }
    }
    if !fractured
        && !has_fm_veiled
        && cat != CAT_JEWEL
        && fracturable_cnt >= 4
        && let Some(fr_c) = pr.price_chaos("Fracturing Orb")
    {
        out.push(Action {
            kind: ACT_FRACTURE,
            grade_perfect: false,
            target_idx: -1,
            cost_d: fr_c / cpd,
        });
    }

    // 10. Honest 1c Chaos Orb reroll (generic across all slots + clean no-MS / low-ES 25% MS Boots bases)
    let mut has_good_unfrac = false;
    let mut max_ms = 0u16;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if mod_side(m) == 0 && mod_fam(m) == FAM_MS {
            max_ms = max_ms.max(mod_val(m));
        }
        if (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0
            && mod_is_good_for_slot(m, meta.slot_id)
        {
            has_good_unfrac = true;
        }
    }
    let allow_chaos_2mod = st.len == 2 && !fractured && !has_good_unfrac;
    // D6 fix: Do NOT hard-block 1c Chaos at MS == 25% when unfractured and proj_es < 250!
    let keep_ms_boots = max_ms >= 30 || (max_ms >= 25 && projected_es(st, meta, false) >= 250);
    let allow_chaos_clean_no_ms_boots =
        meta.slot_id == SLOT_BOOTS && !fractured && !keep_ms_boots && st.len >= 3;
    if !has_veiled
        && !has_fm_veiled
        && st.len >= 1
        && ((!fractured && (st.len == 1 || allow_chaos_2mod || allow_chaos_clean_no_ms_boots))
            || (fractured && unfrac_cnt == 1))
        && let Some(ch_c) = pr.price_chaos("Chaos Orb")
    {
        out.push(Action {
            kind: ACT_CHAOS_1C,
            grade_perfect: false,
            target_idx: -1,
            cost_d: ch_c / cpd,
        });
    }
}

/// Dynamically prune high-branching data-driven action families (`ACT_ESSENCE_RARE`, `ACT_G_ESSENCE`,
/// `ACT_CATALYSE_P`, `ACT_CATALYSE_S`) using live 1-step ΔEV from the active [`LeafValuator`]
/// so all slot-legal `poe2db_1_0.json` Essences/Alloys and Catalysts compete on merit.
#[allow(clippy::too_many_arguments)]
fn prune_dynamic_actions_with_valuator(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    valuator: &dyn LeafValuator,
    mut eval_cache: Option<&mut FastMap<(u64, u64), f64>>,
    is_root: bool,
    acts: &mut Vec<Action>,
) {
    let ess_limit = if is_root { 6usize } else { 1usize };
    let cat_limit = if is_root { 2usize } else { 1usize };

    let ess_cnt = acts
        .iter()
        .filter(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_G_ESSENCE))
        .count();
    let cat_p_cnt = acts.iter().filter(|a| a.kind == ACT_CATALYSE_P).count();
    let cat_s_cnt = acts.iter().filter(|a| a.kind == ACT_CATALYSE_S).count();
    if ess_cnt <= ess_limit && cat_p_cnt <= cat_limit && cat_s_cnt <= cat_limit {
        return;
    }

    let mut eval_cached = |s: &CraftState| -> f64 {
        if let Some(cache) = eval_cache.as_deref_mut() {
            let fh = eval_feature_hash(s, meta);
            if let Some(&v) = cache.get(fh, fh.0) {
                return v;
            }
            let (_, q50) = eval_terminal_net_with_valuator(s, meta, valuator, pr);
            cache.insert(fh, fh.0, q50, |k| k.0);
            q50
        } else {
            valuator.eval_state(s, meta).1
        }
    };

    let base_q50 = eval_cached(st);
    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(32);

    let mut score_action = |act: &Action| -> f64 {
        transitions(st, act, meta, pools, &mut pbuf, &mut pbuf2, &mut trans);
        if trans.is_empty() {
            return f64::NEG_INFINITY;
        }
        let mut ev = -act.cost_d;
        for &(p, ns) in &trans {
            ev += p * eval_cached(&ns);
        }
        ev - base_q50
    };

    let mut ess_scored: Vec<(usize, f64)> = Vec::new();
    let mut cat_p_scored: Vec<(usize, f64)> = Vec::new();
    let mut cat_s_scored: Vec<(usize, f64)> = Vec::new();
    for (i, a) in acts.iter().enumerate() {
        match a.kind {
            ACT_ESSENCE_RARE | ACT_G_ESSENCE if ess_cnt > ess_limit => {
                ess_scored.push((i, score_action(a)));
            }
            ACT_CATALYSE_P if cat_p_cnt > cat_limit => {
                cat_p_scored.push((i, score_action(a)));
            }
            ACT_CATALYSE_S if cat_s_cnt > cat_limit => {
                cat_s_scored.push((i, score_action(a)));
            }
            _ => {}
        }
    }

    let mut keep = vec![true; acts.len()];
    for (scored, limit) in [
        (&mut ess_scored, ess_limit),
        (&mut cat_p_scored, cat_limit),
        (&mut cat_s_scored, cat_limit),
    ] {
        if scored.len() > limit {
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
            for &(idx, _) in scored.iter().skip(limit) {
                keep[idx] = false;
            }
        }
    }

    let mut w = 0usize;
    for r in 0..acts.len() {
        if keep[r] {
            acts[w] = acts[r];
            w += 1;
        }
    }
    acts.truncate(w);
}

fn prune_dynamic_actions_by_gbdt(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    is_root: bool,
    acts: &mut Vec<Action>,
) {
    let v = GbdtValuator(bank);
    prune_dynamic_actions_with_valuator(st, meta, pr, pools, &v, None, is_root, acts);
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
            // with Family Retention in ModPools and combined Prefix+Suffix weights (matching poe2-craftsim side_split=False).
            let tr_min_i: u8 = if act.grade_perfect { 70 } else { 44 };
            let magic = st.as_magic();
            let blk = magic.prefix_blocked_mask();
            let sblk = magic.suffix_blocked_mask();
            pools.prefix_outcomes(tr_min_i, blk, false, pbuf);
            pools.suffix_outcomes(tr_min_i, sblk, false, pbuf2);
            let p_w = if !pbuf.is_empty() {
                pools.unblocked_prefix_weight(tr_min_i, blk)
            } else {
                0.0
            };
            let s_w = if !pbuf2.is_empty() {
                pools.unblocked_suffix_weight(tr_min_i, sblk)
            } else {
                0.0
            };
            let tot_w = p_w + s_w;
            let p_share = if tot_w > 0.0 {
                p_w / tot_w
            } else if !pbuf.is_empty() && !pbuf2.is_empty() {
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
            // PoE2 1.0: Orb of Alchemy upgrades Normal OR WIPES non-fractured Magic mods -> fresh 4-mod Rare.
            let mut rare = CraftState::empty().as_rare();
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) != 0 {
                    rare = rare.with_added(m);
                }
            }
            let (cur_p, cur_s) = rare.count_ps();
            let (max_p, max_s) = slot_max_ps(meta.slot_id);
            let target_total = 4u8.min(max_p + max_s);
            let need = target_total.saturating_sub(cur_p + cur_s);
            if need == 0 {
                out.push((1.0, rare));
                return;
            }
            let combos: Vec<(f64, u8, u8)> = if cur_p == 0 && cur_s == 0 {
                if max_p >= 3 && max_s >= 3 {
                    vec![(0.50, 2, 2), (0.25, 3, 1), (0.25, 1, 3)]
                } else {
                    vec![(1.0, 2, 2)]
                }
            } else {
                // Fractured Magic -> 4-mod Rare: enumerate valid (add_p, add_s) summing to `need` within (max_p, max_s)
                let mut valid = Vec::new();
                for add_p in 0..=need {
                    let add_s = need - add_p;
                    if cur_p + add_p <= max_p && cur_s + add_s <= max_s {
                        valid.push((add_p, add_s));
                    }
                }
                let inv = if valid.is_empty() {
                    0.0
                } else {
                    1.0 / (valid.len() as f64)
                };
                valid.into_iter().map(|(ap, as_)| (inv, ap, as_)).collect()
            };
            let mut cur: Vec<(f64, CraftState)> = Vec::with_capacity(16);
            let mut nxt: Vec<(f64, CraftState)> = Vec::with_capacity(64);
            for &(combo_p, np, ns) in &combos {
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
        ACT_ANNUL_P | ACT_ANNUL_S => {
            let target_side = if act.kind == ACT_ANNUL_P { 0u8 } else { 1u8 };
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == target_side && (mod_flags(m) & FLG_FRAC) == 0 {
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
        ACT_ESSENCE_RARE => {
            let Some(ess) = caps.essences.get(act.target_idx.max(0) as usize) else {
                return;
            };
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == ess.side && (mod_flags(m) & FLG_FRAC) == 0 {
                    unfrac[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            let tok = pack_mod(ess.side, ess.fam, ess.tier, ess.ilvl, ess.val, FLG_CRAFTED);
            for &idx in unfrac.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, tok));
            }
        }
        ACT_ELDRA => {
            if act.target_idx < 0 {
                return;
            }
            let fam = if meta.slot_id == SLOT_AMULET && act.grade_perfect {
                FAM_SEVIRA_VEIL
            } else {
                FAM_ELDRA_VEIL
            };
            let veil = pack_mod(1, fam, 0, 65, 0, FLG_FM_VEILED);
            out.push((1.0, st.with_replaced(act.target_idx as usize, veil)));
        }
        ACT_HIDE_1 | ACT_HIDE_S_1 | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_HIDE_S_50 => {
            if act.target_idx < 0 {
                return;
            }
            let idx = act.target_idx as usize;
            let side = mod_side(st.mods[idx]);
            let fam = match act.kind {
                ACT_HIDE_1 | ACT_HIDE_S_1 => FAM_HIDE1_VEIL,
                ACT_HIDE_50 | ACT_HIDE_S_50 => FAM_HIDE50_VEIL,
                _ => FAM_HIDE35_VEIL,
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
                if vfam == FAM_ELDRA_VEIL || vfam == FAM_SEVIRA_VEIL {
                    let bm_slice = if vfam == FAM_SEVIRA_VEIL && !caps.sevira_bloodmark_outcomes.is_empty() {
                        &caps.sevira_bloodmark_outcomes
                    } else {
                        &caps.bloodmark_outcomes
                    };
                    if !bm_slice.is_empty() {
                        for &(p0, s0) in &cur {
                            for &(dp, tok) in bm_slice {
                                add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                            }
                        }
                    } else {
                        let t_other = pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC);
                        for &(p0, s0) in &cur {
                            add_trans(&mut nxt, p0, s0.with_added(t_other));
                        }
                    }
                } else if mod_side(vm) == 1 {
                    let mi = if cat == CAT_JEWEL || vfam == FAM_HIDE1_VEIL {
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
                    let mi = if cat == CAT_JEWEL || vfam == FAM_HIDE1_VEIL {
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
                if fm_cnt >= 2 {
                    prune_states_top_k(&mut nxt, 24);
                }
                std::mem::swap(&mut cur, &mut nxt);
            }
            for (p, s) in cur {
                add_trans(out, p, s);
            }
        }
        ACT_RIB_P | ACT_ANCIENT_RIB_P | ACT_GNAWED_RIB_P => {
            let vfam = if act.kind == ACT_ANCIENT_RIB_P {
                FAM_DESEC_VEIL_ANC_P
            } else {
                FAM_DESEC_VEIL_P
            };
            let veil = pack_mod(0, vfam, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (open_p, _open_s) = st.open_ps(meta.slot_id);
            if open_p > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            // P==max_p (even if S < max_s): Omen of Sinistral Necromancy + Bone replaces 1 random unfractured Prefix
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
        ACT_RIB_S | ACT_ANCIENT_RIB_S | ACT_GNAWED_RIB_S => {
            let vfam = if act.kind == ACT_ANCIENT_RIB_S {
                FAM_DESEC_VEIL_ANC_S
            } else {
                FAM_DESEC_VEIL
            };
            let veil = pack_mod(1, vfam, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (_open_p, open_s) = st.open_ps(meta.slot_id);
            if open_s > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            // S==max_s (even if P < max_p): Omen of Dextral Necromancy + Bone replaces 1 random unfractured Suffix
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
        ACT_LORD_DESEC => {
            let side = u8::from(act.grade_perfect);
            let vfam = match act.target_idx {
                0 => FAM_LORD_ULAMAN_VEIL,
                1 => FAM_LORD_AMANAMU_VEIL,
                _ => FAM_LORD_KURGAL_VEIL,
            };
            let veil = pack_mod(side, vfam, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (open_p, open_s) = st.open_ps(meta.slot_id);
            let open_same = if side == 0 { open_p } else { open_s };
            if open_same > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            let mut unfrac = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == side && (mod_flags(m) & FLG_FRAC) == 0 {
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
            let vfam = mod_fam(vm);
            let (min_ilvl, lord_idx) = match vfam {
                FAM_DESEC_VEIL_ANC_P | FAM_DESEC_VEIL_ANC_S => (40u8, None),
                FAM_LORD_ULAMAN_VEIL => (0u8, Some(0usize)),
                FAM_LORD_AMANAMU_VEIL => (0u8, Some(1usize)),
                FAM_LORD_KURGAL_VEIL => (0u8, Some(2usize)),
                _ => (0u8, None),
            };
            let blk = if side == 0 {
                base.prefix_blocked_mask()
            } else {
                base.suffix_blocked_mask()
            };
            pools.unveil_outcomes_with_opts(side, blk, meta, is_echo, min_ilvl, lord_idx, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, base.with_added(tok));
            }
        }
        ACT_VOID_FLUX => {
            // PoE2 1.0: Void Flux replaces 1 random unfractured explicit Ele Res with Chaos Res at the exact same tier!
            let mut idxs = [0usize; 6];
            let mut cnt = 0usize;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let mf = mod_flags(m);
                let f = mod_fam(m);
                if (mf & (FLG_FRAC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0
                    && matches!(f, FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1)
                {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                let m = st.mods[idx];
                let t = mod_tier(m).clamp(1, 6);
                let (c_ilvl, c_val) = pools
                    .tier_table
                    .iter()
                    .find(|&&(s, f, tt, _, _)| s == 1 && f == FAM_GOOD_CHAOS_RES && tt == t)
                    .map(|&(_, _, _, il, v)| (il.max(1), v))
                    .unwrap_or_else(|| {
                        let fallback_val = match t {
                            1 => 25u16,
                            2 => 21,
                            3 => 17,
                            4 => 14,
                            5 => 10,
                            _ => 7,
                        };
                        (mod_ilvl(m).max(16), fallback_val)
                    });
                let new_flg = mod_flags(m) & !FLG_DESEC;
                let chaos_tok = pack_mod(1, FAM_GOOD_CHAOS_RES, t, c_ilvl, c_val, new_flg);
                add_trans(out, pr, st.with_replaced(idx, chaos_tok));
            }
        }
        ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX => {
            // Ele-to-Ele Resistance Flux preserves tier & total elemental resistance value
            out.push((1.0, *st));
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
            let era_min_i = if act.grade_perfect { 50u8 } else { 35u8 };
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
                    let p_w = pools.unblocked_prefix_weight(era_min_i, blk);
                    let s_w = pools.unblocked_suffix_weight(era_min_i, sblk);
                    let tot_w = p_w + s_w;
                    if tot_w > 0.0 { p_w / tot_w } else { 0.5 }
                };
                if p_share > 0.0 {
                    pools.prefix_outcomes(era_min_i, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * p_share * pr, tmp.with_added(tok));
                    }
                }
                if 1.0 - p_share > 0.0 {
                    pools.suffix_outcomes(era_min_i, sblk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * (1.0 - p_share) * pr, tmp.with_added(tok));
                    }
                }
            }
        }
        ACT_WHITTLE_ERASURE_P | ACT_WHITTLE_ERASURE_S => {
            let target_side = if act.kind == ACT_WHITTLE_ERASURE_P { 0u8 } else { 1u8 };
            let era_min_i = if act.grade_perfect { 50u8 } else { 35u8 };
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == target_side
                    && (mod_flags(m) & FLG_FRAC) == 0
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
                if mod_side(m) == target_side
                    && (mod_flags(m) & FLG_FRAC) == 0
                    && mod_ilvl(m) == lo_i
                {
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
                    let p_w = pools.unblocked_prefix_weight(era_min_i, blk);
                    let s_w = pools.unblocked_suffix_weight(era_min_i, sblk);
                    let tot_w = p_w + s_w;
                    if tot_w > 0.0 { p_w / tot_w } else { 0.5 }
                };
                if p_share > 0.0 {
                    pools.prefix_outcomes(era_min_i, blk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * p_share * pr, tmp.with_added(tok));
                    }
                }
                if 1.0 - p_share > 0.0 {
                    pools.suffix_outcomes(era_min_i, sblk, false, pbuf);
                    for &(pr, tok) in pbuf.iter() {
                        add_trans(out, p_rem * (1.0 - p_share) * pr, tmp.with_added(tok));
                    }
                }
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
            let old_v = mod_val(m);
            let Some((new_t, new_ilvl, new_v)) =
                pools.next_tier_upgrade(side, f, mod_tier(m), old_v)
            else {
                return;
            };
            let new_flg = (mod_flags(m) & !(FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) | FLG_FRAC;
            let upg = pack_mod(side, f, new_t, mod_ilvl(m).max(new_ilvl), new_v, new_flg);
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
            // PoE2 1.0: Greater Regal = i35+, Perfect Regal = i50+ (with Family Retention in ModPools)
            // using combined Prefix+Suffix weights (matching poe2-craftsim default side_split=False).
            let rare = st.as_rare();
            let blk = rare.prefix_blocked_mask();
            let sblk = rare.suffix_blocked_mask();
            pools.prefix_outcomes(min_i, blk, false, pbuf);
            pools.suffix_outcomes(min_i, sblk, false, pbuf2);
            let p_w = if !pbuf.is_empty() {
                pools.unblocked_prefix_weight(min_i, blk)
            } else {
                0.0
            };
            let s_w = if !pbuf2.is_empty() {
                pools.unblocked_suffix_weight(min_i, sblk)
            } else {
                0.0
            };
            let tot_w = p_w + s_w;
            let p_share = if tot_w > 0.0 {
                p_w / tot_w
            } else if !pbuf.is_empty() && !pbuf2.is_empty() {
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
            let Some(ge) = caps.essences.get(act.target_idx.max(0) as usize) else {
                return;
            };
            let rare = st.as_rare();
            let tok = pack_mod(ge.side, ge.fam, ge.tier, ge.ilvl, ge.val, FLG_CRAFTED);
            out.push((1.0, rare.with_added(tok)));
        }
        ACT_CATALYSE_P => {
            let cat_bit = CATALYST_SPECS
                .get(act.target_idx.max(0) as usize)
                .map_or(0, |&(b, _)| b);
            let blk = st.prefix_blocked_mask();
            pools.prefix_outcomes_catalysed(35, blk, cat_bit, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, st.with_added(tok));
            }
        }
        ACT_CATALYSE_S => {
            let cat_bit = CATALYST_SPECS
                .get(act.target_idx.max(0) as usize)
                .map_or(0, |&(b, _)| b);
            let sblk = st.suffix_blocked_mask();
            pools.suffix_outcomes_catalysed(35, sblk, cat_bit, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, st.with_added(tok));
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
        || f == FAM_ES_RECHARGE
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
    bank: Option<&GbdtBank>,
    is_root: bool,
    out: &mut Vec<Action>,
) {
    legal_actions_with_pools(st, meta, pr, Some(pools), out);
    if meta.corrupted || st.is_unique() || st.is_normal() {
        return;
    }
    if st.is_magic() {
        prune_dynamic_actions_by_gbdt(st, meta, pr, pools, bank, is_root, out);
        return;
    }
    out.retain(|a| a.kind != ACT_CHAOS_LOOP);

    let (open_p, open_s) = st.open_ps(meta.slot_id);
    if !is_root {
        if open_p >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_P);
        }
        if open_s >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_S);
        }
        // Keep MDP state graph compact: prune symmetric ele-to-ele Fluxes and low-tier duplicate bones/hides in inner nodes
        out.retain(|a| {
            !matches!(
                a.kind,
                ACT_BLAZING_FLUX
                    | ACT_CHILLING_FLUX
                    | ACT_CRACKLING_FLUX
                    | ACT_GNAWED_RIB_P
                    | ACT_GNAWED_RIB_S
                    | ACT_LORD_DESEC
            )
        });
    }

    prune_dynamic_actions_by_gbdt(st, meta, pr, pools, bank, is_root, out);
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
pub fn eval_terminal_net_with_valuator(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    pr: &SolverPrices,
) -> (f64, f64) {
    let (q30, q50) = valuator.eval_state(st, meta);
    let fin = compute_finishing_cost(meta, pr).total_div;
    (
        ((q30 - fin).max(0.0) * 100.0).round() * 0.01,
        ((q50 - fin).max(0.0) * 100.0).round() * 0.01,
    )
}

#[inline]
pub fn eval_terminal_net(
    st: &CraftState,
    meta: &ItemMeta,
    bank: Option<&GbdtBank>,
    pr: &SolverPrices,
) -> (f64, f64) {
    eval_terminal_net_with_valuator(st, meta, &GbdtValuator(bank), pr)
}

#[inline]
pub(crate) fn eval_feature_hash(st: &CraftState, meta: &ItemMeta) -> (u64, u64) {
    if st.is_chaos_cont() {
        return (
            (1u64 << 63) | (mod_val(st.mods[0]) as u64),
            0xdeadbeefcafebabe,
        );
    }
    let mut x = [0.0f64; MAX_SLOT_FEATURES];
    let len = build_feature_vec_into(st, meta, FeaturizeMode::Projected, &mut x);
    let flg = ((st.flags_union() & (FLG_FRAC | FLG_CRAFTED)) as u64)
        | ((st.rarity as u64) << 8)
        | (if st.is_magic() { 1u64 << 12 } else { 0 });
    let mut h1: u64 = 0x243f6a8885a308d3u64 ^ flg.wrapping_mul(0x517cc1b727220a95);
    let mut h2: u64 = 0x13198a2e03707344u64 ^ flg.wrapping_mul(0x94d049bb133111eb);
    for (i, &val) in x.iter().enumerate().take(len.max(N_BASE_FEATURES)) {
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
    pr: &'a SolverPrices,
    pools: &'a ModPools,
    valuator: &'a dyn LeafValuator,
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
        let (_, p50) = eval_terminal_net_with_valuator(st, &self.meta, self.valuator, self.pr);
        self.eval_cache.insert(fh, fh.0, p50, |k| k.0);
        p50
    }

    fn solve(&mut self, st: CraftState, d: u8) -> (f64, Action) {
        let stop_act = Action::stop();
        if st.is_chaos_cont() {
            return (self.eval_q50(&st), stop_act);
        }
        if d == 0 {
            // Terminal auto-reveal: an unrevealed Forgemark/Bloodmark or Desecration veil costs 0c to reveal
            // and has 0 stats while veiled — resolve its expected unveiled value instead of valuing the placeholder as 0!
            let flg = st.flags_union();
            if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                let reveal_act = Action {
                    kind: if (flg & FLG_VEILED) != 0 {
                        ACT_UNVEIL_NO_ECHO
                    } else {
                        ACT_UNVEIL_FM
                    },
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: 0.0,
                };
                let mut pbuf = Vec::with_capacity(28);
                let mut pbuf2 = Vec::with_capacity(28);
                let mut trans = Vec::with_capacity(32);
                transitions(
                    &st, &reveal_act, &self.meta, self.pools, &mut pbuf, &mut pbuf2, &mut trans,
                );
                if !trans.is_empty() {
                    let mut ev = 0.0f64;
                    for &(pr, ns) in &trans {
                        ev += pr * self.eval_q50(&ns);
                    }
                    return (ev, reveal_act);
                }
            }
            return (self.eval_q50(&st), stop_act);
        }
        let ek = ExpKey { st, d };
        let eh = ek.hash();
        if let Some(&res) = self.memo.get(ek, eh) {
            return res;
        }

        let mut best_v = self.eval_q50(&st);
        let mut best_a = stop_act;

        let mut acts = Vec::with_capacity(28);
        legal_actions_with_pools(&st, &self.meta, self.pr, Some(self.pools), &mut acts);

        let (op, os) = st.open_ps(self.meta.slot_id);
        if op >= 2 {
            acts.retain(|a| a.kind != ACT_EXALT_P);
        }
        if os >= 2 {
            acts.retain(|a| a.kind != ACT_EXALT_S);
        }
        // Keep deep branching fast: prune symmetric ele-to-ele Fluxes and duplicate low-tier inner actions
        let has_rib_p = acts.iter().any(|a| a.kind == ACT_RIB_P);
        let has_rib_s = acts.iter().any(|a| a.kind == ACT_RIB_S);
        acts.retain(|a| {
            if matches!(
                a.kind,
                ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX | ACT_ALCHEMY
            ) {
                return false;
            }
            if has_rib_p && a.kind == ACT_GNAWED_RIB_P {
                return false;
            }
            if has_rib_s && a.kind == ACT_GNAWED_RIB_S {
                return false;
            }
            if a.kind == ACT_LORD_DESEC && d >= 2 {
                return false;
            }
            if st.len >= 3 && d >= 2 && a.kind == ACT_CHAOS_1C {
                return false;
            }
            // At inner depth >= 2, skip expensive high-branching secondary gambles while preserving
            // EVERY core multi-step line (Horror/Essences, stacked Hides, Eldra, Preserved & Ancient Ribs, Unveil, Exalt, Annul, Void Flux)
            if d >= 2
                && matches!(
                    a.kind,
                    ACT_WHITTLE_G
                        | ACT_WHITTLE_P
                        | ACT_ERASURE_P
                        | ACT_ERASURE_S
                        | ACT_WHITTLE_ERASURE_P
                        | ACT_WHITTLE_ERASURE_S
                        | ACT_FRACTURE
                        | ACT_HIDE_50
                        | ACT_HIDE_S_50
                        | ACT_ANNUL_P
                        | ACT_ANNUL_S
                        | ACT_OMEN_LIGHT
                )
            {
                return false;
            }
            // At Depth-4 inner top ply (`d >= 3`), also skip plain Annul & Void Flux so Horror -> Ancient Rib / Hide / Eldra stays <150ms
            if d >= 3 && matches!(a.kind, ACT_ANNUL | ACT_VOID_FLUX) {
                return false;
            }
            true
        });
        prune_dynamic_actions_with_valuator(
            &st,
            &self.meta,
            self.pr,
            self.pools,
            self.valuator,
            Some(&mut self.eval_cache),
            false,
            &mut acts,
        );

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
            if d >= 3 && trans.len() > 6 {
                prune_states_top_k(&mut trans, 6);
            } else if d >= 2 && trans.len() > 8 {
                prune_states_top_k(&mut trans, 8);
            }
            let next_d = d - 1;
            let mut ev = -act.cost_d;
            if next_d == 0 {
                for &(pr, ns) in &trans {
                    if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                        let (sv, _) = self.solve(ns, 0);
                        ev += pr * sv;
                    } else {
                        ev += pr * self.eval_q50(&ns);
                    }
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

/// Exact discounted infinite-horizon Bellman fixed point (`gamma = 0.94`) for repeatable
/// `1c` Chaos Spam on a clean unfractured, uncrafted, prefix-full `2S i82+` ES Boots base:
/// solves `V* = -c + sum_i p_i * max(v_i, gamma * V*)` in `O(K log K)`.
fn chaos_spam_bellman_ev(outcomes: &[(f64, f64)], cost_d: f64, fallback_ev: f64) -> f64 {
    let mut sorted: Vec<(f64, f64)> = outcomes.to_vec();
    sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    let gamma = 0.94f64;
    let mut best_v = fallback_ev;
    let mut sum_p = 0.0f64;
    let mut sum_pv = 0.0f64;
    for &(p, v) in &sorted {
        sum_p += p;
        sum_pv += p * v;
        let denom = (1.0 - gamma * (1.0 - sum_p).max(0.0)).max(1e-6);
        let cand = (sum_pv - cost_d) / denom;
        if cand > best_v {
            best_v = cand;
        }
    }
    best_v
}

/// Sort ranked lines descending by EV with deterministic, strictly transitive tie-breaking.
///
/// - Within `0.015d` of the best EV, breaks commutative ties in favor of higher-leverage /
///   lower-commitment first steps (`Horror/Essence` > `Rib` [if unfractured & undesecrated] >
///   `Hide Prefix` > `Exalt/Rib` > `Stop` > `Hide Suffix` > `Eldra`).
/// - When `root_unfrac_undesec` is true (`Fractured=false && Desecrated=false`), if a
///   Forgemark/Bloodvial (`HIDE_35` / `HIDE_50` / `HIDE_S_35` / `ELDRA`) sits at `#0` and a
///   Desecration move (`RIB_P` / `RIB_S`) is within `0.055d` of the best EV, promote `RIB_P`/`RIB_S`
///   ahead of Forgemark/Hide because Preserved Rib keeps `Fractured: No` open for stacking
///   `Incurable Hide` (+ optional Horror re-slam) afterwards, whereas revealing Hide locks
///   `Fractured` early.
fn sort_ranked_lines_with_tie_break(ranked: &mut [RawRankedLine], root_unfrac_undesec: bool) {
    if ranked.len() <= 1 {
        return;
    }
    let tie_prio = |kind: &str| -> u8 {
        if root_unfrac_undesec {
            match kind {
                "ESSENCE_RARE" | "HORROR" => 0,
                "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" => 1,
                "HIDE_35" | "HIDE_50" | "HIDE_1" => 2,
                "EXALT_S2" | "EXALT_P2" | "EXALT_S" | "EXALT_P" => 3,
                "STOP" => 4,
                "HIDE_S_35" | "HIDE_S_50" | "HIDE_S_1" => 5,
                "ELDRA" => 6,
                _ => 7,
            }
        } else {
            match kind {
                "ESSENCE_RARE" | "HORROR" => 0,
                "HIDE_35" | "HIDE_50" | "HIDE_1" => 1,
                "EXALT_S2" | "EXALT_P2" | "EXALT_S" | "EXALT_P" | "RIB_P" | "RIB_S"
                | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" => 2,
                "STOP" => 3,
                "HIDE_S_35" | "HIDE_S_50" | "HIDE_S_1" => 4,
                "ELDRA" => 5,
                _ => 6,
            }
        }
    };

    // 1. Strictly transitive primary sort: EV descending, then tie priority ascending.
    ranked.sort_by(|a, b| {
        b.ev_d
            .partial_cmp(&a.ev_d)
            .unwrap_or(Ordering::Equal)
            .then_with(|| tie_prio(&a.kind).cmp(&tie_prio(&b.kind)))
    });

    // 2. Never break a tie in favor of gambling over STOP; if STOP is within 0.05d (~10c noise floor)
    //    of the best EV, prefer selling cleanly over risking a finished item for sub-10c variance.
    let best_ev = ranked[0].ev_d;
    if let Some(stop_idx) = ranked.iter().position(|l| l.kind == "STOP")
        && best_ev - ranked[stop_idx].ev_d <= 0.05
    {
        if stop_idx > 0 {
            ranked[..=stop_idx].rotate_right(1);
        }
        return;
    }

    // 3. Break tight top-band commutative/risk ties (within 0.025d ~ 5c of best EV).
    let mut best_idx = 0usize;
    let mut best_prio = tie_prio(&ranked[0].kind);
    for (i, line) in ranked.iter().enumerate().skip(1) {
        if best_ev - line.ev_d > 0.025 {
            break;
        }
        let p = tie_prio(&line.kind);
        if p < best_prio {
            best_prio = p;
            best_idx = i;
        }
    }
    if best_idx > 0 {
        ranked[..=best_idx].rotate_right(1);
    }

    // 3. Doom Pace optionality rule: when Fractured=false && Desecrated=false, if #0 is a
    // Forgemark/Bloodvial and RIB_P/RIB_S/ANCIENT_RIB_P/ANCIENT_RIB_S is within 0.055d of best_ev, prefer Rib first.
    if root_unfrac_undesec
        && matches!(
            ranked[0].kind.as_str(),
            "HIDE_1" | "HIDE_35" | "HIDE_50" | "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50" | "ELDRA"
        )
        && let Some(rib_idx) = ranked.iter().enumerate().skip(1).find_map(|(i, line)| {
            if matches!(
                line.kind.as_str(),
                "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S"
            ) && (best_ev - line.ev_d) <= 0.055
            {
                Some(i)
            } else {
                None
            }
        })
    {
        ranked[..=rib_idx].rotate_right(1);
    }
}

pub fn run_expectimax_with_valuator(
    root: CraftState,
    meta: ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    valuator: &dyn LeafValuator,
    depth: u8,
) -> ExpectimaxOutput {
    let t0 = std::time::Instant::now();
    let mut eng = ExpectimaxEngine {
        meta,
        pr,
        pools,
        valuator,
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

    let (cur_q30, cur_q50) = eval_terminal_net_with_valuator(&root, &meta, valuator, pr);
    let cur_val = cur_q50;

    let mut root_acts = Vec::with_capacity(28);
    legal_actions_with_pools(&root, &meta, pr, Some(pools), &mut root_acts);
    prune_dynamic_actions_with_valuator(
        &root,
        &meta,
        pr,
        pools,
        valuator,
        Some(&mut eng.eval_cache),
        true,
        &mut root_acts,
    );

    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(64);
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(root_acts.len());

    for act in root_acts {
        let lbl = action_label_with_pools(&root, &act, &meta, pr, Some(pools));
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
                    label: "Sell As-Is".into(),
                    es_proj: projected_es(&root, &meta, false),
                    ev_from_here_d: cur_val,
                    next_best: "STOP".into(),
                    next_steps: Vec::new(),
                    removed_mod: None,
                    added_mod: None,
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
        // Keep root EXALT_P2/S2 snappy without distorting EV
        if depth >= 3 && matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) && trans.len() > 24 {
            prune_states_top_k(&mut trans, 24);
        }
        let root_next_d = if matches!(
            act.kind,
            ACT_VOID_FLUX | ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX
        ) {
            // Resistance Flux is a finisher swap (never optimal before Horror/prefix crafting); evaluate 1-step net directly
            0
        } else if matches!(act.kind, ACT_TRANSMUTE | ACT_AUGMENT) {
            // Magic prep step: give Augment/Transmute fair Rare lookahead alongside direct Regal/Essence
            depth.min(3)
        } else if depth >= 4
            && !matches!(
                act.kind,
                ACT_ESSENCE_RARE
                    | ACT_HIDE_1
                    | ACT_HIDE_S_1
                    | ACT_HIDE_35
                    | ACT_HIDE_S_35
                    | ACT_ELDRA
                    | ACT_RIB_P
                    | ACT_RIB_S
                    | ACT_ANCIENT_RIB_P
                    | ACT_ANCIENT_RIB_S
            )
        {
            2
        } else {
            depth.saturating_sub(1)
        };
        let mut ev = -act.cost_d;
        let mut chaos_pvs: Vec<(f64, f64)> = if act.kind == ACT_CHAOS_1C {
            Vec::with_capacity(trans.len())
        } else {
            Vec::new()
        };
        let mut raw_outs: Vec<RawOutcomeEntry> = Vec::with_capacity(trans.len());
        let mut step2_pbuf = Vec::with_capacity(28);
        let mut step2_pbuf2 = Vec::with_capacity(28);
        let mut step2_trans = Vec::with_capacity(32);
        for &(p, ns) in &trans {
            let (sv, sa) = eng.solve(ns, root_next_d);
            ev += p * sv;
            if act.kind == ACT_CHAOS_1C {
                chaos_pvs.push((p, sv));
            }
            let nb = if sa.kind == ACT_STOP {
                "STOP".to_string()
            } else {
                action_label_with_pools(&ns, &sa, &meta, pr, Some(pools))
            };
            let mut next_steps: Vec<String> = Vec::with_capacity(2);
            if sa.kind == ACT_STOP {
                next_steps.push("Sell As-Is".to_string());
            } else {
                next_steps.push(concise_action_label(&ns, &sa, &meta, Some(pools)));
                // Look up dominant 2nd continuation step (already memoized in `eng.memo`!)
                if root_next_d >= 1 && (trans.len() <= 8 || p >= 0.03) {
                    transitions(
                        &ns,
                        &sa,
                        &meta,
                        pools,
                        &mut step2_pbuf,
                        &mut step2_pbuf2,
                        &mut step2_trans,
                    );
                    if !step2_trans.is_empty() {
                        let d2 = root_next_d.saturating_sub(1);
                        let mut step2_weights: Vec<(String, f64)> = Vec::new();
                        for &(p2, ns2) in &step2_trans {
                            let (_, sa2) = eng.solve(ns2, d2);
                            if sa2.kind != ACT_STOP {
                                let lbl2 = concise_action_label(&ns2, &sa2, &meta, Some(pools));
                                if let Some(e) = step2_weights.iter_mut().find(|(s, _)| *s == lbl2) {
                                    e.1 += p2;
                                } else {
                                    step2_weights.push((lbl2, p2));
                                }
                            }
                        }
                        step2_weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                        if let Some((top2, p2_tot)) = step2_weights.first()
                            && *p2_tot >= 0.20
                        {
                            next_steps.push(top2.clone());
                        }
                    }
                }
            }
            let (removed, added) = diff_craft_states(&root, &ns);
            raw_outs.push(RawOutcomeEntry {
                prob: p,
                es_proj: projected_es(&ns, &meta, false),
                ev_from_here_d: sv,
                next_best: nb,
                next_steps,
                removed,
                added,
            });
        }
        let outs = summarize_raw_outcomes(&act, cur_val, &meta, raw_outs);
        // D10 fix: On weak/brick clean unfractured, uncrafted, prefix-full 2S i82+ ES Boots (`proj_es < 180`),
        // 1c Chaos Spam is repeatable until hitting a keeper (misses remain equivalent brick bases) —
        // evaluate its exact discounted Bellman EV! (Never apply when high-tier ES prefixes would be lost on miss!)
        if act.kind == ACT_CHAOS_1C {
            let rflg = root.flags_union();
            let (rop, _) = root.open_ps(meta.slot_id);
            let root_es = projected_es(&root, &meta, false);
            let is_weak_clean_boot = meta.slot_id == SLOT_BOOTS
                && meta.ilvl >= 82
                && meta.sockets >= 2
                && rop == 0
                && root_es < 180
                && !meta.fractured_item
                && (rflg & (FLG_FRAC | FLG_CRAFTED)) == 0;
            if is_weak_clean_boot && !chaos_pvs.is_empty() {
                ev = chaos_spam_bellman_ev(&chaos_pvs, act.cost_d, ev);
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

    let root_unfrac_undesec = (root.flags_union() & (FLG_FRAC | FLG_DESEC | FLG_VEILED)) == 0;
    sort_ranked_lines_with_tie_break(&mut ranked, root_unfrac_undesec);
    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01;

    ExpectimaxOutput {
        engine: format!("Rust Expectimax (20-Slot) + {}", valuator.label()),
        current_value_d: cur_val,
        current_floor_q30_d: cur_q30,
        current_median_q50_d: cur_q50,
        depth,
        states_evaluated: eng.memo.len(),
        elapsed_ms,
        ranked_lines: ranked,
    }
}

pub fn run_expectimax(
    root: CraftState,
    meta: ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    depth: u8,
) -> ExpectimaxOutput {
    run_expectimax_with_valuator(root, meta, pr, pools, &GbdtValuator(bank), depth)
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
    pr: &'a SolverPrices,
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
        let v = eval_terminal_net(st, &self.meta, self.bank, self.pr);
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
        mdp_legal_actions(
            &st,
            &self.meta,
            self.pr,
            self.pools,
            self.bank,
            false,
            &mut acts,
        );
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
    pr: &SolverPrices,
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
        mdp_legal_actions(&st, &meta, pr, pools, bank, sid == 0, &mut acts);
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
            | ACT_ESSENCE_RARE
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
            let v = eval_terminal_net(&states[i], &meta, bank, pr);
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
        let lbl = action_label_with_pools(&states[0], act, &meta, pr, Some(pools));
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
                    label: "Sell As-Is".into(),
                    es_proj: projected_es(&states[0], &meta, false),
                    ev_from_here_d: cur_val,
                    next_best: "STOP".into(),
                    next_steps: Vec::new(),
                    removed_mod: None,
                    added_mod: None,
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

        let mut raw_outs: Vec<RawOutcomeEntry> = Vec::with_capacity(edges.len());
        for &(p, ns) in edges {
            let (nb_act, nb_edges) = &adj[ns][pol_idx[ns]];
            let nb = if nb_act.kind == ACT_STOP {
                "STOP".to_string()
            } else {
                action_label_with_pools(&states[ns], nb_act, &meta, pr, Some(pools))
            };
            let mut next_steps: Vec<String> = Vec::with_capacity(2);
            if nb_act.kind == ACT_STOP {
                next_steps.push("Sell As-Is".to_string());
            } else {
                next_steps.push(concise_action_label(&states[ns], nb_act, &meta, Some(pools)));
                let mut step2_weights: Vec<(String, f64)> = Vec::new();
                for &(p2, ns2) in nb_edges {
                    let nb_act2 = &adj[ns2][pol_idx[ns2]].0;
                    if nb_act2.kind != ACT_STOP {
                        let lbl2 =
                            concise_action_label(&states[ns2], nb_act2, &meta, Some(pools));
                        if let Some(e) = step2_weights.iter_mut().find(|(s, _)| *s == lbl2) {
                            e.1 += p2;
                        } else {
                            step2_weights.push((lbl2, p2));
                        }
                    }
                }
                step2_weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                if let Some((top2, p2_tot)) = step2_weights.first()
                    && *p2_tot >= 0.20
                {
                    next_steps.push(top2.clone());
                }
            }
            let (removed, added) = diff_craft_states(&states[0], &states[ns]);
            raw_outs.push(RawOutcomeEntry {
                prob: p,
                es_proj: projected_es(&states[ns], &meta, false),
                ev_from_here_d: v[ns],
                next_best: nb,
                next_steps,
                removed,
                added,
            });
        }
        let outs = summarize_raw_outcomes(act, cur_val, &meta, raw_outs);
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
    let root_unfrac_undesec =
        (states[0].flags_union() & (FLG_FRAC | FLG_DESEC | FLG_VEILED)) == 0;
    sort_ranked_lines_with_tie_break(&mut ranked, root_unfrac_undesec);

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

fn required_omen_for_action(st: &CraftState, act: &Action, meta: &ItemMeta, pools: &ModPools) -> String {
    let (p_cnt, s_cnt) = st.count_ps();
    let (max_p, max_s) = slot_max_ps(meta.slot_id);
    let (open_p, open_s) = st.open_ps(meta.slot_id);
    match act.kind {
        ACT_EXALT_P => {
            if open_s > 0 {
                "Omen of Sinistral Exaltation".into()
            } else {
                "NONE (3/3 Suffixes full)".into()
            }
        }
        ACT_EXALT_S => {
            if open_p > 0 {
                "Omen of Dextral Exaltation".into()
            } else {
                "NONE (3/3 Prefixes full)".into()
            }
        }
        ACT_EXALT_P2 => {
            if open_s > 0 {
                "Omen of Sinistral Exaltation + Omen of Greater Exaltation".into()
            } else {
                "Omen of Greater Exaltation".into()
            }
        }
        ACT_EXALT_S2 => {
            if open_p > 0 {
                "Omen of Dextral Exaltation + Omen of Greater Exaltation".into()
            } else {
                "Omen of Greater Exaltation".into()
            }
        }
        ACT_CATALYSE_P => {
            if open_s > 0 {
                "Omen of Sinistral Exaltation + Omen of Catalysing Exaltation".into()
            } else {
                "Omen of Catalysing Exaltation".into()
            }
        }
        ACT_CATALYSE_S => {
            if open_p > 0 {
                "Omen of Dextral Exaltation + Omen of Catalysing Exaltation".into()
            } else {
                "Omen of Catalysing Exaltation".into()
            }
        }
        ACT_ESSENCE_RARE => {
            let side = pools
                .caps
                .essences
                .get(act.target_idx.max(0) as usize)
                .map(|e| e.side)
                .unwrap_or(1);
            if !act.grade_perfect {
                if side == 0 && p_cnt >= max_p {
                    "NONE (3/3 Prefixes full)".into()
                } else if side == 1 && s_cnt >= max_s {
                    "NONE (3/3 Suffixes full)".into()
                } else {
                    "NONE".into()
                }
            } else if side == 0 {
                "Omen of Sinistral Crystallisation".into()
            } else {
                "Omen of Dextral Crystallisation".into()
            }
        }
        ACT_RIB_P | ACT_ANCIENT_RIB_P | ACT_GNAWED_RIB_P => {
            if open_p > 0 && open_s == 0 {
                "NONE".into()
            } else {
                "Omen of Sinistral Necromancy".into()
            }
        }
        ACT_RIB_S | ACT_ANCIENT_RIB_S | ACT_GNAWED_RIB_S => {
            if open_s > 0 && open_p == 0 {
                "NONE".into()
            } else {
                "Omen of Dextral Necromancy".into()
            }
        }
        ACT_LORD_DESEC => {
            let (lord_omen, _) = ABYSSAL_LORD_OMENS
                .get(act.target_idx.max(0) as usize)
                .copied()
                .unwrap_or(("Omen of the Sovereign", "Ulaman"));
            let side_omen = if act.grade_perfect {
                if open_s > 0 && open_p == 0 {
                    ""
                } else {
                    " + Omen of Dextral Necromancy"
                }
            } else if open_p > 0 && open_s == 0 {
                ""
            } else {
                " + Omen of Sinistral Necromancy"
            };
            format!("{lord_omen}{side_omen}")
        }
        ACT_UNVEIL_ECHO => "Omen of Abyssal Echoes".into(),
        ACT_WHITTLE_G | ACT_WHITTLE_P => "Omen of Whittling".into(),
        ACT_OMEN_LIGHT => "Omen of Light".into(),
        ACT_ERASURE_P => "Omen of Sinistral Erasure".into(),
        ACT_ERASURE_S => "Omen of Dextral Erasure".into(),
        ACT_WHITTLE_ERASURE_P => "Omen of Whittling + Omen of Sinistral Erasure".into(),
        ACT_WHITTLE_ERASURE_S => "Omen of Whittling + Omen of Dextral Erasure".into(),
        ACT_ANNUL_P => "Omen of Sinistral Annulment".into(),
        ACT_ANNUL_S => "Omen of Dextral Annulment".into(),
        _ => "NONE".into(),
    }
}

fn outcome_summary_for_action(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: &ModPools,
) -> String {
    match act.kind {
        ACT_STOP => "Sell / list item as-is (net of Q20 + Iron Rune finishing cost)".into(),
        ACT_TRANSMUTE => format!(
            "Normal -> Magic (1 mod from combined Prefix+Suffix pool, ilvl>={}, Family Retention)",
            if act.grade_perfect { 70 } else { 44 }
        ),
        ACT_ALCHEMY => "Normal/Magic -> Rare (4 random mods from Prefix/Suffix pools)".into(),
        ACT_AUGMENT => {
            let (p_cnt, _) = st.count_ps();
            let side = if p_cnt == 0 { "Prefix" } else { "Suffix" };
            format!(
                "Add 1 {side} to 1-mod Magic item (ilvl>={}, Family Retention)",
                if act.grade_perfect { 70 } else { 44 }
            )
        }
        ACT_REGAL => format!(
            "Magic -> Rare (+1 mod from combined Prefix+Suffix pool, ilvl>={}, Family Retention)",
            if act.grade_perfect { 50 } else { 35 }
        ),
        ACT_G_ESSENCE | ACT_ESSENCE_RARE => {
            if let Some(e) = pools.caps.essences.get(act.target_idx.max(0) as usize) {
                let side = if e.side == 0 { "Prefix" } else { "Suffix" };
                format!("[{side}] {}", e.mod_text)
            } else {
                "Guaranteed essence modifier".into()
            }
        }
        ACT_EXALT_P | ACT_EXALT_P2 | ACT_CATALYSE_P => {
            let cnt = if act.kind == ACT_EXALT_P2 { 2 } else { 1 };
            let min_ilvl = if act.grade_perfect { 50 } else { 35 };
            format!(
                "Roll {cnt} Prefix(es) from poe2db pool ({} buckets, ilvl>={min_ilvl})",
                pools.prefix_slice(min_ilvl).len()
            )
        }
        ACT_EXALT_S | ACT_EXALT_S2 | ACT_CATALYSE_S => {
            let cnt = if act.kind == ACT_EXALT_S2 { 2 } else { 1 };
            let min_ilvl = if act.grade_perfect { 50 } else { 35 };
            format!(
                "Roll {cnt} Suffix(es) from poe2db pool ({} buckets, ilvl>={min_ilvl})",
                pools.suffix_slice(min_ilvl).len()
            )
        }
        ACT_RIB_P | ACT_ANCIENT_RIB_P | ACT_GNAWED_RIB_P => {
            let (norm_fams, abyss_cnt) =
                pools.unveil_pool_counts(0, st.prefix_blocked_mask(), meta.ilvl);
            let tier_note = if act.kind == ACT_ANCIENT_RIB_P {
                ", ilvl>=40 Family Retention"
            } else if act.kind == ACT_GNAWED_RIB_P {
                ", ilvl<=64"
            } else {
                ""
            };
            format!(
                "Add veiled Desecrated Prefix ({norm_fams} normal families + {abyss_cnt} Abyssal -> 3 distinct choices{tier_note})"
            )
        }
        ACT_RIB_S | ACT_ANCIENT_RIB_S | ACT_GNAWED_RIB_S => {
            let (norm_fams, abyss_cnt) =
                pools.unveil_pool_counts(1, st.suffix_blocked_mask(), meta.ilvl);
            let tier_note = if act.kind == ACT_ANCIENT_RIB_S {
                ", ilvl>=40 Family Retention"
            } else if act.kind == ACT_GNAWED_RIB_S {
                ", ilvl<=64"
            } else {
                ""
            };
            format!(
                "Add veiled Desecrated Suffix ({norm_fams} normal families + {abyss_cnt} Abyssal -> 3 distinct choices{tier_note})"
            )
        }
        ACT_LORD_DESEC => {
            let (_, lord_nm) = ABYSSAL_LORD_OMENS
                .get(act.target_idx.max(0) as usize)
                .copied()
                .unwrap_or(("Omen of the Sovereign", "Ulaman"));
            let side_str = if act.grade_perfect { "Suffix" } else { "Prefix" };
            format!(
                "Force {lord_nm} Abyssal Lord Desecrated {side_str} pool (Weapons, Quivers & Jewellery ONLY)"
            )
        }
        ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO => "Unveil Desecrated modifier (pick best of 3)".into(),
        ACT_ELDRA => {
            let cnt = if meta.slot_id == SLOT_AMULET && act.grade_perfect {
                pools.caps.sevira_bloodmark_count
            } else {
                pools.caps.bloodmark_count
            };
            format!(
                "Choose target Suffix to veil with Bloodmark ({cnt} slot outcomes; stackable before 1 Reveal)"
            )
        }
        ACT_HIDE_1 | ACT_HIDE_S_1 | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_HIDE_S_50 => {
            let min_i = match act.kind {
                ACT_HIDE_1 | ACT_HIDE_S_1 => 1,
                ACT_HIDE_50 | ACT_HIDE_S_50 => 50,
                _ => 35,
            };
            format!(
                "Choose target mod to veil with Forgemark (stackable before 1 Reveal; ilvl>={min_i})"
            )
        }
        ACT_VOID_FLUX => {
            "Replace 1 random unfractured explicit Elemental Resistance with Chaos Resistance at the exact same tier".into()
        }
        ACT_BLAZING_FLUX => {
            "Replace 1 random unfractured explicit other Elemental Resistance with Fire Resistance at the exact same tier".into()
        }
        ACT_CHILLING_FLUX => {
            "Replace 1 random unfractured explicit other Elemental Resistance with Cold Resistance at the exact same tier".into()
        }
        ACT_CRACKLING_FLUX => {
            "Replace 1 random unfractured explicit other Elemental Resistance with Lightning Resistance at the exact same tier".into()
        }
        ACT_ANNUL_P => "Remove 1 random unfractured Prefix".into(),
        ACT_ANNUL_S => "Remove 1 random unfractured Suffix".into(),
        ACT_UNVEIL_FM => {
            "Reveal & lock ALL pending Forgemark/Bloodmark veils as Fractured (1 Reveal per item)"
                .into()
        }
        ACT_UPGRADE_FM => {
            "Choose target mod to upgrade +1 tier with Upgrading Forgemark (ilvl<=35 base; stackable before 1 Reveal)"
                .into()
        }
        ACT_CHAOS_1C | ACT_CHAOS_LOOP | ACT_WHITTLE_G | ACT_WHITTLE_P => {
            let min_ilvl = if act.grade_perfect || act.kind == ACT_WHITTLE_P {
                50
            } else {
                35
            };
            format!("Remove 1 mod & roll replacement (ilvl>={min_ilvl})")
        }
        ACT_ANNUL => "Remove 1 random unfractured modifier".into(),
        ACT_ERASURE_P => "Reroll 1 random Prefix".into(),
        ACT_ERASURE_S => "Reroll 1 random Suffix".into(),
        ACT_WHITTLE_ERASURE_P => "Snipe lowest-ilvl Prefix & roll replacement".into(),
        ACT_WHITTLE_ERASURE_S => "Snipe lowest-ilvl Suffix & roll replacement".into(),
        ACT_OMEN_LIGHT => "Remove 1 Desecrated modifier".into(),
        ACT_FRACTURE => format!(
            "Fracture 1 random mod (1/{} chance per mod)",
            st.len.max(1)
        ),
        _ => format!("Slot {} craft step", slot_id_to_short(meta.slot_id)),
    }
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
    let (max_p, max_s) = slot_max_ps(meta.slot_id);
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
        let name = action_label_with_pools(st, act, meta, pr, Some(pools));
        let kind = action_kind_str(act.kind).to_string();
        let omen = required_omen_for_action(st, act, meta, pools);
        let outcome_summary = outcome_summary_for_action(st, act, meta, pools);
        let step_cost_d = (act.cost_d * 1000.0).round() / 1000.0;
        let step_cost_c = (act.cost_d * cpd * 10.0).round() / 10.0;

        let ev_1step_d = if act.kind == ACT_STOP {
            sell_ev
        } else {
            transitions(st, act, meta, pools, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                sell_ev
            } else {
                let mut sum_ev = 0.0;
                for &(prob, ns) in &trans {
                    let (_, q50) = eval_terminal_net(&ns, meta, bank, pr);
                    sum_ev += prob * q50;
                }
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
            name,
            omen,
            outcome_summary,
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
        if p_cnt >= max_p {
            push_reason(
                "Prefix Exaltation",
                format!("{p_cnt}/{max_p} Prefixes full — no open Prefix slot"),
            );
        }
        if s_cnt >= max_s {
            push_reason(
                "Suffix Exaltation",
                format!("{s_cnt}/{max_s} Suffixes full — no open Suffix slot"),
            );
        }
        if has_desecrated {
            push_reason(
                "Abyssal Desecration",
                if has_veiled {
                    "Item already has an unveiled Desecrated modifier — unveil or Omen of Light first".into()
                } else {
                    "Item already has a Desecrated modifier (cap 1/1)".into()
                },
            );
        }
        let has_explicit_chaos = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            let f = mod_fam(m);
            (mod_flags(m) & FLG_CRAFTED) == 0 && (f == FAM_GOOD_CHAOS_RES || f == FAM_DESEC_S)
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
            if pools.caps.bloodmark_count == 0 {
                push_reason(
                    "Bloodvials",
                    format!("No Bloodmark pool exists for slot {}", parsed.slot_key),
                );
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
        let pr = SolverPrices::test_fixture();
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

        let pr = SolverPrices::test_fixture();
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
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();

        // P0-5: Quiver uses Jawbone; 4-mod Rare (1P+3S) allows Dextral Necromancy + Jawbone (replaces 1 Suffix)
        //       and [NO Omen] Preserved Jawbone (adds Desecrated Prefix into open P while S=3/3 full)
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
        let rib_s = acts
            .iter()
            .find(|a| a.kind == ACT_RIB_S)
            .expect("3/3 S full allows Dextral Necromancy + Jawbone even with open P");
        assert!(action_label(&q_st, rib_s, &q_meta, &pr).contains("Dextral Necromancy"));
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

        // PoE2 1.0 Invariant: unrevealed FLG_FM_VEILED is NOT fractured yet, so ACT_ANNUL & ACT_ESSENCE_RARE (Horror)
        // CAN remove/overwrite it; once unveiled (FLG_FRAC), it IS strictly immune!
        let fm_only_s = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED),
        ]);
        let boot_meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 82, sockets: 2, base_es: 83, ..ItemMeta::default() };
        let boot_pools = ModPools { caps: SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)")), ..ModPools::default() };
        legal_actions_with_pools(&fm_only_s, &boot_meta, &pr, Some(&boot_pools), &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&fm_only_s, a, &boot_meta, &pr, Some(&boot_pools))
                    .contains("Essence of Horror")),
            "Horror CAN overwrite unrevealed FLG_FM_VEILED (not fractured yet!)"
        );
        let annul_act = Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: 0.25 };
        transitions(&fm_only_s, &annul_act, &boot_meta, &boot_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 2, "Annul on 1 normal + 1 unrevealed Bloodmark must have 2 equal outcomes (50% deletes Bloodmark!)");

        let frac_only_s = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC),
        ]);
        legal_actions_with_pools(&frac_only_s, &boot_meta, &pr, Some(&boot_pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&frac_only_s, a, &boot_meta, &pr, Some(&boot_pools))
                    .contains("Essence of Horror")),
            "Horror must NOT replace unveiled FLG_FRAC!"
        );
        transitions(&frac_only_s, &annul_act, &boot_meta, &boot_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1, "Annul must NOT delete unveiled FLG_FRAC (only 1 non-fractured mod removable)");

        let wand_st = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)]);
        let wand_meta = ItemMeta { slot_id: SLOT_WAND, ilvl: 82, ..ItemMeta::default() };
        let wand_pools = ModPools { caps: SlotCapabilities::fallback(SLOT_WAND, Some("Wand")), ..ModPools::default() };
        let sorc_idx = wand_pools
            .caps
            .essences
            .iter()
            .position(|e| e.name == "Perfect Essence of Sorcery")
            .expect("Wand has Perfect Essence of Sorcery") as i8;
        let sorc = Action { kind: ACT_ESSENCE_RARE, grade_perfect: false, target_idx: sorc_idx, cost_d: 0.1 };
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
        assert_eq!(m_corr.base_es, 91, "Tasalian Focus canonical base ES from base_items_1_0.json");
        assert_eq!(m_corr.actual_es, 120.0);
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

        // Dynamic SolverPrices lookup + graceful skip when unpriced
        let prices = SolverPrices::from_iter(
            30.0,
            300.0,
            [("Omen of Whittling", 99.5), ("Sanguar Thread", 0.5)],
        );
        assert_eq!(prices.cpd, 30.0);
        assert_eq!(prices.price_chaos("Omen of Whittling"), Some(99.5));
        assert_eq!(prices.price_chaos("omen of whittling"), Some(99.5));
        assert_eq!(prices.price_chaos("Sanguar Thread"), Some(0.5));
        assert_eq!(prices.price_chaos("Essence of Horror"), None);
        assert_eq!(prices.price_chaos("Chaos Orb"), Some(1.0));
        assert_eq!(prices.live_count(), 2);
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
        eng.set_prices(SolverPrices::test_fixture());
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

        // Data-driven Catalyse boosts ONLY mods matching the selected Catalyst tag bitmask
        let cat_pools = ModPools {
            p35: vec![
                PoolEntry {
                    weight: 100.0,
                    mod_u64: pack_mod(0, FAM_GOOD_LIFE, 1, 50, 90, 0),
                    catalyst_mask: CAT_TAG_LIFE,
                    group_id: 1,
                },
                PoolEntry {
                    weight: 100.0,
                    mod_u64: pack_mod(0, FAM_GOOD_MANA, 1, 50, 120, 0),
                    catalyst_mask: CAT_TAG_MANA,
                    group_id: 2,
                },
                PoolEntry {
                    weight: 100.0,
                    mod_u64: pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
                    catalyst_mask: 0,
                    group_id: 3,
                },
            ],
            ..ModPools::default()
        };
        cat_pools.prefix_outcomes_catalysed(35, 0, CAT_TAG_LIFE, &mut pbuf);
        let p_life = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_GOOD_LIFE).unwrap().0;
        let p_mana = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_GOOD_MANA).unwrap().0;
        let p_dead = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_DEAD_P).unwrap().0;
        assert!(
            (p_life / p_dead - CATALYST_20Q_WEIGHT_MULT).abs() < 1e-6,
            "tag-matched catalyst family gets CATALYST_20Q_WEIGHT_MULT"
        );
        assert!((p_mana / p_dead - 1.0).abs() < 1e-6, "non-matching family stays 1.0x");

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

    #[test]
    fn test_wave1_dynamic_poe2db_essences_and_quarterstaff_haste_discovery() {
        let qs_json = r#"{
          "Quarterstaff": {
            "prefix": [
              {"family": "LocalPhysicalDamagePercent", "tags": ["physical", "attack"], "tiers": [
                {"ilvl": 73, "weight": 1000, "weight_known": true, "str": "(155—169)% increased Physical Damage", "name": "Merciless"}
              ]},
              {"family": "LocalAddedPhysicalDamage", "tags": ["physical", "attack"], "tiers": [
                {"ilvl": 77, "weight": 1000, "weight_known": true, "str": "Adds (33—47) to (69—84) Physical Damage", "name": "Flaring"}
              ]}
            ],
            "suffix": [
              {"family": "IncreasedAttackSpeed", "tags": ["attack", "speed"], "tiers": [
                {"ilvl": 77, "weight": 1000, "weight_known": true, "str": "(26—28)% increased Attack Speed", "name": "of Celebration"}
              ]},
              {"family": "LocalCriticalStrikeChance", "tags": ["critical", "attack"], "tiers": [
                {"ilvl": 73, "weight": 1000, "weight_known": true, "str": "(35—38)% increased Critical Hit Chance", "name": "of Incision"}
              ]}
            ],
            "essence": [
              {"gen": "prefix", "ilvl": 60, "name": "Greater Essence of Abrasion", "family": "PhysicalDamage", "str": "Adds (21—32) to (36—54) Physical Damage"},
              {"gen": "prefix", "ilvl": 60, "name": "Greater Essence of Flames", "family": "FireDamage", "str": "Adds (51—64) to (77—98) Fire Damage"},
              {"gen": "suffix", "ilvl": 60, "name": "Greater Essence of Haste", "family": "IncreasedAttackSpeed", "str": "(23—25)% increased Attack Speed"},
              {"gen": "suffix", "ilvl": 44, "name": "Greater Essence of Seeking", "family": "CriticalStrikeChanceIncrease", "str": "(37—46)% increased Critical Hit Chance"}
            ],
            "perfect_essence": [
              {"gen": "suffix", "ilvl": 72, "name": "Perfect Essence of Battle", "family": "IncreaseSocketedGemLevel", "is_alloy": false, "str": "+3 to Level of all Attack Skills"},
              {"gen": "suffix", "ilvl": 65, "name": "Sovereign Alloy", "family": "SoulCore", "is_alloy": true, "str": "(20—30)% increased effect of Socketed Augment Items"}
            ],
            "desecrated_prefix": [],
            "desecrated_suffix": [],
            "bloodmark": []
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(qs_json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Quarterstaff", 79);
        assert!(pools.caps.from_poe2db);
        // All 6 slot-legal Greater & Perfect Essences / Alloys loaded dynamically from poe2db_1_0.json
        assert_eq!(pools.caps.essences.len(), 6);
        assert!(pools.caps.essences.iter().any(|e| e.name == "Greater Essence of Haste" && e.fam == FAM_ATK_SPEED && e.val == 24));
        assert!(pools.caps.essences.iter().any(|e| e.name == "Greater Essence of Seeking" && e.fam == FAM_CRIT_CHANCE));
        assert!(pools.caps.essences.iter().any(|e| e.name == "Greater Essence of Abrasion" && e.fam == FAM_FLAT_ATK));
        assert!(pools.caps.essences.iter().any(|e| e.name == "Sovereign Alloy" && e.is_alloy));

        let pr = SolverPrices::test_fixture();
        let qs_meta = ItemMeta {
            slot_id: SLOT_QUARTERSTAFF,
            ilvl: 79,
            quality: 20,
            sockets: 2,
            ..ItemMeta::default()
        };

        // Case A: Rare i79 Quarterstaff with 3P + +4 Melee Skills + 2 dead suffixes (3/3 S full):
        // - MUST NEVER offer Greater Essence (Magic -> Rare only in PoE2 1.0!)
        // - MUST discover slot-legal `perfect_essence` / Alloy entries (e.g. Sovereign Alloy) with NO omen needed (3/3 S full)
        let qs_3s = CraftState::from_slice(&[
            pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0),
            pack_mod(0, FAM_FLAT_ATK, 1, 77, 58, 0),
            pack_mod(0, FAM_FLAT_ELE, 2, 68, 70, 0),
            pack_mod(1, FAM_MELEE_LVL, 1, 75, 4, 0),
            pack_mod(1, FAM_DEAD_S, 5, 30, 0, 0), // Mana on Kill
            pack_mod(1, FAM_DEAD_S, 6, 25, 0, 0), // Life on Kill
        ]);
        let mut acts = Vec::new();
        legal_actions_with_pools(&qs_3s, &qs_meta, &pr, Some(&pools), &mut acts);
        assert!(
            !acts.iter().any(|a| {
                a.kind == ACT_ESSENCE_RARE
                    && action_label_with_pools(&qs_3s, a, &qs_meta, &pr, Some(&pools))
                        .contains("Greater Essence")
            }),
            "PoE2 1.0 rule: Greater Essences MUST NEVER be offered on Rare items!"
        );
        let alloy_3s = acts
            .iter()
            .find(|a| {
                a.kind == ACT_ESSENCE_RARE
                    && action_label_with_pools(&qs_3s, a, &qs_meta, &pr, Some(&pools))
                        .contains("Sovereign Alloy")
            })
            .expect("3S Rare Quarterstaff must discover Sovereign Alloy from poe2db perfect_essence");
        // 3/3 S full -> no Dextral Crystallisation needed
        assert!(!alloy_3s.grade_perfect);

        // Case B: Rare i79 Quarterstaff with 3P + 1 dead suffix (open S > 0, no Melee Skills yet):
        // - MUST discover `Omen of Dextral Crystallisation + Perfect Essence of Battle` & `Sovereign Alloy`
        let qs_1s = CraftState::from_slice(&[
            pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0),
            pack_mod(0, FAM_FLAT_ATK, 1, 77, 58, 0),
            pack_mod(0, FAM_FLAT_ELE, 2, 68, 70, 0),
            pack_mod(1, FAM_DEAD_S, 5, 30, 0, 0), // Mana on Kill
        ]);
        legal_actions_with_pools(&qs_1s, &qs_meta, &pr, Some(&pools), &mut acts);
        let battle_1s = acts
            .iter()
            .find(|a| {
                a.kind == ACT_ESSENCE_RARE
                    && action_label_with_pools(&qs_1s, a, &qs_meta, &pr, Some(&pools))
                        .contains("Perfect Essence of Battle")
            })
            .expect("Open-S Rare Quarterstaff must discover Omen of Dextral Crystallisation + Perfect Essence of Battle");
        let lbl_1s = action_label_with_pools(&qs_1s, battle_1s, &qs_meta, &pr, Some(&pools));
        assert!(
            lbl_1s.contains("Omen of Dextral Crystallisation + Perfect Essence of Battle"),
            "expected Dextral Crystallisation + Perfect Essence of Battle, got: {lbl_1s}"
        );
        assert!(battle_1s.grade_perfect);

        // Case C: Magic i79 Quarterstaff -> MUST offer ALL slot-legal Greater Essences (including Haste & Seeking)
        // and MUST NEVER offer Perfect Essences / Alloys!
        let qs_magic = CraftState::from_slice(&[pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0)])
            .with_rarity(RARITY_MAGIC);
        legal_actions_with_pools(&qs_magic, &qs_meta, &pr, Some(&pools), &mut acts);
        let magic_labels: Vec<String> = acts
            .iter()
            .filter(|a| a.kind == ACT_G_ESSENCE)
            .map(|a| action_label_with_pools(&qs_magic, a, &qs_meta, &pr, Some(&pools)))
            .collect();
        assert!(
            magic_labels.iter().any(|l| l.contains("Greater Essence of Haste")),
            "Magic Quarterstaff must discover Greater Essence of Haste from poe2db: {magic_labels:?}"
        );
        assert!(
            magic_labels.iter().any(|l| l.contains("Greater Essence of Seeking")),
            "Magic Quarterstaff must discover Greater Essence of Seeking from poe2db: {magic_labels:?}"
        );
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
            "Magic Quarterstaff must NEVER offer Rare-only Perfect Essences / Alloys"
        );
    }

    #[test]
    fn test_wave1_dynamic_price_map_graceful_skip() {
        let mut acts = Vec::new();
        let st = CraftState::from_slice(&[
            pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0),
            pack_mod(1, FAM_DEAD_S, 5, 30, 0, 0),
        ]);
        let meta = ItemMeta {
            slot_id: SLOT_QUARTERSTAFF,
            ilvl: 79,
            ..ItemMeta::default()
        };
        let pools = ModPools {
            caps: SlotCapabilities::fallback(SLOT_QUARTERSTAFF, Some("Quarterstaff")),
            ..ModPools::default()
        };

        // Empty price map -> only STOP + 1c Chaos Orb (numeraire); NO invented prices for Exalt/Annul/Essence!
        let empty_pr = SolverPrices::empty(22.5, 250.0);
        legal_actions_with_pools(&st, &meta, &empty_pr, Some(&pools), &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_STOP));
        assert!(!acts.iter().any(|a| a.kind == ACT_EXALT_P || a.kind == ACT_ANNUL || a.kind == ACT_ESSENCE_RARE));

        // Add Perfect Essence of Battle WITHOUT Omen of Dextral Crystallisation -> skipped because open_s > 0 & unfrac_p > 0
        let pr_no_omen = SolverPrices::empty(22.5, 250.0).with_price("Perfect Essence of Battle", 10.10);
        legal_actions_with_pools(&st, &meta, &pr_no_omen, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE));

        // Add Omen of Dextral Crystallisation -> now Perfect Essence of Battle appears with exact live cost!
        let pr_with_omen = pr_no_omen.with_price("Omen of Dextral Crystallisation", 8.90);
        legal_actions_with_pools(&st, &meta, &pr_with_omen, Some(&pools), &mut acts);
        let battle = acts
            .iter()
            .find(|a| a.kind == ACT_ESSENCE_RARE)
            .expect("Perfect Essence of Battle enabled once both Essence and Dextral Crystallisation are priced");
        assert!((battle.cost_d - (10.10 + 8.90) / 22.5).abs() < 1e-9);
    }

    #[test]
    fn test_wave1_upgrade_fm_uses_poe2db_tier_table_not_1_18_hack() {
        let json = r#"{
          "Boots (INT)": {
            "prefix": [
              {
                "family": "IncreasedLife",
                "tags": ["life"],
                "tiers": [
                  {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
                  {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(90—109) to maximum Life", "name": "Vigorous"}
                ]
              }
            ],
            "suffix": []
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Boots (INT)", 35);
        let st = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 2, 30, 100, 0)]);
        let meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 35, ..ItemMeta::default() };
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
        let upg = acts.iter().find(|a| a.kind == ACT_UPGRADE_FM).expect("T2 life upgrades via Sanguar Thread");
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        transitions(&st, upg, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let upgraded = trans[0].1.mods[0];
        assert_eq!(mod_tier(upgraded), 1);
        // Exact midpoint of (140-159) = 150, NOT 100 * 1.18 = 118!
        assert_eq!(mod_val(upgraded), 150);
        assert_ne!(mod_flags(upgraded) & FLG_FRAC, 0);
    }

    #[test]
    fn test_plain_ctrl_c_fractured_footer_blocks_forgemarks_bloodvials_and_fracture() {
        let txt = "Item Class: Boots\n\
Rarity: Rare\n\
Doom Stride\n\
Sekhema Sandals\n\
--------\n\
Energy Shield: 220 (augmented)\n\
Item Level: 82\n\
--------\n\
35% increased Movement Speed\n\
80% increased Energy Shield\n\
+12 to Accuracy Rating\n\
+18% to Fire Resistance\n\
--------\n\
Fractured Item\n";
        let pdb = crate::poe2db::Poe2Db::empty();
        let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse plain fractured boots");
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        assert!(meta.fractured_item, "Fractured Item footer must set meta.fractured_item");
        assert_eq!(st.flags_union() & FLG_FRAC, 0, "plain Ctrl+C has no per-mod FLG_FRAC");

        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, None, &mut acts);
        for a in &acts {
            assert!(
                !matches!(
                    a.kind,
                    ACT_HIDE_35
                        | ACT_HIDE_50
                        | ACT_HIDE_S_35
                        | ACT_ELDRA
                        | ACT_UPGRADE_FM
                        | ACT_FRACTURE
                ),
                "plain Ctrl+C Fractured Item must block Forgemarks/Bloodvials/Fracture, got kind={}",
                action_kind_str(a.kind)
            );
        }

        let warnings =
            crate::parser::build_item_warnings(&parsed.slot_key, &st, &meta, 220, 220, &pr, 0);
        assert!(
            warnings.iter().any(|w| w.contains("Ctrl+Alt+C")),
            "expected Ctrl+Alt+C warning for footer-only fractured item: {warnings:?}"
        );
    }

    #[test]
    fn test_astrids_creativity_allows_two_crafted_mods_and_blocks_third() {
        let base_1_crafted = "Item Class: Boots\n\
Rarity: Rare\n\
Crafted Stride\n\
Sekhema Sandals\n\
--------\n\
Energy Shield: 220 (augmented)\n\
Sockets: S S\n\
Item Level: 82\n\
--------\n\
Can have 1 additional Crafted Modifier (rune)\n\
--------\n\
{ Prefix Modifier \"Hellion's\" (Tier: 1) }\n\
35% increased Movement Speed\n\
{ Crafted Suffix Modifier \"of Horror\" (Tier: 1) }\n\
60% increased Effect of Socketed Items\n\
{ Suffix Modifier \"of the Fox\" (Tier: 4) }\n\
+14 to Dexterity\n\
{ Suffix Modifier \"of the Newt\" (Tier: 5) }\n\
Regenerate 6 Life per second\n";
        let pdb = crate::poe2db::Poe2Db::empty();
        let p1 = crate::parser::parse_poe2_item(base_1_crafted, &pdb).expect("parse astrid 1 crafted");
        let (st1, meta1) = crate::parser::state_from_parsed(&p1);
        assert_eq!(meta1.crafted_mod_cap, 2, "Astrid's Creativity must raise crafted_mod_cap to 2");

        let mut pools = ModPools {
            caps: SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)")),
            ..ModPools::default()
        };
        pools.caps.essences.push(EssenceEntry {
            name: "Perfect Essence of Electricity".into(),
            side: 1,
            fam: FAM_GOOD_RES_T1,
            tier: 1,
            ilvl: 75,
            val: 42,
            is_greater: false,
            is_perfect: true,
            is_alloy: false,
            mod_text: "+42% to Lightning Resistance".into(),
        });
        let pr = SolverPrices::test_fixture()
            .with_price("Perfect Essence of Electricity", 12.0)
            .with_price("Omen of Dextral Crystallisation", 8.0);
        let mut acts = Vec::new();
        legal_actions_with_pools(&st1, &meta1, &pr, Some(&pools), &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
            "Astrid's Creativity with 1 crafted mod must allow a 2nd Perfect Essence"
        );

        // Now add a 2nd crafted mod -> 3rd crafted mod must be BLOCKED!
        let base_2_crafted = format!(
            "{base_1_crafted}{{ Crafted Prefix Modifier \"of Speed\" (Tier: 1) }}\n+40 to maximum Energy Shield\n"
        );
        let p2 = crate::parser::parse_poe2_item(&base_2_crafted, &pdb).expect("parse astrid 2 crafted");
        let (st2, meta2) = crate::parser::state_from_parsed(&p2);
        assert_eq!(meta2.crafted_mod_cap, 2);
        legal_actions_with_pools(&st2, &meta2, &pr, Some(&pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
            "Astrid's Creativity with 2/2 crafted mods must block a 3rd Essence"
        );
    }

    #[test]
    fn test_forgemark_and_bloodvial_exclude_desecrated_targets() {
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();

        // 1) Dead prefix and dead suffix are BOTH desecrated -> Forgemarks & Bloodvials must be blocked
        let st_desec_dead = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_DEAD_P, 5, 20, 10, FLG_DESEC),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
            pack_mod(1, FAM_DEAD_S, 5, 20, 10, FLG_DESEC),
        ]);
        let meta82 = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&st_desec_dead, &meta82, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(
                a.kind,
                ACT_ELDRA | ACT_HIDE_S_35 | ACT_HIDE_35 | ACT_HIDE_50
            )),
            "Forgemarks and Bloodvials must refuse FLG_DESEC targets"
        );

        // 2) ilvl <= 35 Upgrading Forgemark must also refuse FLG_DESEC targets
        let st_desec_upg = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 2, 30, 100, FLG_DESEC)]);
        let meta35 = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 35,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&st_desec_upg, &meta35, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
            "Upgrading Forgemark must refuse FLG_DESEC targets"
        );
    }

    #[test]
    fn test_plain_ctrl_c_sovereign_alloy_and_desec_cb_set_flags() {
        let txt = "Item Class: Boots\n\
Rarity: Rare\n\
Alloy Stride\n\
Sekhema Sandals\n\
--------\n\
Energy Shield: 200 (augmented)\n\
Item Level: 82\n\
--------\n\
35% increased Movement Speed\n\
25% increased Effect of Socketed Augments\n\
Corrupted Blood cannot be inflicted on you\n";
        let pdb = crate::poe2db::Poe2Db::empty();
        let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse plain alloy boots");
        let (st, _) = crate::parser::state_from_parsed(&parsed);
        assert_ne!(
            st.flags_union() & FLG_CRAFTED,
            0,
            "25% Sovereign Alloy (FAM_HORROR) must set FLG_CRAFTED even on plain Ctrl+C"
        );
        assert_ne!(
            st.flags_union() & FLG_DESEC,
            0,
            "Desecrated-exclusive FAM_DESEC_CB mod must set FLG_DESEC even on plain Ctrl+C"
        );
    }

    #[test]
    fn test_multi_forgemark_stacking_before_reveal_and_horror_respects_fractured_suffixes() {
        let boots_json = r#"{
          "Boots (INT)": {
            "prefix": [
              {"family": "MovementVelocity", "tiers": [
                {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}
              ]},
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"}
              ]},
              {"family": "DefencesPercent", "tiers": [
                {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
              ]},
              {"family": "ColdResistance", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar Bear"}
              ]},
              {"family": "ChaosResistance", "tiers": [
                {"ilvl": 60, "weight": 500, "weight_known": true, "str": "+(20—25)% to Chaos Resistance", "name": "of Bameth"}
              ]}
            ],
            "essence": [],
            "perfect_essence": [
              {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "EssenceOfHorror", "str": "60% increased effect of Socketed Augment Items"}
            ],
            "bloodmark": [
              {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraCBF", "str": "Cannot be Frozen"},
              {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraChill", "str": "Immune to Chill"},
              {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraDecomp", "str": "Grants Skill: Decompose"}
            ]
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(boots_json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
        let pr = SolverPrices::test_fixture();
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 82,
            sockets: 2,
            base_es: 83,
            ..ItemMeta::default()
        };

        // 1) Verify legal-moves descriptions accurately state target-chosen & stackable before 1 Reveal
        let parsed_txt = concat!(
            "Item Class: Boots\nRarity: Rare\nTest Stride\nSekhema Sandals\n--------\n",
            "Energy Shield: 200 (augmented)\nSockets: S S\nItem Level: 82\n--------\n",
            "{ Prefix Modifier \"Hellion's\" (Tier: 1) }\n35% increased Movement Speed\n",
            "{ Prefix Modifier \"Shining\" (Tier: 5) }\n+12 to Light Radius\n",
            "{ Suffix Modifier \"of the Newt\" (Tier: 5) }\n4 Life Regeneration per second\n",
            "{ Suffix Modifier \"of the Worthy\" (Tier: 5) }\n15% reduced Attribute Requirements\n",
        );
        let parsed = crate::parser::parse_poe2_item(parsed_txt, &pdb).unwrap();
        let (st_init, meta_init) = crate::parser::state_from_parsed(&parsed);
        let rep = compute_legal_moves(&parsed, &st_init, &meta_init, &pr, &pools, None);
        for kind in ["HIDE_35", "HIDE_50", "HIDE_S_35", "ELDRA"] {
            let mv = rep
                .legal_moves
                .iter()
                .find(|m| m.kind == kind)
                .unwrap_or_else(|| panic!("expected {kind} in legal_moves"));
            assert!(
                mv.outcome_summary.contains("Choose target")
                    && mv.outcome_summary.contains("stackable before 1 Reveal"),
                "{kind} outcome_summary must say Choose target & stackable before 1 Reveal, got: {}",
                mv.outcome_summary
            );
            assert!(
                !mv.outcome_summary.to_ascii_lowercase().contains("random"),
                "{kind} outcome_summary must NOT falsely claim random replacement: {}",
                mv.outcome_summary
            );
        }

        // Also check ACT_UPGRADE_FM & ACT_UNVEIL_FM outcome summaries directly
        let upg_act = Action { kind: ACT_UPGRADE_FM, grade_perfect: false, target_idx: 0, cost_d: 0.01 };
        let upg_sum = outcome_summary_for_action(&st_init, &upg_act, &meta_init, &pools);
        assert!(upg_sum.contains("Choose target") && !upg_sum.to_ascii_lowercase().contains("random"));
        let unveil_act = Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 };
        let unveil_sum = outcome_summary_for_action(&st_init, &unveil_act, &meta_init, &pools);
        assert!(unveil_sum.contains("ALL pending") && unveil_sum.contains("Fractured"));

        // 2) Chain MULTIPLE Forgemarks (2 dead suffixes + 1 dead prefix) BEFORE clicking Reveal:
        //    Step A: ACT_HIDE_S_35 on dead suffix #1 -> FLG_FM_VEILED (NOT fractured yet!)
        let st0 = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0),
            pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
            pack_mod(1, FAM_DEAD_S, 6, 15, 0, 0),
        ]);
        let mut acts = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();

        legal_actions_with_pools(&st0, &meta, &pr, Some(&pools), &mut acts);
        let hide_s1 = *acts.iter().find(|a| a.kind == ACT_HIDE_S_35).expect("1st suffix Forgemark legal");
        transitions(&st0, &hide_s1, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let st1 = trans[0].1;
        assert_ne!(st1.flags_union() & FLG_FM_VEILED, 0);
        assert_eq!(st1.flags_union() & FLG_FRAC, 0, "unrevealed Forgemark must NOT set FLG_FRAC yet");

        // Step B: With 1 pending veil, BOTH a 2nd suffix Forgemark/Bloodvial AND prefix Forgemark AND UNVEIL_FM are legal!
        legal_actions_with_pools(&st1, &meta, &pr, Some(&pools), &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_UNVEIL_FM), "Reveal must be available");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_35), "Stacking prefix Forgemark before Reveal must be legal");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_35), "Stacking 2nd suffix Forgemark before Reveal must be legal");
        let eldra2 = *acts.iter().find(|a| a.kind == ACT_ELDRA).expect("Stacking Bloodvial on 2nd dead suffix before Reveal must be legal");
        transitions(&st1, &eldra2, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let st2 = trans[0].1;
        let pending_veils = (0..(st2.len as usize))
            .filter(|&i| (mod_flags(st2.mods[i]) & FLG_FM_VEILED) != 0)
            .count();
        assert_eq!(pending_veils, 2, "Must hold 2 stacked pending Forgemark/Bloodmark veils before Reveal");
        assert_eq!(st2.flags_union() & FLG_FRAC, 0);

        // Step C: Single ACT_UNVEIL_FM reveals & fractures ALL pending veils simultaneously, blocking any further Forgemarks!
        transitions(&st2, &unveil_act, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert!(!trans.is_empty());
        let sum_p: f64 = trans.iter().map(|&(p, _)| p).sum();
        assert!((sum_p - 1.0).abs() < 1e-6, "Multi-veil Reveal probabilities must sum to 1.0, got {sum_p}");
        for &(_, ns) in &trans {
            assert_eq!(ns.flags_union() & FLG_FM_VEILED, 0, "Reveal must clear all FLG_FM_VEILED");
            let frac_cnt = (0..(ns.len as usize))
                .filter(|&i| (mod_flags(ns.mods[i]) & FLG_FRAC) != 0)
                .count();
            assert_eq!(frac_cnt, 2, "Single Reveal must fracture BOTH stacked veils simultaneously");
            legal_actions_with_pools(&ns, &meta, &pr, Some(&pools), &mut acts);
            assert!(
                !acts.iter().any(|a| matches!(
                    a.kind,
                    ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_ELDRA | ACT_UPGRADE_FM | ACT_FRACTURE
                )),
                "After single Reveal locks FLG_FRAC, NO further Forgemarks/Bloodvials/Fracture may be legal"
            );
        }

        // 3) Essence of Horror respects 2 Fractured suffixes: with 2/3 suffixes Fractured + 1 unfractured (3/3 S full),
        //    Horror needs NO Omen and 100% removes ONLY the 3rd unfractured suffix!
        let st_2frac_s = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, FLG_FRAC),
            pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
        ]);
        legal_actions_with_pools(&st_2frac_s, &meta, &pr, Some(&pools), &mut acts);
        let horror = *acts
            .iter()
            .find(|a| {
                a.kind == ACT_ESSENCE_RARE
                    && action_label_with_pools(&st_2frac_s, a, &meta, &pr, Some(&pools))
                        .contains("Essence of Horror")
            })
            .expect("Essence of Horror must be legal when 2/3 suffixes are fractured and 1/3 is unfractured");
        assert!(
            !horror.grade_perfect,
            "3/3 suffixes full -> Essence of Horror needs NO Dextral Crystallisation Omen"
        );
        transitions(&st_2frac_s, &horror, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1, "Horror must deterministically replace ONLY the 1 unfractured suffix");
        assert!((trans[0].0 - 1.0).abs() < 1e-9);
        let after_horror = trans[0].1;
        let has_eldra_frac = (0..(after_horror.len as usize)).any(|i| {
            mod_fam(after_horror.mods[i]) == FAM_ELDRA_S && (mod_flags(after_horror.mods[i]) & FLG_FRAC) != 0
        });
        let has_res_frac = (0..(after_horror.len as usize)).any(|i| {
            mod_fam(after_horror.mods[i]) == FAM_GOOD_RES_T1 && (mod_flags(after_horror.mods[i]) & FLG_FRAC) != 0
        });
        let has_horror = (0..(after_horror.len as usize)).any(|i| {
            mod_fam(after_horror.mods[i]) == FAM_HORROR && (mod_flags(after_horror.mods[i]) & FLG_CRAFTED) != 0
        });
        let has_dead_s = (0..(after_horror.len as usize)).any(|i| mod_fam(after_horror.mods[i]) == FAM_DEAD_S);
        assert!(has_eldra_frac && has_res_frac, "Both Fractured suffixes must survive Essence of Horror");
        assert!(has_horror && !has_dead_s, "Dead 3rd unfractured suffix must be replaced by Essence of Horror");
    }

    #[test]
    fn test_regal_transmute_augment_min_ilvl_family_retention_and_combined_weights() {
        // Real Boots (INT) tier breakpoints matching live PoE2 1.0 proof:
        // - Djinn's (T2 Hybrid ES+Stun) is ilvl 63 -> rollable by Perfect Regal (min_ilvl 50), NOT min_ilvl 70!
        // - Athlete's (T1 Life) is ilvl 60 -> retained by Perfect Transmute/Augment (min_ilvl 70) via Family Retention!
        // - Asymmetric Prefix vs Suffix weights (Prefix=4000, Suffix=1000 at i50; Prefix=3000, Suffix=1000 at i70)
        //   verify combined Prefix+Suffix weights (poe2-craftsim side_split=False), NOT hardcoded 0.50!
        let boots_json = r#"{
          "Boots (INT)": {
            "prefix": [
              {"family": "MovementVelocity", "tiers": [
                {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}
              ]},
              {"family": "DefencesPercentAndStunThreshold", "tiers": [
                {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield + +(95—136) to Stun Threshold", "name": "Seraphim's"},
                {"ilvl": 63, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield + +(64—94) to Stun Threshold", "name": "Djinn's"}
              ]},
              {"family": "IncreasedLife", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
                {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
              ]}
            ]
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(boots_json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
        let pr = SolverPrices::test_fixture();
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 82,
            sockets: 2,
            base_es: 83,
            ..ItemMeta::default()
        };

        // 1) Verify exact PoE2 1.0 min_ilvl labels in legal-moves outcome_summary
        let normal_txt = "Item Class: Boots\nRarity: Normal\nSekhema Sandals\n--------\nEnergy Shield: 83\nItem Level: 82\n";
        let p_norm = crate::parser::parse_poe2_item(normal_txt, &pdb).unwrap();
        let (st_norm, meta_norm) = crate::parser::state_from_parsed(&p_norm);
        let rep_norm = compute_legal_moves(&p_norm, &st_norm, &meta_norm, &pr, &pools, None);
        let gt = rep_norm.legal_moves.iter().find(|m| m.kind == "TRANSMUTE" && m.name.contains("Greater")).unwrap();
        let pt = rep_norm.legal_moves.iter().find(|m| m.kind == "TRANSMUTE" && m.name.contains("Perfect")).unwrap();
        assert!(gt.outcome_summary.contains("ilvl>=44"), "Greater Transmute must report ilvl>=44, got: {}", gt.outcome_summary);
        assert!(pt.outcome_summary.contains("ilvl>=70"), "Perfect Transmute must report ilvl>=70, got: {}", pt.outcome_summary);

        let magic_txt = concat!(
            "Item Class: Boots\nRarity: Magic\nHellion's Sekhema Sandals\n--------\n",
            "Energy Shield: 83\nItem Level: 82\n--------\n",
            "{ Prefix Modifier \"Hellion's\" (Tier: 1) }\n35% increased Movement Speed\n",
        );
        let p_mag = crate::parser::parse_poe2_item(magic_txt, &pdb).unwrap();
        let (st_mag, meta_mag) = crate::parser::state_from_parsed(&p_mag);
        let rep_mag = compute_legal_moves(&p_mag, &st_mag, &meta_mag, &pr, &pools, None);
        let ga = rep_mag.legal_moves.iter().find(|m| m.kind == "AUGMENT" && m.name.contains("Greater")).unwrap();
        let pa = rep_mag.legal_moves.iter().find(|m| m.kind == "AUGMENT" && m.name.contains("Perfect")).unwrap();
        let gr = rep_mag.legal_moves.iter().find(|m| m.kind == "REGAL" && m.name.contains("Greater")).unwrap();
        let p_reg = rep_mag.legal_moves.iter().find(|m| m.kind == "REGAL" && m.name.contains("Perfect")).unwrap();
        assert!(ga.outcome_summary.contains("ilvl>=44"), "Greater Augment must report ilvl>=44, got: {}", ga.outcome_summary);
        assert!(pa.outcome_summary.contains("ilvl>=70"), "Perfect Augment must report ilvl>=70, got: {}", pa.outcome_summary);
        assert!(gr.outcome_summary.contains("ilvl>=35"), "Greater Regal must report ilvl>=35, got: {}", gr.outcome_summary);
        assert!(p_reg.outcome_summary.contains("ilvl>=50"), "Perfect Regal must report ilvl>=50, got: {}", p_reg.outcome_summary);

        // 2) Verify Family Retention in p70: Athlete's (ilvl 60 < 70) stays in p70 while Vigorous (ilvl 30) is pruned
        let life_p70 = pools.p70.iter().find(|e| mod_fam(e.mod_u64) == FAM_GOOD_LIFE).expect("p70 must retain Athlete's via Family Retention");
        assert_eq!(mod_ilvl(life_p70.mod_u64), 60, "Retained Life tier must be T1 Athlete's (ilvl 60)");
        assert_eq!(life_p70.weight, 1000.0);

        // 3) Verify Perfect Regal (min_ilvl=50) includes Djinn's (ilvl 63) alongside Seraphim's (ilvl 74)
        //    (combined weight for FAM_HYB_STUN in p50 = 2000 vs 1000 in p70!)
        let hyb_p50 = pools.p50.iter().find(|e| mod_fam(e.mod_u64) == FAM_HYB_STUN).expect("p50 has Hybrid ES+Stun");
        let hyb_p70 = pools.p70.iter().find(|e| mod_fam(e.mod_u64) == FAM_HYB_STUN).expect("p70 has Hybrid ES+Stun");
        assert_eq!(hyb_p50.weight, 2000.0, "Perfect Regal (p50) must include BOTH Seraphim's (i74) and Djinn's (i63)");
        assert_eq!(hyb_p70.weight, 1000.0, "Perfect Transmute/Aug (p70) filters Djinn's (i63 < 70) because Seraphim's (i74 >= 70) exists");

        // 4) Verify combined Prefix+Suffix weighting on ACT_REGAL and ACT_TRANSMUTE (matching poe2-craftsim side_split=False)
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        // On Hellion's Magic Boots (MovementVelocity blocked), remaining p50 weight = 2000 (Hyb) + 1000 (Life) = 3000; s50 = 1000 -> P(prefix) = 3000/4000 = 0.75!
        let act_preg = Action { kind: ACT_REGAL, grade_perfect: true, target_idx: -1, cost_d: 0.1 };
        transitions(&st_mag, &act_preg, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        let p_added_prefix: f64 = trans
            .iter()
            .filter(|&&(_, ns)| ns.count_ps().0 == 2)
            .map(|&(p, _)| p)
            .sum();
        assert!(
            (p_added_prefix - 0.75).abs() < 1e-6,
            "Perfect Regal must use combined Prefix+Suffix weights (expected 0.75, not 0.50), got {p_added_prefix}"
        );

        // On Normal Boots, p70 weight = 1000 (MS) + 1000 (Seraphim's) + 1000 (Athlete's) = 3000; s70 = 1000 -> P(prefix) = 3000/4000 = 0.75!
        let act_ptrans = Action { kind: ACT_TRANSMUTE, grade_perfect: true, target_idx: -1, cost_d: 0.05 };
        transitions(&st_norm, &act_ptrans, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        let p_trans_prefix: f64 = trans
            .iter()
            .filter(|&&(_, ns)| ns.count_ps().0 == 1)
            .map(|&(p, _)| p)
            .sum();
        assert!(
            (p_trans_prefix - 0.75).abs() < 1e-6,
            "Perfect Transmute must use combined Prefix+Suffix weights (expected 0.75, not 0.50), got {p_trans_prefix}"
        );
        assert!(
            trans.iter().any(|&(_, ns)| ns.len == 1 && mod_fam(ns.mods[0]) == FAM_GOOD_LIFE),
            "Perfect Transmute must be able to roll Athlete's (i60) via Family Retention"
        );
    }

    #[test]
    fn test_horror_56pct_es_projection_and_featurize() {
        let pdb = crate::poe2db::Poe2Db::empty();
        // Pain Spur (Luxurious Slippers base 73 ES, 23%+71%=94% ES, 2S + Horror -> 73*(1+0.94+0.56)*1.20 = 219)
        let pain_spur = "Item Class: Boots\nRarity: Rare\nPain Spur\nLuxurious Slippers\n--------\nQuality: +20% (augmented)\nEnergy Shield: 219 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n56% increased Armour, Evasion and Energy Shield (rune)\n--------\n{ Fractured Prefix Modifier \"Boggart's\" (Tier: 4) }\n23(21-26)% increased Energy Shield\n+25(25-40) to Stun Threshold\n{ Prefix Modifier \"Dauntless\" (Tier: 3) — Energy Shield }\n71(68-79)% increased Energy Shield\n{ Prefix Modifier \"Hellion's\" (Tier: 1) — Speed }\n35% increased Movement Speed\n{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }\n+43(41-45)% to Cold Resistance\n{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }\n60% increased effect of Socketed Augment Items — Unscalable Value\n--------\nFractured Item";
        let p = crate::parser::parse_poe2_item(pain_spur, &pdb).unwrap();
        let (st, meta) = crate::parser::state_from_parsed(&p);
        assert_eq!(projected_es(&st, &meta, false), 219);
        let feat = build_feature_vec(&st, &meta);
        assert_eq!(feat[0] as i32, 219, "FeaturizeMode::Projected must use +56% (2x Greater Iron w/ Horror), not +36% or +64%");

        // Foe Slippers (Studded Sandals base 58 ES, +53 flat = 111, 100% ES, 2S):
        // w/o Horror (+36%): 111 * 2.36 * 1.20 = 314; w/ Horror (+56%): 111 * 2.56 * 1.20 = 341!
        let foe = "Item Class: Boots\nRarity: Rare\nFoe Slippers\nStudded Sandals\n--------\nEnergy Shield: 222 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n+40 to maximum Mana (rune)\n+18% to Cold Resistance (rune)\n--------\n{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }\n100(92-100)% increased Energy Shield\n{ Prefix Modifier \"Gazelle's\" (Tier: 3) — Speed }\n25% increased Movement Speed\n{ Desecrated Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }\n+53(48-60) to maximum Energy Shield\n{ Suffix Modifier \"of Recuperation\" (Tier: 1) — Life }\n20.8(18.1-23) Life Regeneration per second\n{ Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }\n+23(21-25)% to Fire Resistance\n{ Suffix Modifier \"of the Walrus\" (Tier: 4) — Elemental, Cold, Resistance }\n+26(26-30)% to Cold Resistance";
        let pf = crate::parser::parse_poe2_item(foe, &pdb).unwrap();
        let (st_f, meta_f) = crate::parser::state_from_parsed(&pf);
        assert_eq!(projected_es(&st_f, &meta_f, false), 314);
        let st_f_sidx = (0..(st_f.len as usize))
            .find(|&i| mod_side(st_f.mods[i]) == 1)
            .unwrap();
        let st_fh = st_f.with_replaced(st_f_sidx, pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED));
        assert_eq!(projected_es(&st_fh, &meta_f, false), 341);
    }

    #[test]
    fn test_poe2_1_0_full_ps_legality_matrix_and_spirit_stride_3p0s() {
        let pr = SolverPrices::test_fixture();
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 64,
            ilvl: 82,
            sockets: 2,
            quality: 0,
            ..ItemMeta::default()
        };
        // Include both a Prefix Perfect Essence (Hysteria) and a Suffix Perfect Essence (Horror)
        let mut caps = SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)"));
        caps.essences.push(EssenceEntry {
            name: "Essence of Hysteria".into(),
            side: 0,
            fam: FAM_GOOD_LIFE,
            tier: 1,
            ilvl: 65,
            val: 80,
            is_greater: false,
            is_perfect: true,
            is_alloy: false,
            mod_text: "+80 to maximum Life".into(),
        });
        let pools = ModPools {
            caps,
            ..ModPools::default()
        };
        let mut acts = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();

        // 1. 0P/0S empty Rare: no removal/essence/erasure/annul/whittle/fracture/forgemark; Exalt & Rib legal
        let st_0p0s = CraftState::from_slice(&[]);
        legal_actions_with_pools(&st_0p0s, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| matches!(
            a.kind,
            ACT_ESSENCE_RARE
                | ACT_ERASURE_P
                | ACT_ERASURE_S
                | ACT_ANNUL
                | ACT_WHITTLE_G
                | ACT_WHITTLE_P
                | ACT_FRACTURE
                | ACT_HIDE_35
                | ACT_HIDE_50
                | ACT_HIDE_S_35
                | ACT_ELDRA
                | ACT_CHAOS_1C
        )));
        assert!(acts.iter().any(|a| a.kind == ACT_EXALT_P2));
        assert!(acts.iter().any(|a| a.kind == ACT_EXALT_S2));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_P));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_S));

        // 2. 1P/0S Rare: NO Dextral removal/Crystallisation/Erasure_S; NO Fracturing Orb (<4 mods)
        let st_1p0s = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0)]);
        legal_actions_with_pools(&st_1p0s, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_ERASURE_S));
        assert!(!acts.iter().any(|a| a.kind == ACT_FRACTURE));
        for a in acts.iter().filter(|a| a.kind == ACT_ESSENCE_RARE) {
            let lbl = action_label_with_pools(&st_1p0s, a, &meta, &pr, Some(&pools));
            assert!(
                !lbl.contains("Dextral Crystallisation") && !lbl.contains("Essence of Horror"),
                "1P/0S must never emit Dextral Crystallisation or Horror suffix removal: {lbl}"
            );
        }

        // 3. Spirit Stride live case: 3P/0S (P=3/3 full, S=0/3 open)
        let st_3p0s = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 50, 0),
            pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
            pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, 0),
        ]);
        legal_actions_with_pools(&st_3p0s, &meta, &pr, Some(&pools), &mut acts);
        // Sinistral Necromancy + Preserved Rib MUST be legal on 3P/0S!
        let rib_p = *acts
            .iter()
            .find(|a| a.kind == ACT_RIB_P)
            .expect("Sinistral Necromancy + Preserved Rib MUST be legal on 3P/0S");
        let lbl_p = action_label_with_pools(&st_3p0s, &rib_p, &meta, &pr, Some(&pools));
        assert!(
            lbl_p.contains("Sinistral Necromancy") && lbl_p.contains("Preserved Rib"),
            "3P/0S ACT_RIB_P must require Sinistral Necromancy + Preserved Rib, got: {lbl_p}"
        );
        transitions(&st_3p0s, &rib_p, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 3, "3P/0S Sinistral Rib replaces 1 of 3 prefixes");
        for &(prob, ns) in &trans {
            assert!((prob - 1.0 / 3.0).abs() < 1e-9);
            assert_eq!(ns.count_ps(), (3, 0));
            assert!((0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_DESEC_VEIL_P));
        }
        // Open Suffix Rib needs NO Omen on 3P/0S
        let rib_s_3p0s = acts.iter().find(|a| a.kind == ACT_RIB_S).expect("3P/0S allows open S Rib");
        assert!(action_label_with_pools(&st_3p0s, rib_s_3p0s, &meta, &pr, Some(&pools)).contains("[NO Omen]"));
        // Prefix Exalt blocked; Suffix Exalt & Exalt2 legal; NO Dextral Crystallisation / Erasure_S; NO Fracture (<4 mods)
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_P2 | ACT_ERASURE_S | ACT_FRACTURE)));
        assert!(acts.iter().any(|a| a.kind == ACT_EXALT_S2));
        for a in acts.iter().filter(|a| a.kind == ACT_ESSENCE_RARE) {
            let lbl = action_label_with_pools(&st_3p0s, a, &meta, &pr, Some(&pools));
            assert!(
                !lbl.contains("Dextral Crystallisation") && !lbl.contains("Essence of Horror"),
                "3P/0S (S=0) must never emit Dextral Crystallisation or Horror: {lbl}"
            );
            if lbl.contains("Essence of Hysteria") {
                assert!(lbl.contains("[NO Omen"), "3/3 P full Hysteria needs NO Omen: {lbl}");
            }
        }

        // 4. Symmetric 0P/3S (P=0/3 open, S=3/3 full)
        let st_0p3s = CraftState::from_slice(&[
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
            pack_mod(1, FAM_GOOD_RES, 3, 50, 33, 0),
            pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
        ]);
        legal_actions_with_pools(&st_0p3s, &meta, &pr, Some(&pools), &mut acts);
        let rib_s = *acts
            .iter()
            .find(|a| a.kind == ACT_RIB_S)
            .expect("Dextral Necromancy + Preserved Rib MUST be legal on 0P/3S");
        let lbl_s = action_label_with_pools(&st_0p3s, &rib_s, &meta, &pr, Some(&pools));
        assert!(lbl_s.contains("Dextral Necromancy") && lbl_s.contains("Preserved Rib"));
        transitions(&st_0p3s, &rib_s, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 3, "0P/3S Dextral Rib replaces 1 of 3 suffixes");
        for &(prob, ns) in &trans {
            assert!((prob - 1.0 / 3.0).abs() < 1e-9);
            assert_eq!(ns.count_ps(), (0, 3));
            assert!((0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_DESEC_VEIL));
        }
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_S | ACT_EXALT_S2 | ACT_ERASURE_P | ACT_FRACTURE)));
        assert!(acts.iter().any(|a| a.kind == ACT_EXALT_P2));
        for a in acts.iter().filter(|a| a.kind == ACT_ESSENCE_RARE) {
            let lbl = action_label_with_pools(&st_0p3s, a, &meta, &pr, Some(&pools));
            assert!(
                !lbl.contains("Sinistral Crystallisation") && !lbl.contains("Essence of Hysteria"),
                "0P/3S (P=0) must never emit Sinistral Crystallisation or Hysteria: {lbl}"
            );
            if lbl.contains("Essence of Horror") {
                assert!(lbl.contains("[NO Omen"), "3/3 S full Horror needs NO Omen: {lbl}");
            }
        }

        // 5. 3P/2S and 2P/3S: Greater Exaltation (2x) MUST be blocked when only 1 open slot remains; Fracture IS legal (>=4 mods)
        let st_3p2s = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 50, 0),
            pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
            pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
            pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
        ]);
        legal_actions_with_pools(&st_3p2s, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_P2 | ACT_EXALT_S2)));
        assert!(acts.iter().any(|a| a.kind == ACT_EXALT_S));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_P));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_S));
        assert!(acts.iter().any(|a| a.kind == ACT_FRACTURE));

        let st_2p3s = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 50, 0),
            pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
            pack_mod(1, FAM_GOOD_RES, 3, 50, 33, 0),
            pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
        ]);
        legal_actions_with_pools(&st_2p3s, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_S | ACT_EXALT_S2 | ACT_EXALT_P2)));
        assert!(acts.iter().any(|a| a.kind == ACT_EXALT_P));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_P));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_S));
        assert!(acts.iter().any(|a| a.kind == ACT_FRACTURE));

        // 6. All-fractured prefix side (3P frac / 0S): ACT_RIB_P, Prefix Essences, Forgemarks, Bloodvials, Fracture all blocked!
        let st_3pfrac_0s = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 50, FLG_FRAC),
            pack_mod(0, FAM_PCT_ES, 1, 65, 92, FLG_FRAC),
            pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, FLG_FRAC),
        ]);
        legal_actions_with_pools(&st_3pfrac_0s, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| matches!(
            a.kind,
            ACT_RIB_P | ACT_ESSENCE_RARE | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_ELDRA | ACT_FRACTURE | ACT_UPGRADE_FM
        )));
        assert!(acts.iter().any(|a| a.kind == ACT_RIB_S), "open S still allows Desecrate Suffix");

        // 7. Crafted-cap-hit & Desecrated-hit on 3P/3S: blocks Essences and Desecration
        let st_cap_desec = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 50, FLG_DESEC),
            pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
            pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        legal_actions_with_pools(&st_cap_desec, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_RIB_P | ACT_RIB_S)));
        // Forgemark must NEVER target FLG_DESEC prefix
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50)));

        // 8. Corrupted item: ONLY STOP legal
        let mut corr_meta = meta;
        corr_meta.corrupted = true;
        legal_actions_with_pools(&st_3p0s, &corr_meta, &pr, Some(&pools), &mut acts);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].kind, ACT_STOP);
    }

    #[test]
    fn test_preserved_rib_3choice_without_replacement_boots_prefix() {
        let json = r#"{
          "Boots (INT)": {
            "prefix": [
              {"family": "IncreasedLife", "tiers": [{"ilvl": 60, "weight": 9000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"}]},
              {"family": "IncreasedMana", "tiers": [{"ilvl": 60, "weight": 9000, "weight_known": true, "str": "+(105—124) to maximum Mana", "name": "Cobalt"}]},
              {"family": "BaseLocalDefences", "tiers": [{"ilvl": 54, "weight": 7000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"}]},
              {"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 7000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]},
              {"family": "DefencesPercentAndStunThreshold", "tiers": [{"ilvl": 74, "weight": 6000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(95—136) to Stun Threshold", "name": "Seraphim's"}]},
              {"family": "MovementVelocity", "tiers": [{"ilvl": 82, "weight": 6000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}]}
            ],
            "desecrated_prefix": [],
            "desecrated_suffix": []
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 58,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        // Block MovementVelocity + Hybrid ES -> ONLY 4 families remain: Flat ES, %ES, Life, Mana!
        let st = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_HYB_STUN, 1, 74, 41, 0),
        ]);
        let blk = st.prefix_blocked_mask();
        let (norm_fams, abyss_cnt) = pools.unveil_pool_counts(0, blk, 82);
        assert_eq!(norm_fams, 4);
        assert_eq!(abyss_cnt, 0);

        let mut outs = Vec::new();
        pools.unveil_outcomes(0, blk, &meta, false, &mut outs);
        let p_es: f64 = outs
            .iter()
            .filter(|&&(_, tok)| matches!(mod_fam(tok), FAM_FLAT_ES | FAM_PCT_ES))
            .map(|&(p, _)| p)
            .sum();
        assert!(
            (p_es - 1.0).abs() < 1e-6,
            "With MS + Hybrid blocked, 3 distinct choices from 4 families MUST guarantee 100% Flat ES or %ES, got {p_es}"
        );
    }

    #[test]
    fn test_foe_slippers_dead_mod_priority_protects_25ms_and_fire_res() {
        let pdb = crate::poe2db::Poe2Db::empty();
        let pr = SolverPrices::test_fixture();
        let foe = "Item Class: Boots\nRarity: Rare\nFoe Slippers\nStudded Sandals\n--------\nEnergy Shield: 222 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }\n100(92-100)% increased Energy Shield\n{ Prefix Modifier \"Gazelle's\" (Tier: 3) — Speed }\n25% increased Movement Speed\n{ Desecrated Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }\n+53(48-60) to maximum Energy Shield\n{ Suffix Modifier \"of Recuperation\" (Tier: 1) — Life }\n20.8(18.1-23) Life Regeneration per second\n{ Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }\n+23(21-25)% to Fire Resistance\n{ Suffix Modifier \"of the Walrus\" (Tier: 4) — Elemental, Cold, Resistance }\n+26(26-30)% to Cold Resistance";
        let parsed = crate::parser::parse_poe2_item(foe, &pdb).unwrap();
        let (st, meta) = crate::parser::state_from_parsed(&parsed);

        // 1) 25% MS (T3) must be KEEP -> NO ACT_HIDE_35 / ACT_HIDE_50 offered on Prefixes!
        let mut acts = Vec::new();
        legal_actions(&st, &meta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50)),
            "25% MS + T1 100% ES + T1 Flat ES must NEVER offer prefix Incurable Hide!"
        );

        // 2) Suffix Forgemark / Eldra MUST target 20.8 Life Regen (FAM_DEAD_S), NEVER +23% Fire Res (T5)!
        let hide_s = acts
            .iter()
            .find(|a| a.kind == ACT_HIDE_S_35)
            .expect("should offer suffix Incurable Hide on Life Regen");
        let tgt_mod = st.mods[hide_s.target_idx as usize];
        assert_eq!(
            mod_fam(tgt_mod),
            FAM_DEAD_S,
            "Incurable Hide must target Life Regen (FAM_DEAD_S), never Fire Res!"
        );
    }

    #[test]
    fn test_doom_pace_tie_breaker_prefers_rib_over_hide_when_unfrac_undesec() {
        let mk = |kind: &str, ev_d: f64| RawRankedLine {
            action: kind.to_string(),
            kind: kind.to_string(),
            cost_d: 0.05,
            ev_d,
            floor_ev_d: None,
            gain_d: ev_d - 6.0,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: Vec::new(),
        };

        // Case 1: Exact tie (8.23d vs 8.23d) on Fractured=false, Desecrated=false -> RIB_S wins over HIDE_35.
        let mut lines = vec![mk("HIDE_35", 8.23), mk("RIB_S", 8.23), mk("ELDRA", 7.87)];
        sort_ranked_lines_with_tie_break(&mut lines, true);
        assert_eq!(lines[0].kind, "RIB_S");

        // Case 2: Within 0.05d (HIDE_35 = 8.25d, RIB_S = 8.21d) on unfrac+undesec -> RIB_S wins.
        let mut lines = vec![mk("HIDE_35", 8.25), mk("RIB_S", 8.21), mk("HIDE_S_35", 8.24)];
        sort_ranked_lines_with_tie_break(&mut lines, true);
        assert_eq!(lines[0].kind, "RIB_S");

        // Case 3: Gap > 0.055d (HIDE_35 = 8.30d, RIB_S = 8.20d) -> HIDE_35 keeps #1.
        let mut lines = vec![mk("HIDE_35", 8.30), mk("RIB_S", 8.20)];
        sort_ranked_lines_with_tie_break(&mut lines, true);
        assert_eq!(lines[0].kind, "HIDE_35");

        // Case 4: Already Fractured or Desecrated (root_unfrac_undesec = false) -> HIDE_35 beats RIB_S on exact tie.
        let mut lines = vec![mk("RIB_S", 8.23), mk("HIDE_35", 8.23)];
        sort_ranked_lines_with_tie_break(&mut lines, false);
        assert_eq!(lines[0].kind, "HIDE_35");
    }

    fn boots_i82_meta() -> ItemMeta {
        ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 82,
            base_es: 62,
            sockets: 2,
            ..ItemMeta::default()
        }
    }

    #[test]
    fn test_wave2_ilvl_hard_gates_and_bones() {
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();

        // 1. Normal item ilvl gates: Greater Transmute >= 44, Perfect Transmute >= 70
        let norm = CraftState::empty().with_rarity(RARITY_NORMAL);
        let mut meta = boots_i82_meta();
        meta.ilvl = 30;
        legal_actions(&norm, &meta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_TRANSMUTE),
            "ilvl 30 Normal must block Greater (44) and Perfect (70) Transmute"
        );
        assert!(acts.iter().any(|a| a.kind == ACT_ALCHEMY), "Alchemy legal at ilvl 30");

        meta.ilvl = 50;
        legal_actions(&norm, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_TRANSMUTE && !a.grade_perfect));
        assert!(!acts.iter().any(|a| a.kind == ACT_TRANSMUTE && a.grade_perfect));

        meta.ilvl = 70;
        legal_actions(&norm, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_TRANSMUTE && a.grade_perfect));

        // 2. Magic 1-mod item ilvl gates: Greater Augment >= 44, Perfect Augment >= 70,
        //    Greater Regal >= 35, Perfect Regal >= 50, Orb of Alchemy legal on Magic!
        let magic1 = CraftState::empty()
            .as_magic()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0));
        meta.ilvl = 43;
        legal_actions(&magic1, &meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_AUGMENT), "ilvl 43 blocks Greater Augment (44)");
        assert!(acts.iter().any(|a| a.kind == ACT_REGAL && !a.grade_perfect), "ilvl 43 allows Greater Regal (35)");
        assert!(!acts.iter().any(|a| a.kind == ACT_REGAL && a.grade_perfect), "ilvl 43 blocks Perfect Regal (50)");
        assert!(acts.iter().any(|a| a.kind == ACT_ALCHEMY), "Orb of Alchemy must be legal on Magic");

        meta.ilvl = 69;
        legal_actions(&magic1, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_AUGMENT && !a.grade_perfect));
        assert!(!acts.iter().any(|a| a.kind == ACT_AUGMENT && a.grade_perfect));
        assert!(acts.iter().any(|a| a.kind == ACT_REGAL && a.grade_perfect));

        // 3. Rare ilvl gates: Ancient Rib >= 40, Gnawed Rib <= 64, Hide35 >= 35, Hide50 >= 50, Scarlet Hide >= 1
        let rare = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
        meta.ilvl = 30;
        legal_actions(&rare, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_1), "Scarlet Hide legal at ilvl 30");
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_HIDE_S_50)));
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S)), "Ancient Rib blocked < 40");
        assert!(acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P), "Gnawed Rib legal <= 64");
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S)), "Greater Exalt blocked < 35");

        meta.ilvl = 64;
        legal_actions(&rare, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P), "Ancient Rib legal at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P), "Gnawed Rib legal at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_50), "Suffix Undying Hide legal at ilvl 64");

        meta.ilvl = 65;
        legal_actions(&rare, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P), "Ancient Rib legal at ilvl 65");
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_GNAWED_RIB_P | ACT_GNAWED_RIB_S)), "Gnawed Rib blocked >= 65");

        // 4. Ancient Rib unveil applies min_ilvl = 40 (Family Retention)
        let pools = ModPools {
            p0: vec![
                PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_MS, 5, 10, 10, 0), catalyst_mask: 0, group_id: 1 },
                PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_MS, 1, 82, 35, 0), catalyst_mask: 0, group_id: 1 },
                PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 6, 12, 15, 0), catalyst_mask: 0, group_id: 2 },
                PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 1, 54, 54, 0), catalyst_mask: 0, group_id: 2 },
            ],
            p40: vec![
                PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_MS, 1, 82, 35, 0), catalyst_mask: 0, group_id: 1 },
                PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 1, 54, 54, 0), catalyst_mask: 0, group_id: 2 },
            ],
            ..ModPools::default()
        };
        let mut pbuf = Vec::new();
        pools.unveil_outcomes_with_opts(0, 0, &boots_i82_meta(), false, 40, None, &mut pbuf);
        assert!(
            pbuf.iter().all(|&(_, tok)| mod_ilvl(tok) >= 40),
            "Ancient Rib unveil must only roll p40 (min_ilvl=40) tiers!"
        );

        // 5. Preserved Cranium legal on Jewels
        let jmeta = ItemMeta {
            slot_id: SLOT_JEWEL,
            ilvl: 80,
            ..boots_i82_meta()
        };
        let jst = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 1, 40, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 1, 40, 0, 0));
        legal_actions(&jst, &jmeta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_RIB_P),
            "Preserved Cranium must be legal on Jewels"
        );
    }

    #[test]
    fn test_wave2_resistance_fluxes_and_targeted_annulment() {
        let pr = SolverPrices::test_fixture();
        let pools = ModPools::default();
        let mut acts = Vec::new();

        // 1. Void Flux legal when >= 1 explicit Ele Res and 0 explicit Chaos Res (even on Amethyst Ring!)
        let mut ring_meta = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 82,
            explicit_ele_mask: (1 << 0) | (1 << 4), // Fire Res explicit & unfractured
            ..boots_i82_meta()
        };
        let st_fire = CraftState::empty()
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 50, 0))
            .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, 0));
        legal_actions(&st_fire, &ring_meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_VOID_FLUX), "Void Flux must be legal with explicit Fire Res and no explicit Chaos Res");
        assert!(!acts.iter().any(|a| a.kind == ACT_BLAZING_FLUX), "Blazing Flux blocked when Fire Res already present");
        assert!(acts.iter().any(|a| a.kind == ACT_CHILLING_FLUX), "Chilling Flux legal when Fire present & Cold absent");
        assert!(acts.iter().any(|a| a.kind == ACT_CRACKLING_FLUX), "Crackling Flux legal when Fire present & Light absent");

        // Verify Void Flux transition produces same-tier Chaos Res (T1 -> 25%)
        let vf = acts.iter().find(|a| a.kind == ACT_VOID_FLUX).copied().unwrap();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        transitions(&st_fire, &vf, &ring_meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let (_, ns) = trans[0];
        let chaos_mod = (0..ns.len as usize)
            .map(|i| ns.mods[i])
            .find(|&m| mod_fam(m) == FAM_GOOD_CHAOS_RES)
            .expect("Void Flux must produce Chaos Resistance");
        assert_eq!(mod_tier(chaos_mod), 1, "Void Flux must preserve exact tier T1");
        assert_eq!(mod_val(chaos_mod), 25, "T1 Chaos Res midpoint is 25%");

        // Adding explicit Chaos Res blocks Void Flux
        let st_with_chaos = st_fire.with_added(pack_mod(1, FAM_GOOD_CHAOS_RES, 2, 65, 21, 0));
        legal_actions(&st_with_chaos, &ring_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_VOID_FLUX), "Explicit Chaos Res must block Void Flux");

        // Crafted/Fractured Ele Res is NOT eligible for Void Flux
        ring_meta.explicit_ele_mask = 0;
        let st_crafted_res = CraftState::empty()
            .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, FLG_CRAFTED));
        legal_actions(&st_crafted_res, &ring_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_VOID_FLUX), "Crafted Ele Res must not enable Void Flux");

        // 2. Omen of Sinistral & Dextral Annulment on Rare & Magic (respecting FLG_FRAC)
        let st_ann = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, FLG_FRAC))
            .with_added(pack_mod(0, FAM_DEAD_P, 3, 40, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));
        let bmeta = boots_i82_meta();
        legal_actions(&st_ann, &bmeta, &pr, &mut acts);
        let ann_p = acts.iter().find(|a| a.kind == ACT_ANNUL_P).copied().expect("Sinistral Annulment legal");
        let ann_s = acts.iter().find(|a| a.kind == ACT_ANNUL_S).copied().expect("Dextral Annulment legal");

        transitions(&st_ann, &ann_p, &bmeta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1, "Only 1 unfractured prefix removable");
        assert!(trans[0].1.count_ps() == (1, 1), "Sinistral Annulment removes unfractured prefix only");
        assert!((0..trans[0].1.len as usize).any(|i| mod_fam(trans[0].1.mods[i]) == FAM_MS), "Fractured MS preserved");

        transitions(&st_ann, &ann_s, &bmeta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        assert!(trans[0].1.count_ps() == (2, 0), "Dextral Annulment removes suffix only");

        // Also legal on Magic
        let st_magic = CraftState::empty()
            .as_magic()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));
        legal_actions(&st_magic, &bmeta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ANNUL_P));
        assert!(acts.iter().any(|a| a.kind == ACT_ANNUL_S));
    }

    #[test]
    fn test_wave2_abyssal_lord_omens_and_bloodvials_and_core_rules() {
        let pr = SolverPrices::test_fixture();
        let pools = ModPools::default();
        let mut acts = Vec::new();
        let base_rare = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 3, 40, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));

        // 1. Abyssal Lord Omens (Sovereign / Liege / Blackblooded): strictly Weapons, Quivers & Jewellery ONLY!
        let dummy_parsed = crate::parser::parse_poe2_item(
            "Item Class: Boots\nRarity: Rare\nTest Boot\nStudded Sandals\n--------\nSockets: S S\n--------\nItem Level: 82\n--------\n+50 to maximum Mana\n+100 to Stun Threshold",
            &crate::poe2db::Poe2Db::empty(),
        )
        .unwrap();
        for &armour_slot in &[SLOT_BOOTS, SLOT_HELMET, SLOT_BODY, SLOT_GLOVES, SLOT_FOCUS, SLOT_SHIELD] {
            let meta = ItemMeta { slot_id: armour_slot, ilvl: 82, ..boots_i82_meta() };
            legal_actions(&base_rare, &meta, &pr, &mut acts);
            assert!(
                !acts.iter().any(|a| a.kind == ACT_LORD_DESEC),
                "Abyssal Lord Omens MUST be blocked on Armour/Focus/Shield slot_id={armour_slot}"
            );
            let rep = compute_legal_moves(&dummy_parsed, &base_rare, &meta, &pr, &pools, None);
            assert!(
                rep.illegal_reasons
                    .iter()
                    .any(|r| r.category.contains("Sovereign") && r.reason.contains("Weapons")),
                "compute_legal_moves must explicitly explain Abyssal Lord Omen armour exclusion for slot_id={armour_slot}"
            );
        }
        for &ok_slot in &[SLOT_RING, SLOT_AMULET, SLOT_BELT, SLOT_QUIVER, SLOT_BOW, SLOT_WAND] {
            let meta = ItemMeta { slot_id: ok_slot, ilvl: 82, ..boots_i82_meta() };
            legal_actions(&base_rare, &meta, &pr, &mut acts);
            assert!(
                acts.iter().any(|a| a.kind == ACT_LORD_DESEC),
                "Abyssal Lord Omens must be legal on Weapons/Quivers/Jewellery slot_id={ok_slot}"
            );
        }

        // 2. Bloodvial slot accuracy: Eldra Armour-only (NOT Focus/Shield/Belt); Komaki NOT Quiver/Sceptre;
        //    Amulet supports BOTH Rithva (target_idx >= 0, !grade_perfect) AND Sevira (grade_perfect = true).
        for &no_bm_slot in &[SLOT_FOCUS, SLOT_SHIELD, SLOT_QUIVER, SLOT_SCEPTRE, SLOT_JEWEL] {
            let meta = ItemMeta { slot_id: no_bm_slot, ilvl: 82, ..boots_i82_meta() };
            legal_actions(&base_rare, &meta, &pr, &mut acts);
            assert!(
                !acts.iter().any(|a| a.kind == ACT_ELDRA),
                "Bloodvials must be blocked on slot_id={no_bm_slot}"
            );
        }
        let amu_meta = ItemMeta { slot_id: SLOT_AMULET, ilvl: 82, ..boots_i82_meta() };
        legal_actions(&base_rare, &amu_meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ELDRA && !a.grade_perfect), "Amulet offers Bloodvial of Rithva");
        assert!(acts.iter().any(|a| a.kind == ACT_ELDRA && a.grade_perfect), "Amulet offers Bloodvial of Sevira");

        // Max 1 Bloodmark per item: once a Bloodmark veil is pending, no second Bloodvial allowed!
        let st_has_bm = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 3, 40, 0, 0))
            .with_added(pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED))
            .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));
        legal_actions(&st_has_bm, &amu_meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_ELDRA), "Max 1 Bloodmark per item");

        // 3. Sanguar (ACT_UPGRADE_FM) IS multi-stackable with pending FM veil (only blocked when Fractured!)
        let st_veiled_t2 = CraftState::empty()
            .with_added(pack_mod(0, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED))
            .with_added(pack_mod(0, FAM_FLAT_ES, 2, 30, 44, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 3, 25, 0, 0));
        let meta_i35 = ItemMeta { ilvl: 35, ..boots_i82_meta() };
        legal_actions(&st_veiled_t2, &meta_i35, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
            "Sanguar upgrade must be multi-stackable while FLG_FM_VEILED (before Reveal)"
        );

        // 4. Fracturing Orb requires >= 4 FRACTURABLE (non-desecrated, non-veiled) mods!
        let st_3norm_1desec = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 54, 52, 0))
            .with_added(pack_mod(0, FAM_PCT_ES, 1, 70, 95, FLG_DESEC))
            .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, 0));
        let bmeta = boots_i82_meta();
        legal_actions(&st_3norm_1desec, &bmeta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_FRACTURE),
            "3 normal + 1 desecrated = only 3 fracturable mods -> Fracturing Orb MUST be blocked!"
        );
        let st_4norm_1desec = st_3norm_1desec.with_added(pack_mod(1, FAM_GOOD_INT, 1, 74, 32, 0));
        legal_actions(&st_4norm_1desec, &bmeta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_FRACTURE),
            "4 normal + 1 desecrated = 4 fracturable mods -> Fracturing Orb LEGAL!"
        );

        // 5. Orb of Alchemy on Magic WIPES non-fractured Magic mods -> 4-mod Rare
        let magic_35ms = CraftState::empty()
            .as_magic()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0));
        let alch = Action { kind: ACT_ALCHEMY, grade_perfect: false, target_idx: -1, cost_d: 0.005 };
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        let simple_pools = ModPools {
            p0: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0), catalyst_mask: 0, group_id: 1 }],
            s0: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0), catalyst_mask: 0, group_id: 2 }],
            ..ModPools::default()
        };
        transitions(&magic_35ms, &alch, &bmeta, &simple_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert!(!trans.is_empty());
        assert!(
            trans.iter().all(|&(_, ns)| ns.is_rare() && (0..ns.len as usize).all(|i| mod_fam(ns.mods[i]) != FAM_MS)),
            "Orb of Alchemy on unfractured Magic must wipe existing Magic mods and produce fresh Rare"
        );

        // 6. Sinistral Erasure replacement can roll on opposite open side
        let st_2p1s = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
            .with_added(pack_mod(0, FAM_GOOD_MANA, 2, 50, 90, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
        let era_p = Action { kind: ACT_ERASURE_P, grade_perfect: false, target_idx: -1, cost_d: 1.0 };
        let era_pools = ModPools {
            p35: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 2, 46, 44, 0), catalyst_mask: 0, group_id: 1 }],
            s35: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(1, FAM_GOOD_INT, 2, 60, 28, 0), catalyst_mask: 0, group_id: 2 }],
            ..ModPools::default()
        };
        transitions(&st_2p1s, &era_p, &bmeta, &era_pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert!(
            trans.iter().any(|&(_, ns)| ns.count_ps() == (1, 2)),
            "Sinistral Erasure removes a Prefix and can roll replacement onto open Suffix side!"
        );

        // 7. CATALYST_20Q_WEIGHT_MULT == 5.0 and zero removed omens in labels
        assert!((CATALYST_20Q_WEIGHT_MULT - 5.0).abs() < 1e-9);
        let _ = pools;
        let removed_names = [
            "Greater Annulment",
            "Sinistral Alchemy",
            "Dextral Alchemy",
            "Coronation",
            "Homogenising",
            "Omen of Corruption",
            "Recombinator",
        ];
        legal_actions(&st_4norm_1desec, &bmeta, &pr, &mut acts);
        for a in &acts {
            let lbl = action_label(&st_4norm_1desec, a, &bmeta, &pr);
            for bad in &removed_names {
                assert!(!lbl.contains(bad), "Removed PoE2 omen/mechanic leaked into action label: {lbl}");
            }
        }
    }

    #[test]
    fn test_wave2_d6_d10_d11b_d13_depth_parity_and_chaos_floor() {
        let pr = SolverPrices::test_fixture();
        let bmeta = boots_i82_meta();
        let mut acts = Vec::new();

        // D6: Unfractured 25% MS low-ES (<250) boots MUST allow ACT_CHAOS_1C; >=250 ES blocks it
        let low_es_25ms = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 3, 46, 25, 0))
            .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
            .with_added(pack_mod(0, FAM_GOOD_MANA, 3, 40, 80, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
        assert!(projected_es(&low_es_25ms, &bmeta, false) < 250);
        legal_actions(&low_es_25ms, &bmeta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
            "D6: 25% MS low-ES (<250) unfractured boots must allow 1c Chaos"
        );

        let hi_es_25ms = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 3, 46, 25, 0))
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 54, 55, 0))
            .with_added(pack_mod(0, FAM_PCT_ES, 1, 70, 98, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
        assert!(projected_es(&hi_es_25ms, &bmeta, false) >= 250);
        legal_actions(&hi_es_25ms, &bmeta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
            "D6: 25% MS high-ES (>=250) boots must block 1c Chaos"
        );

        // D10: Repeatable Bellman EV beats single-step EV when rare jackpot exists on cheap Chaos spam
        let outcomes = vec![(0.05, 20.0), (0.95, 0.30)];
        let single_ev = 0.05 * 20.0 + 0.95 * 0.30 - 0.005;
        let bellman = chaos_spam_bellman_ev(&outcomes, 0.005, single_ev);
        assert!(
            bellman > single_ev + 5.0,
            "D10: Bellman 1c Chaos continuation ({bellman:.2}d) must exceed 1-step EV ({single_ev:.2}d)"
        );

        // D11b/D13: Shared recommended_search_depth bumps 3 -> 4 on clean unfrac/undesec 3P/3S & 3P/2S,
        //           and stays at 3 once fractured/desecrated/veiled!
        let clean_3p3s = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
            .with_added(pack_mod(0, FAM_PCT_ES, 5, 30, 54, 0))
            .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
            .with_added(pack_mod(1, FAM_GOOD_INT, 1, 74, 33, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0))
            .with_added(pack_mod(1, FAM_GOOD_RES, 3, 50, 32, 0));
        assert_eq!(recommended_search_depth(&clean_3p3s, &bmeta, DEFAULT_SOLVE_DEPTH), 4);

        let frac_3p3s = clean_3p3s.with_replaced(0, clean_3p3s.mods[0] | (FLG_FRAC as u64));
        assert_eq!(recommended_search_depth(&frac_3p3s, &bmeta, DEFAULT_SOLVE_DEPTH), 3);

        let desec_3p3s = clean_3p3s.with_replaced(1, clean_3p3s.mods[1] | (FLG_DESEC as u64));
        assert_eq!(recommended_search_depth(&desec_3p3s, &bmeta, DEFAULT_SOLVE_DEPTH), 3);
    }

    #[test]
    fn test_blood_anthem_stacks_second_incurable_hide_onto_t5_lightning_res() {
        let pdb = crate::poe2db::Poe2Db::empty();
        let pr = SolverPrices::test_fixture();
        let blood_anthem = concat!(
            "Item Class: Foci\n",
            "Rarity: Rare\n",
            "Blood Anthem\n",
            "Sacred Focus\n",
            "--------\n",
            "Quality: +20% (augmented)\n",
            "Energy Shield: 392 (augmented)\n",
            "--------\n",
            "Sockets: S \n",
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
        let parsed = crate::parser::parse_poe2_item(blood_anthem, &pdb).unwrap();
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);

        // Step 1 (Priority 0): 1st Incurable Hide MUST target dead suffix `30% reduced Attribute Requirements`
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
        let hide1 = *acts
            .iter()
            .find(|a| a.kind == ACT_HIDE_S_35)
            .expect("1st suffix Incurable Hide must be legal");
        assert_eq!(
            mod_fam(st.mods[hide1.target_idx as usize]),
            FAM_DEAD_S,
            "Priority 0: 1st Incurable Hide must target dead Attr Req, NEVER T5 Light Res!"
        );

        // Apply 1st Incurable Hide -> 1 pending Forgemark veil, NO dead suffix left
        let mut pb1 = Vec::new();
        let mut pb2 = Vec::new();
        let mut tr = Vec::new();
        transitions(&st, &hide1, &meta, &pools, &mut pb1, &mut pb2, &mut tr);
        assert_eq!(tr.len(), 1);
        let st1 = tr[0].1;

        // Step 2 (Priority 1 fallback): with NO dead suffix left, 2nd Incurable Hide MUST be legal
        // targeting weak T5 `+23% Lightning Res`, while T1 `24% ES Recharge` remains untouched!
        legal_actions_with_pools(&st1, &meta, &pr, Some(&pools), &mut acts);
        let hide2 = *acts
            .iter()
            .find(|a| a.kind == ACT_HIDE_S_35)
            .expect("2nd stacked suffix Incurable Hide onto T5 Light Res must be legal before Reveal");
        let tgt2 = st1.mods[hide2.target_idx as usize];
        assert_eq!(
            mod_fam(tgt2),
            FAM_GOOD_RES,
            "Priority 1 fallback: 2nd Incurable Hide must target T5 +23% Lightning Res"
        );
        assert!(mod_tier(tgt2) >= 4, "2nd Hide target must be weak T4/T5+");

        // Apply 2nd Incurable Hide -> 2 pending veils; T1 ES Recharge MUST NOT be offered for a 3rd Hide!
        transitions(&st1, &hide2, &meta, &pools, &mut pb1, &mut pb2, &mut tr);
        assert_eq!(tr.len(), 1);
        let st2 = tr[0].1;
        legal_actions_with_pools(&st2, &meta, &pr, Some(&pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_HIDE_S_35),
            "T1 24% ES Recharge must NEVER be eligible for a 3rd Incurable Hide"
        );
        let unveil = *acts
            .iter()
            .find(|a| a.kind == ACT_UNVEIL_FM)
            .expect("ACT_UNVEIL_FM must be legal with 2 stacked Forgemark veils");
        transitions(&st2, &unveil, &meta, &pools, &mut pb1, &mut pb2, &mut tr);
        assert!(!tr.is_empty(), "Revealing 2 stacked Forgemark veils must produce outcomes");
        for &(_, post_st) in &tr {
            let frac_s = (0..(post_st.len as usize))
                .filter(|&i| {
                    mod_side(post_st.mods[i]) == 1 && (mod_flags(post_st.mods[i]) & FLG_FRAC) != 0
                })
                .count();
            assert_eq!(
                frac_s, 2,
                "Revealing 2 stacked Forgemark veils must lock BOTH suffixes as Fractured"
            );
        }
    }

    #[test]
    fn sorrow_jack_hybrid_es_exact_and_whittling_erasure_stack() {
        let mini_db = r#"{
          "Body Armour (INT)": {
            "prefix": [
              {"family": "BaseLocalDefences", "tiers": [
                {"name": "Resplendent", "ilvl": 79, "weight": 1000, "str": "+(91-96) to maximum Energy Shield"},
                {"name": "Incandescent", "ilvl": 70, "weight": 1000, "str": "+(77-90) to maximum Energy Shield"}
              ]},
              {"family": "DefencesPercent", "tiers": [
                {"name": "Unfaltering", "ilvl": 75, "weight": 1000, "str": "(101-110)% increased Energy Shield"},
                {"name": "Unassailable", "ilvl": 65, "weight": 1000, "str": "(92-100)% increased Energy Shield"},
                {"name": "Indomitable", "ilvl": 60, "weight": 1000, "str": "(80-91)% increased Energy Shield"},
                {"name": "Dauntless", "ilvl": 54, "weight": 1000, "str": "(68-79)% increased Energy Shield"}
              ]},
              {"family": "BaseLocalDefencesAndDefencePercent", "tiers": [
                {"name": "Divine", "ilvl": 78, "weight": 1000, "str": "+(26-30) to maximum Energy Shield + (39-42)% increased Energy Shield"},
                {"name": "Archon's", "ilvl": 60, "weight": 1000, "str": "+(21-25) to maximum Energy Shield + (33-38)% increased Energy Shield"}
              ]},
              {"family": "BaseSpirit", "tiers": [
                {"name": "Queen's", "ilvl": 78, "weight": 100, "str": "+(58-61) to Spirit"},
                {"name": "Countess'", "ilvl": 54, "weight": 500, "str": "+(47-50) to Spirit"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [
                {"name": "of Magma", "ilvl": 71, "weight": 1000, "str": "+(36-40)% to Fire Resistance"}
              ]},
              {"family": "ColdResistance", "tiers": [
                {"name": "of the Polar Bear", "ilvl": 60, "weight": 1000, "str": "+(31-35)% to Cold Resistance"}
              ]},
              {"family": "LightningResistance", "tiers": [
                {"name": "of the Lightning", "ilvl": 71, "weight": 1000, "str": "+(36-40)% to Lightning Resistance"}
              ]},
              {"family": "StunThreshold", "tiers": [
                {"name": "of Obsidian Skin", "ilvl": 72, "weight": 800, "str": "+(254-304) to Stun Threshold"}
              ]},
              {"family": "ReducedAilmentDuration", "tiers": [
                {"name": "of the Panacea", "ilvl": 64, "weight": 500, "str": "(55-51)% reduced Poison Duration on you"}
              ]},
              {"family": "LifeRegeneration", "tiers": [
                {"name": "of the Troll", "ilvl": 35, "weight": 1000, "str": "(9.1-13) Life Regeneration per second"}
              ]},
              {"family": "EnergyShieldRegeneration", "tiers": [
                {"name": "of Ardour", "ilvl": 66, "weight": 1000, "str": "(20-23)% increased Energy Shield Recharge Rate"}
              ]}
            ]
          }
        }"#;
        let db = crate::poe2db::Poe2Db::load_from_str(mini_db).expect("mini poe2db parses cleanly");
        let pr = SolverPrices::test_fixture();

        // 1. Sorrow Jack START (3S Q+28% Vile Robe, 60% runes already in, Frac Archon's +22/38%,
        //    Exp P1 +94 Flat, Desec P4 Dauntless 79% ES ilvl 54, Craft S3 Cold Res ilvl 60):
        //    - Projected ES must preserve Q+28%, 60% runes, AND BOTH +22 flat & 38% ES -> EXACT 1018 ES!
        //    - Omen of Whittling MUST be legal targeting Desecrated P4 79% ES (ilvl 54)!
        //    - Masterwork Rune Arbitrage warning MUST NOT fire since 60% Perfect Iron runes are already socketed!
        let sorrow_txt = "\
Item Class: Body Armours
Rarity: Rare
Sorrow Jack
Vile Robe
--------
Quality: +28% (augmented)
Energy Shield: 1018 (augmented)
--------
Requires: Level 65, 121 Int
--------
Sockets: S S S
--------
Item Level: 80
--------
60% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Archon's\" (Tier: 2) — Energy Shield }
+22(21-25) to maximum Energy Shield
38(33-38)% increased Energy Shield
{ Prefix Modifier \"Resplendent\" (Tier: 1) — Energy Shield }
+94(91-96) to maximum Energy Shield
{ Desecrated Prefix Modifier \"Dauntless\" (Tier: 4) — Energy Shield }
79(68-79)% increased Energy Shield
{ Fractured Suffix Modifier \"of the Troll\" (Tier: 6) — Life }
12(9.1-13) Life Regeneration per second
{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Elemental, Lightning, Resistance }
+36(36-40)% to Lightning Resistance
{ Crafted Suffix Modifier \"of the Polar Bear\" (Tier: 3) — Elemental, Cold, Resistance }
+32(31-35)% to Cold Resistance
--------
Fractured Item";
        let parsed = crate::parser::parse_poe2_item(sorrow_txt, &db).unwrap();
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        assert_eq!(
            projected_es(&st, &meta, false),
            1018,
            "Sorrow Jack projected ES must match observed 1018 ES (keeping Q28, 60% runes, AND Archon's 38% ES!)"
        );
        let (pools, _) = db.build_mod_pools("Body Armour (INT)", 80);
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_WHITTLE_G),
            "Omen of Whittling must be offered to upgrade Desecrated P4 79% ES (ilvl 54) on Sorrow Jack!"
        );
        let warns = crate::parser::build_item_warnings("Body Armour (INT)", &st, &meta, 1018, 1018, &pr, 0);
        assert!(
            !warns.iter().any(|w| w.contains("MASTERWORK RUNE ARBITRAGE")),
            "Masterwork warning must not fire when 3x Perfect Iron (60%) runes are already socketed!"
        );

        // 2. Apocalypse Wrap pre-Whittling+Dextral-Erasure:
        //    Prefix Countess' Spirit (i54) is LOWER ilvl than ALL 3 Suffixes (Poison i64, Fire i71, Stun i72)!
        //    Stacked `ACT_WHITTLE_ERASURE_S` (Whittling + Dextral Erasure + Perfect Chaos) MUST be legal
        //    and MUST remove ONLY Poison Duration (i64) while 100% preserving Spirit (i54) and Fire Res (i71)!
        let apoc_txt = "\
Item Class: Body Armours
Rarity: Rare
Apocalypse Wrap
Vile Robe
--------
Quality: +26% (augmented)
Energy Shield: 881 (augmented)
--------
Requires: Level 65, 121 Int
--------
Sockets: S S S
--------
Item Level: 80
--------
60% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Resplendent\" (Tier: 1) — Energy Shield }
+91(91-96) to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
107(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Countess'\" (Tier: 4) }
+47(47-50) to Spirit
{ Suffix Modifier \"of Obsidian Skin\" (Tier: 1) }
+278(254-304) to Stun Threshold
{ Suffix Modifier \"of the Panacea\" (Tier: 2) — Chaos, Ailment }
53(55-51)% reduced Poison Duration on you
{ Suffix Modifier \"of Magma\" (Tier: 2) — Elemental, Fire, Resistance }
+37(36-40)% to Fire Resistance
--------
Fractured Item";
        let ap_parsed = crate::parser::parse_poe2_item(apoc_txt, &db).unwrap();
        let (ap_st, ap_meta) = crate::parser::state_from_parsed(&ap_parsed);
        assert_eq!(projected_es(&ap_st, &ap_meta, false), 881);
        legal_actions_with_pools(&ap_st, &ap_meta, &pr, Some(&pools), &mut acts);
        let we_s = *acts
            .iter()
            .find(|a| a.kind == ACT_WHITTLE_ERASURE_S && a.grade_perfect)
            .expect("Stacked Whittling + Dextral Erasure + Perfect Chaos must be legal when Spirit (i54) < Poison (i64)!");
        let mut pb1 = Vec::new();
        let mut pb2 = Vec::new();
        let mut tr = Vec::new();
        transitions(&ap_st, &we_s, &ap_meta, &pools, &mut pb1, &mut pb2, &mut tr);
        assert!(!tr.is_empty(), "Whittling + Dextral Erasure must emit suffix replacement outcomes");
        for &(_, post) in &tr {
            let has_spirit = (0..(post.len as usize)).any(|i| mod_fam(post.mods[i]) == FAM_GOOD_SPIRIT);
            let has_fire = (0..(post.len as usize))
                .any(|i| matches!(mod_fam(post.mods[i]), FAM_GOOD_RES | FAM_GOOD_RES_T1));
            assert!(has_spirit, "Whittling + Dextral Erasure must 100% preserve +47 Spirit (i54) Prefix!");
            assert!(has_fire, "Whittling + Dextral Erasure must 100% preserve +37% Fire Res (i71) Suffix!");
        }
    }
}
