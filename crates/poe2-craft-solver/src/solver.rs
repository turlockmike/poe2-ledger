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
    /// Zero-allocation stack path for ASCII currency names `<= 96` bytes.
    #[inline]
    pub fn price_chaos(&self, name: &str) -> Option<f64> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() <= 96 && bytes.is_ascii() {
            let mut buf = [0u8; 96];
            for (dst, &b) in buf.iter_mut().zip(bytes.iter()) {
                *dst = b.to_ascii_lowercase();
            }
            let key = std::str::from_utf8(&buf[..bytes.len()]).ok()?;
            if let Some(&v) = self.prices_chaos.get(key)
                && v.is_finite()
                && v > 0.0
            {
                return Some(v);
            }
            if key == "chaos orb" {
                return Some(1.0);
            }
            return None;
        }
        let key = normalize_price_key(trimmed);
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
                ("Perfect Essence of the Body", 1.20),
                ("Perfect Essence of Ruin", 1.40),
                ("Perfect Essence of Command", 0.80),
                ("Perfect Essence of Haste", 1.50),
                ("Perfect Essence of Seeking", 1.10),
                ("Perfect Essence of Enhancement", 1.30),
                ("Perfect Essence of Alacrity", 1.00),
                ("Perfect Essence of Abrasion", 1.60),
                ("Perfect Essence of Opulence", 2.10),
                ("Sovereign Alloy", 3.90),
                ("Expansive Alloy", 1.10),
                ("Prismatic Alloy", 1.20),
                ("Adaptive Alloy", 1.40),
                ("Protective Alloy", 1.30),
                ("Runic Alloy", 1.00),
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
                ("Necrotic Catalyst", 0.77),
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
                ("Astrid's Creativity", 45.0),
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
        let is_axe_or_flail = matches!(
            slot_key,
            Some("One-Hand Axe" | "Two-Hand Axe" | "Flail" | "Trap")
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
                65,
                vec![
                    (3.0 / 8.0, pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)),
                    (1.0 / 8.0, pack_mod(1, FAM_CHARM_SLOTS, 1, 65, 1, FLG_FRAC)),
                    (4.0 / 8.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)),
                ],
            )
        } else if matches!(slot_id, SLOT_SCEPTRE | SLOT_QUIVER | SLOT_JEWEL)
            || is_claw
            || is_axe_or_flail
        {
            (0, 0, Vec::new())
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
        self.unveil_outcomes_with_scorer(
            side,
            blocked_mask,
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
            base.prefix_blocked_mask()
        } else {
            base.suffix_blocked_mask()
        };
        self.unveil_outcomes_with_scorer(
            side,
            blk,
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
            let fam = mod_fam(e.mod_u64);
            if mod_ilvl(e.mod_u64) <= meta.ilvl
                && (fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0)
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
                if fam == dead_fam || (blocked_mask & (1u64 << fam)) == 0 {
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

        // Exact 2-draw distribution over `D_3` sorted by descending valuator score (tie-broken by
        // desirability): guaranteed to first-order stochastically dominate `D_3` across ALL pool sizes `M`!
        let mut ranked_d3: Vec<(f64, u64, i64, u32)> = d3
            .into_iter()
            .map(|(p, tok)| {
                let (qv, tie) = score_cached(tok);
                (p, tok, qv, tie)
            })
            .collect();
        ranked_d3.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.1.cmp(&b.1))
        });
        let sum_p: f64 = ranked_d3.iter().map(|x| x.0).sum();
        let inv = if sum_p > 0.0 { 1.0 / sum_p } else { 1.0 };
        let mut c_prev = 0.0f64;
        for &(p_raw, tok, _, _) in &ranked_d3 {
            let p1 = p_raw * inv;
            let c_curr = (c_prev + p1).min(1.0);
            let p_echo = (1.0 - c_prev).powi(2) - (1.0 - c_curr).powi(2);
            if p_echo > 1e-9 {
                out.push((p_echo, tok));
            }
            c_prev = c_curr;
        }
        out.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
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
/// Stacked 2x Forgemark on 2 distinct non-fractured, non-desecrated Prefixes before Single Reveal
/// (`grade_perfect`: false=Greater i35+ `Sanguine Iron`/`Incurable Hide`/`Auric Gold`, true=Perfect i50+ `Sovereign Iron`/`Undying Hide`/`Eternal Gold`;
/// `target_idx`: `(idx1 << 3) | idx2`). Cost = `2x` orb price, reveals & fractures both simultaneously at 0% risk to kept mods.
pub const ACT_HIDE_2X_P: u8 = 51;
/// Stacked 2x Forgemark on 2 distinct non-fractured, non-desecrated Suffixes before Single Reveal.
pub const ACT_HIDE_2X_S: u8 = 52;
/// Closed-form Double-Fracture Essence-Desecration Cycle ("Free Omen of Light" Loop) on a full
/// Prefix side with `max_p - 1` fractured Prefixes (`target_idx`: index of the lone unfractured Prefix).
pub const ACT_ESSENCE_DESEC_CYCLE_P: u8 = 53;
/// Closed-form Double-Fracture Essence-Desecration Cycle ("Free Omen of Light" Loop) on a full
/// Suffix side with `max_s - 1` fractured Suffixes (`target_idx`: index of the lone unfractured Suffix).
pub const ACT_ESSENCE_DESEC_CYCLE_S: u8 = 54;
/// Cross-side Crystallisation: removes 1 random unfractured Prefix (`Omen of Sinistral Crystallisation`
/// when unfractured Suffixes > 0, else 0-Omen) and adds a Suffix Perfect Essence / Alloy into an open Suffix.
pub const ACT_ESSENCE_RARE_CROSS_P: u8 = 55;
/// Cross-side Crystallisation: removes 1 random unfractured Suffix (`Omen of Dextral Crystallisation`
/// when unfractured Prefixes > 0, else 0-Omen) and adds a Prefix Perfect Essence / Alloy into an open Prefix.
pub const ACT_ESSENCE_RARE_CROSS_S: u8 = 56;
/// Socket `Astrid's Creativity` permanently into 1 rune socket (consumes 1 Iron Rune slot, raises
/// effective Crafted/Essence/Alloy cap from `1 -> 2`).
pub const ACT_SOCKET_ASTRID: u8 = 57;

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
        let (max_p, max_s) = meta.max_ps();
        let flg = st.flags_union();
        if ((p_cnt == max_p && s_cnt >= max_s.saturating_sub(1))
            || (s_cnt == max_s && p_cnt >= max_p.saturating_sub(1)))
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
        ACT_HIDE_2X_P => "HIDE_2X_P",
        ACT_HIDE_2X_S => "HIDE_2X_S",
        ACT_ESSENCE_DESEC_CYCLE_P => "ESSENCE_DESEC_CYCLE_P",
        ACT_ESSENCE_DESEC_CYCLE_S => "ESSENCE_DESEC_CYCLE_S",
        ACT_ESSENCE_RARE_CROSS_P => "ESSENCE_RARE_CROSS_P",
        ACT_ESSENCE_RARE_CROSS_S => "ESSENCE_RARE_CROSS_S",
        ACT_SOCKET_ASTRID => "SOCKET_ASTRID",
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

pub(crate) fn resolve_caps<'a>(meta: &ItemMeta, pools: Option<&'a ModPools>) -> std::borrow::Cow<'a, SlotCapabilities> {
    if let Some(p) = pools
        && p.caps.initialized
    {
        return std::borrow::Cow::Borrowed(&p.caps);
    }
    std::borrow::Cow::Owned(SlotCapabilities::fallback(
        meta.slot_id,
        meta.canonical_slot_key(),
    ))
}

/// Compact human-friendly Essence/Alloy name for HUD & concise labels
/// (e.g. `"Perfect Essence of the Body"` -> `"Perf. Body"`, `"Sovereign Alloy"` -> `"Sovereign Alloy"`).
pub fn abbreviate_cycle_essence(name: &str) -> String {
    let trimmed = name.trim();
    if let Some(rest) = trimmed.strip_prefix("Perfect Essence of the ") {
        format!("Perf. {rest}")
    } else if let Some(rest) = trimmed.strip_prefix("Perfect Essence of ") {
        format!("Perf. {rest}")
    } else if let Some(rest) = trimmed.strip_prefix("Essence of the ") {
        rest.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("Essence of ") {
        rest.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("The ") {
        rest.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Optimal closed-form Pandora's Box solution for the Double-Fracture Essence-Desecration Cycle
/// ("Free Omen of Light" Loop) on a full target side with `max_side - 1` fractured mods.
#[derive(Clone, Debug)]
struct EssenceDesecCyclePlan {
    side: u8,
    lone_idx: usize,
    essence_name: String,
    bone_name: &'static str,
    lord_idx: Option<usize>,
    first_step_needs_essence: bool,
    first_cycle_cost_d: f64,
    v_loop_d: f64,
    #[allow(dead_code)]
    optimal_ev_d: f64,
    p_hit: f64,
    miss_prob: f64,
    expected_cycles: f64,
    expected_total_spend_d: f64,
    std_spend_d: f64,
    ce_ev_d: f64,
    /// Optimal Keep-List outcomes sorted descending by `V_i`: `(prob, mod_tok, v_i, es_proj)`.
    keep_outcomes: Vec<(f64, u64, f64, i32)>,
}

fn format_essence_desec_cycle_label(plan: &EssenceDesecCyclePlan, cpd: f64) -> String {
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

fn build_essence_desec_cycle_outcomes(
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
fn compute_unveil_pick_targets(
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

struct RawOutcomeEntry {
    prob: f64,
    es_proj: i32,
    ev_from_here_d: f64,
    next_best: String,
    next_steps: Vec<String>,
    removed: Vec<u64>,
    added: Vec<u64>,
}

#[inline]
fn add_weighted_key<K: PartialEq>(weights: &mut Vec<(K, f64)>, key: K, w: f64) {
    if let Some(entry) = weights.iter_mut().find(|(k, _)| *k == key) {
        entry.1 += w;
    } else {
        weights.push((key, w));
    }
}

/// Extract exact packed `CraftState::mods` target token(s) for targeted actions so visual
/// slot highlighting always matches the exact target(s) evaluated by Expectimax / MDP.
fn action_target_mods(st: &CraftState, act: &Action, meta: &ItemMeta) -> Vec<u64> {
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
fn dedup_stacked_forgemark_pairs(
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
fn stop_ranked_line(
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
    crate::orbs::generate_legal_actions(st, meta, pr, pools, out);
}

/// Dynamically prune high-branching data-driven action families (`ACT_ESSENCE_RARE`, `ACT_G_ESSENCE`,
/// `ACT_CATALYSE_P`, `ACT_CATALYSE_S`) using live 1-step ΔEV from the active [`LeafValuator`]
/// so all slot-legal `poe2db_1_0.json` Essences/Alloys and Catalysts compete on merit.
///
/// Uses a 1-pass dot-product scorer for Catalysts (evaluates each unique pool outcome ONCE
/// instead of 12×) and skips redundant Essence pruning when `prune_essences == false` (e.g. `d == 1`).
#[allow(clippy::too_many_arguments)]
fn prune_dynamic_actions_with_valuator(
    st: &CraftState,
    meta: &ItemMeta,
    chaos_c: f64,
    cpd: f64,
    pools: &ModPools,
    valuator: &dyn LeafValuator,
    finishing_cost_div: f64,
    mut state_eval_cache: Option<&mut FastMap<CraftState, f64>>,
    mut eval_cache: Option<&mut FastMap<(u64, u64), f64>>,
    feat_buf: &mut [f64; MAX_SLOT_FEATURES],
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    trans: &mut Vec<(f64, CraftState)>,
    is_root: bool,
    prune_essences: bool,
    acts: &mut Vec<Action>,
) {
    let ess_limit = if is_root { 6usize } else { 1usize };
    let cat_limit = if is_root { 2usize } else { 1usize };

    let ess_cnt = if prune_essences {
        acts.iter()
            .filter(|a| {
                matches!(
                    a.kind,
                    ACT_ESSENCE_RARE
                        | ACT_ESSENCE_RARE_CROSS_P
                        | ACT_ESSENCE_RARE_CROSS_S
                        | ACT_G_ESSENCE
                )
            })
            .count()
    } else {
        0
    };
    let cat_p_cnt = acts.iter().filter(|a| a.kind == ACT_CATALYSE_P).count();
    let cat_s_cnt = acts.iter().filter(|a| a.kind == ACT_CATALYSE_S).count();
    if ess_cnt <= ess_limit && cat_p_cnt <= cat_limit && cat_s_cnt <= cat_limit {
        return;
    }

    let include_flags = valuator.uses_flags_in_eval();
    let mut eval_cached = |s: &CraftState| -> f64 {
        if let Some(scache) = state_eval_cache.as_deref_mut()
            && let Some(&v) = scache.get(*s, s.fx_hash())
        {
            return v;
        }
        let q50 = if let Some(cache) = eval_cache.as_deref_mut() {
            let (fh, len) = eval_feature_hash_and_vec(s, meta, include_flags, feat_buf);
            if let Some(&v) = cache.get(fh, fh.0) {
                v
            } else {
                let raw_q50 = valuator.eval_q50_with_features(s, meta, feat_buf, len);
                let floor = effective_base_floor_d_fast(s, meta, valuator, chaos_c, cpd);
                let net_q50 =
                    ((raw_q50 - finishing_cost_div).max(floor).max(0.0) * 100.0).round() * 0.01;
                cache.insert(fh, fh.0, net_q50, |k| k.0);
                net_q50
            }
        } else {
            let (_, raw_q50) = valuator.eval_state(s, meta);
            let floor = effective_base_floor_d_fast(s, meta, valuator, chaos_c, cpd);
            ((raw_q50 - finishing_cost_div).max(floor).max(0.0) * 100.0).round() * 0.01
        };
        if let Some(scache) = state_eval_cache.as_deref_mut() {
            scache.insert(*s, s.fx_hash(), q50, |k| k.fx_hash());
        }
        q50
    };

    let base_q50 = eval_cached(st);

    // 1-pass Catalyst scorer: all 12 catalysts on a side roll the EXACT same unblocked pool entries;
    // only the weights change (5× for matching `catalyst_mask`). Evaluate each outcome state ONCE!
    // Uses fixed-size stack arrays to avoid per-node heap allocations inside Expectimax.
    let mut cat_p_scored = [(0usize, 0.0f64); 16];
    let mut cat_p_len = 0usize;
    let mut cat_s_scored = [(0usize, 0.0f64); 16];
    let mut cat_s_len = 0usize;
    let mut items_stack = [(0.0f64, 0u16, 0.0f64); 96];
    let mut items_overflow: Vec<(f64, u16, f64)> = Vec::new();
    for &(side, act_kind, cnt) in &[
        (0u8, ACT_CATALYSE_P, cat_p_cnt),
        (1u8, ACT_CATALYSE_S, cat_s_cnt),
    ] {
        if cnt <= cat_limit {
            continue;
        }
        let (src, dead_fam, blk) = if side == 0 {
            (pools.prefix_slice(35), FAM_DEAD_P, st.prefix_blocked_mask())
        } else {
            (pools.suffix_slice(35), FAM_DEAD_S, st.suffix_blocked_mask())
        };
        let mut items_len = 0usize;
        items_overflow.clear();
        let mut base_w_sum = 0.0f64;
        let mut base_wv_sum = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == dead_fam || (blk & (1u64 << fam)) == 0 {
                let ns = st.with_added(e.mod_u64);
                let v = eval_cached(&ns);
                if items_len < items_stack.len() {
                    items_stack[items_len] = (e.weight, e.catalyst_mask, v);
                    items_len += 1;
                } else {
                    items_overflow.push((e.weight, e.catalyst_mask, v));
                }
                base_w_sum += e.weight;
                base_wv_sum += e.weight * v;
            }
        }
        let (dst, dst_len) = if side == 0 {
            (&mut cat_p_scored, &mut cat_p_len)
        } else {
            (&mut cat_s_scored, &mut cat_s_len)
        };
        let boost_delta = CATALYST_20Q_WEIGHT_MULT - 1.0;
        for (i, a) in acts.iter().enumerate() {
            if a.kind != act_kind || *dst_len >= dst.len() {
                continue;
            }
            if items_len == 0 {
                dst[*dst_len] = (i, f64::NEG_INFINITY);
                *dst_len += 1;
                continue;
            }
            let cat_bit = CATALYST_SPECS
                .get(a.target_idx.max(0) as usize)
                .map_or(0, |&(b, _)| b);
            let mut tot_w = base_w_sum;
            let mut tot_wv = base_wv_sum;
            if cat_bit != 0 {
                for &(w, mask, v) in &items_stack[..items_len] {
                    if (mask & cat_bit) != 0 {
                        let dw = w * boost_delta;
                        tot_w += dw;
                        tot_wv += dw * v;
                    }
                }
                for &(w, mask, v) in &items_overflow {
                    if (mask & cat_bit) != 0 {
                        let dw = w * boost_delta;
                        tot_w += dw;
                        tot_wv += dw * v;
                    }
                }
            }
            let ev = if tot_w > 0.0 {
                (tot_wv / tot_w) - a.cost_d - base_q50
            } else {
                f64::NEG_INFINITY
            };
            dst[*dst_len] = (i, ev);
            *dst_len += 1;
        }
    }

    let mut ess_scored_stack = [(0usize, 0.0f64); 48];
    let mut ess_scored_len = 0usize;
    let mut ess_scored_overflow: Vec<(usize, f64)> = Vec::new();
    if ess_cnt > ess_limit {
        for (i, a) in acts.iter().enumerate() {
            if matches!(
                a.kind,
                ACT_ESSENCE_RARE
                    | ACT_ESSENCE_RARE_CROSS_P
                    | ACT_ESSENCE_RARE_CROSS_S
                    | ACT_G_ESSENCE
            ) {
                transitions(st, a, meta, pools, pbuf, pbuf2, trans);
                let score = if trans.is_empty() {
                    f64::NEG_INFINITY
                } else {
                    let mut ev = -a.cost_d;
                    for &(p, ns) in trans.iter() {
                        ev += p * eval_cached(&ns);
                    }
                    ev - base_q50
                };
                if ess_scored_overflow.is_empty() && ess_scored_len < ess_scored_stack.len() {
                    ess_scored_stack[ess_scored_len] = (i, score);
                    ess_scored_len += 1;
                } else {
                    if ess_scored_overflow.is_empty() {
                        ess_scored_overflow.extend_from_slice(&ess_scored_stack[..ess_scored_len]);
                    }
                    ess_scored_overflow.push((i, score));
                }
            }
        }
    }

    let mut keep_stack = [true; 128];
    let mut keep_heap: Vec<bool> = if acts.len() > 128 {
        vec![true; acts.len()]
    } else {
        Vec::new()
    };
    let keep: &mut [bool] = if acts.len() > 128 {
        &mut keep_heap[..]
    } else {
        &mut keep_stack[..acts.len()]
    };
    let ess_slice: &mut [(usize, f64)] = if ess_scored_overflow.is_empty() {
        &mut ess_scored_stack[..ess_scored_len]
    } else {
        &mut ess_scored_overflow[..]
    };
    for (scored, limit) in [
        (ess_slice, ess_limit),
        (&mut cat_p_scored[..cat_p_len], cat_limit),
        (&mut cat_s_scored[..cat_s_len], cat_limit),
    ] {
        if scored.len() > limit {
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for &(idx, _) in scored.iter().skip(limit) {
                let is_horror_anchor = matches!(
                    acts[idx].kind,
                    ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S
                ) && pools
                    .caps
                    .essences
                    .get(acts[idx].target_idx.max(0) as usize)
                    .is_some_and(|e| e.fam == FAM_HORROR);
                if !is_horror_anchor {
                    keep[idx] = false;
                }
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

struct MdpActionCtx<'a> {
    rpr: crate::orbs::ResolvedPrices,
    caps: std::borrow::Cow<'a, SlotCapabilities>,
    finishing_cost_div: f64,
    chaos_c: f64,
    state_eval_cache: FastMap<CraftState, f64>,
    eval_cache: FastMap<(u64, u64), f64>,
    feat_buf: [f64; MAX_SLOT_FEATURES],
    pbuf: Vec<(f64, u64)>,
    pbuf2: Vec<(f64, u64)>,
    trans: Vec<(f64, CraftState)>,
}

impl<'a> MdpActionCtx<'a> {
    fn new(meta: &ItemMeta, pr: &SolverPrices, pools: &'a ModPools) -> Self {
        let caps = resolve_caps(meta, Some(pools));
        let rpr = crate::orbs::ResolvedPrices::resolve(meta, pr, &caps);
        let finishing_cost_div = compute_finishing_cost(meta, pr).total_div;
        let chaos_c = rpr.chaos.unwrap_or(1.0);
        Self {
            rpr,
            caps,
            finishing_cost_div,
            chaos_c,
            state_eval_cache: FastMap::with_capacity(
                8192,
                CraftState::empty().with_rarity(255),
                0.0,
            ),
            eval_cache: FastMap::with_capacity(8192, (u64::MAX, u64::MAX), 0.0),
            feat_buf: [0.0f64; MAX_SLOT_FEATURES],
            pbuf: Vec::with_capacity(28),
            pbuf2: Vec::with_capacity(28),
            trans: Vec::with_capacity(16),
        }
    }
}

fn prune_dynamic_actions_by_gbdt_cached(
    st: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    is_root: bool,
    ctx: &mut MdpActionCtx<'_>,
    acts: &mut Vec<Action>,
) {
    let v = GbdtValuator(bank);
    prune_dynamic_actions_with_valuator(
        st,
        meta,
        ctx.chaos_c,
        ctx.rpr.cpd,
        pools,
        &v,
        ctx.finishing_cost_div,
        Some(&mut ctx.state_eval_cache),
        Some(&mut ctx.eval_cache),
        &mut ctx.feat_buf,
        &mut ctx.pbuf,
        &mut ctx.pbuf2,
        &mut ctx.trans,
        is_root,
        true,
        acts,
    );
}

#[inline]
pub(crate) fn add_trans(out: &mut Vec<(f64, CraftState)>, p: f64, ns: CraftState) {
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

/// Sort-and-merge duplicate `CraftState`s in `O(N log N)` instead of `O(N^2)` linear scans.
/// Preserves exact probability sums and drops entries with `p <= 1e-12`.
pub(crate) fn coalesce_trans(out: &mut Vec<(f64, CraftState)>) {
    if out.len() <= 1 {
        if out.first().is_some_and(|&(p, _)| p <= 1e-12) {
            out.clear();
        }
        return;
    }
    out.sort_unstable_by(|a, b| {
        a.1.len
            .cmp(&b.1.len)
            .then_with(|| a.1.rarity.cmp(&b.1.rarity))
            .then_with(|| a.1.is_magic.cmp(&b.1.is_magic))
            .then_with(|| a.1.mods.cmp(&b.1.mods))
    });
    let mut w = 0usize;
    for r in 0..out.len() {
        let (p, st) = out[r];
        if p <= 1e-12 {
            continue;
        }
        if w > 0 && out[w - 1].1 == st {
            out[w - 1].0 += p;
        } else {
            out[w] = (p, st);
            w += 1;
        }
    }
    out.truncate(w);
}

/// Priority tier for chase-preserving transition pruning (`0` = regular, `1` = T1 primary /
/// lower-tier chase family, `2` = rare high-tier jackpot such as `+3` skills, `30%+` MS, Horror,
/// Eldra, or `+Charm`). Excludes `FLG_FRAC` mods so a fractured anchor never marks every outcome
/// as chase.
#[inline]
fn state_chase_priority(st: &CraftState) -> u8 {
    let mut best = 0u8;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FRAC) != 0 {
            continue;
        }
        let fam = mod_fam(m);
        let tier = mod_tier(m);
        let prio = if crate::state::is_chase_family(fam) {
            let is_top_jackpot = match fam {
                FAM_HORROR | FAM_CRAFTED_CHASE | FAM_ELDRA_S | FAM_CHARM_SLOTS => true,
                FAM_MS => mod_val(m) >= 30 || tier <= 2,
                FAM_MINION | FAM_SPELL_LVL | FAM_PROJ_LVL | FAM_MELEE_LVL => {
                    mod_val(m) >= 3 || tier == 1
                }
                _ => tier == 1,
            };
            if is_top_jackpot { 2 } else { 1 }
        } else if tier == 1
            && matches!(
                fam,
                FAM_FLAT_ES
                    | FAM_PCT_ES
                    | FAM_HYB_ES_FLAT
                    | FAM_GOOD_SPIRIT
                    | FAM_PHYS_PCT
                    | FAM_FLAT_ATK
                    | FAM_FLAT_ELE
                    | FAM_GOOD_CHAOS_RES
                    | FAM_GOOD_RARITY
            )
        {
            1
        } else {
            0
        };
        if prio > best {
            best = prio;
            if best == 2 {
                return 2;
            }
        }
    }
    best
}

/// Chase-preserving top-K state pruner:
/// - Reserves up to `max_k / 2` slots for top-priority chase / jackpot states while keeping their
///   EXACT original probability `p` untouched (never inflating rare hit odds!).
/// - Fills remaining slots with top-probability non-chase states and redistributes ONLY the
///   dropped tail mass proportionally across the kept non-chase states (falling back to standard
///   renormalization only when all kept states are chase) so total probability sums to `1.0`.
#[inline]
fn canonical_state_key(st: &CraftState) -> (u8, u8, bool, [u64; 6]) {
    (st.len, st.rarity, st.astrid_socketed, st.mods)
}

#[inline]
pub(crate) fn prune_states_top_k(states: &mut Vec<(f64, CraftState)>, max_k: usize) {
    if states.len() <= max_k {
        return;
    }
    if max_k == 0 {
        states.clear();
        return;
    }

    // In-place partition: chase states (`prio > 0`) in `[0..n_chase]`, regular in `[n_chase..]`.
    let mut n_chase = 0usize;
    for i in 0..states.len() {
        if state_chase_priority(&states[i].1) > 0 {
            states.swap(n_chase, i);
            n_chase += 1;
        }
    }
    let n_reg = states.len() - n_chase;

    let mut keep_chase = n_chase.min(max_k / 2);
    let keep_regular = n_reg.min(max_k.saturating_sub(keep_chase));
    if keep_chase + keep_regular < max_k {
        keep_chase = n_chase.min(max_k.saturating_sub(keep_regular));
    }

    if n_chase > keep_chase && keep_chase > 0 {
        let chase_slice = &mut states[..n_chase];
        chase_slice.select_nth_unstable_by(keep_chase - 1, |a, b| {
            state_chase_priority(&b.1)
                .cmp(&state_chase_priority(&a.1))
                .then_with(|| b.0.total_cmp(&a.0))
                .then_with(|| canonical_state_key(&a.1).cmp(&canonical_state_key(&b.1)))
        });
    }
    if n_reg > keep_regular && keep_regular > 0 {
        let reg_slice = &mut states[n_chase..];
        reg_slice.select_nth_unstable_by(keep_regular - 1, |a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| canonical_state_key(&a.1).cmp(&canonical_state_key(&b.1)))
        });
    }

    let kept_chase_sum: f64 = states[..keep_chase].iter().map(|&(p, _)| p).sum();
    let kept_reg_sum: f64 = states[n_chase..n_chase + keep_regular]
        .iter()
        .map(|&(p, _)| p)
        .sum();

    // Compact kept regular elements right after `keep_chase` in-place (zero allocation!).
    if keep_regular > 0 && n_chase != keep_chase {
        states.copy_within(n_chase..n_chase + keep_regular, keep_chase);
    }
    let total_kept = keep_chase + keep_regular;
    states.truncate(total_kept);

    if keep_regular > 0 && kept_reg_sum > 0.0 && kept_chase_sum < 1.0 {
        let reg_scale = (1.0 - kept_chase_sum) / kept_reg_sum;
        for entry in &mut states[keep_chase..total_kept] {
            entry.0 *= reg_scale;
        }
    } else {
        let tot = kept_chase_sum + kept_reg_sum;
        let inv = if tot > 0.0 { 1.0 / tot } else { 1.0 };
        for entry in &mut states[..total_kept] {
            entry.0 *= inv;
        }
    }
    states.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| canonical_state_key(&a.1).cmp(&canonical_state_key(&b.1)))
    });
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
    crate::orbs::apply_orb_op(st, act, meta, pools, pbuf, pbuf2, out);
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
            || f == FAM_CRAFTED_CHASE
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
        || f == FAM_CRAFTED_CHASE
        || (FAM_HORROR..=FAM_GOOD_INT).contains(&f)
        || (FAM_GOOD_LIFE..=FAM_GOOD_RARITY).contains(&f)
    {
        if collapse_s_ilvl && (flg & FLG_FRAC) == 0 && f != FAM_HORROR && f != FAM_CRAFTED_CHASE {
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
    let mut ns = st.empty_preserving_meta();
    ns.len = st.len;
    for i in 0..n {
        ns.mods[i] = abstract_mod(st.mods[i], collapse);
    }
    ns.sort_in_place();
    ns
}

fn mdp_legal_actions(
    st: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    is_root: bool,
    ctx: &mut MdpActionCtx<'_>,
    out: &mut Vec<Action>,
) {
    crate::orbs::generate_legal_actions_resolved(
        st,
        meta,
        &ctx.rpr,
        Some(pools),
        &ctx.caps,
        crate::orbs::ActionEmitFilter::root(),
        out,
    );
    if meta.corrupted || st.is_unique() || st.is_normal() {
        return;
    }
    if st.is_magic() {
        prune_dynamic_actions_by_gbdt_cached(st, meta, pools, bank, is_root, ctx, out);
        return;
    }
    out.retain(|a| {
        !matches!(
            a.kind,
            ACT_CHAOS_LOOP | ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
        )
    });

    let (open_p, open_s) = st.open_ps_for(meta);
    if !is_root {
        if open_p >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_P || (!a.grade_perfect && st.len <= 3));
        }
        if open_s >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_S || (!a.grade_perfect && st.len <= 3));
        }
        // Keep MDP state graph compact: prune symmetric ele-to-ele Fluxes, extra Chaos grades, and low-tier duplicate bones in inner nodes
        let has_reg_chaos = out
            .iter()
            .any(|a| a.kind == ACT_CHAOS_1C && a.target_idx <= 0);
        out.retain(|a| {
            !(has_reg_chaos && a.kind == ACT_CHAOS_1C && a.target_idx > 0)
                && !matches!(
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

    prune_dynamic_actions_by_gbdt_cached(st, meta, pools, bank, is_root, ctx, out);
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
/// Effective crafting base floor (in Divines) for terminal valuation:
/// an uncorrupted, unfractured, uncrafted item carrying a `[Desec]` / Veiled mod can always be
/// scrubbed back to a clean undesecrated base via `Chaos Orb` (`1/N` per click -> `N * chaos_c`),
/// so its floor is `(clean_base_floor - expected_scrub_cost).max(0.0)`.
#[inline]
pub(crate) fn effective_base_floor_d_fast(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    chaos_c: f64,
    cpd: f64,
) -> f64 {
    let mut floor = valuator.base_floor_d(st, meta);
    if floor > 0.0 && (st.flags_union() & (FLG_DESEC | FLG_VEILED)) != 0 {
        let unfrac_cnt = (0..(st.len as usize))
            .filter(|&i| (mod_flags(st.mods[i]) & FLG_FRAC) == 0)
            .count()
            .max(1);
        let scrub_d = ((unfrac_cnt as f64) * chaos_c) / cpd;
        floor = (floor - scrub_d).max(0.0);
    }
    floor
}

#[inline]
pub(crate) fn effective_base_floor_d(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    pr: &SolverPrices,
) -> f64 {
    let chaos_c = pr.price_chaos("Chaos Orb").unwrap_or(1.0);
    effective_base_floor_d_fast(st, meta, valuator, chaos_c, pr.effective_cpd())
}

#[inline]
pub fn eval_terminal_net_with_valuator(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    pr: &SolverPrices,
) -> (f64, f64) {
    let (q30, q50) = valuator.eval_state(st, meta);
    let fin = compute_finishing_cost_for_state(st, meta, pr).total_div;
    let floor = effective_base_floor_d(st, meta, valuator, pr);
    let net_q30 = (q30 - fin).max(floor * 0.85).max(0.0);
    let net_q50 = (q50 - fin).max(floor).max(0.0);
    (
        (net_q30 * 100.0).round() * 0.01,
        (net_q50 * 100.0).round() * 0.01,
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
pub(crate) fn eval_feature_hash_and_vec(
    st: &CraftState,
    meta: &ItemMeta,
    include_flags: bool,
    x: &mut [f64; MAX_SLOT_FEATURES],
) -> ((u64, u64), usize) {
    if st.is_chaos_cont() {
        return (
            (
                (1u64 << 63) | (mod_val(st.mods[0]) as u64),
                0xdeadbeefcafebabe,
            ),
            0,
        );
    }
    let len = build_feature_vec_into(st, meta, FeaturizeMode::Projected, x);
    let raw_flg = st.flags_union();
    let flg = if include_flags || st.is_normal() || st.is_magic() || st.astrid_socketed {
        ((raw_flg & (FLG_FRAC | FLG_CRAFTED | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) as u64)
            | ((st.rarity as u64) << 8)
            | (if st.is_magic() { 1u64 << 12 } else { 0 })
            | ((st.len as u64) << 13)
            | (if st.astrid_socketed { 1u64 << 18 } else { 0 })
    } else {
        0u64
    };
    let mut h1: u64 = 0x243f6a8885a308d3u64 ^ flg.wrapping_mul(0x517cc1b727220a95);
    let mut h2: u64 = 0x13198a2e03707344u64 ^ flg.wrapping_mul(0x94d049bb133111eb);
    // When `include_flags` is true (e.g. LiveSurfaceValuator / SurfaceWithGbdtFallback), mix
    // LiveSurface-sensitive mod families that are NOT uniquely represented in GBDT's 28 base
    // features (`FAM_ES_RECHARGE`, `FAM_ELDRA_S` val=1 vs 2, `FAM_CRAFTED_CHASE`, and root
    // minion-scored tokens) so e.g. `24% ES Recharge (FLG_FRAC)` NEVER collides in `eval_cache`
    // with `FAM_ELDRA_DECOMP (FLG_FRAC)`!
    if include_flags {
        let mut es_rech: u64 = 0;
        let mut eldra_val: u64 = 0;
        let mut crafted_chase: u64 = 0;
        let mut root_min_mask: u64 = 0;
        let mut flat_es_sig: u64 = 0;
        let mut pct_es_sig: u64 = 0;
        let mut ring_as_min_sig: u64 = 0;
        let mut ring_as_ply_sig: u64 = 0;
        let has_horror_bit: u64 = u64::from(st.has_horror());
        let st_len = (st.len as usize).min(st.mods.len());
        for i in 0..st_len {
            let m = st.mods[i];
            match mod_fam(m) {
                FAM_ES_RECHARGE => es_rech = es_rech.wrapping_add(mod_val(m) as u64),
                FAM_ELDRA_S => eldra_val = eldra_val.wrapping_add((mod_val(m) as u64).wrapping_add(1)),
                FAM_CRAFTED_CHASE => {
                    crafted_chase = crafted_chase.wrapping_add((mod_val(m) as u64).wrapping_add(1))
                }
                FAM_FLAT_ES if meta.base_es == 0 => {
                    flat_es_sig = flat_es_sig.wrapping_add(mod_val(m) as u64);
                }
                FAM_PCT_ES if meta.base_es == 0 => {
                    pct_es_sig = pct_es_sig.wrapping_add(mod_val(m) as u64);
                }
                FAM_ATK_SPEED if meta.slot_id == SLOT_RING => {
                    let mv = mod_val(m) as u64;
                    if mv <= 4 {
                        ring_as_min_sig = ring_as_min_sig.wrapping_add(mv.wrapping_add(1));
                    } else {
                        ring_as_ply_sig = ring_as_ply_sig.wrapping_add(mv);
                    }
                }
                _ => {}
            }
        }
        for (ri, &(rtok, rscore)) in meta.root_mod_minion_scores.iter().enumerate() {
            if rscore <= 0.0 || rtok == 0 {
                continue;
            }
            let r_side = mod_side(rtok);
            let r_fam = mod_fam(rtok);
            let r_val = mod_val(rtok);
            let is_dead_fam = r_fam == FAM_DEAD_P || r_fam == FAM_DEAD_S;
            if st.mods[..st_len].iter().any(|&m| {
                m == rtok
                    || (mod_side(m) == r_side
                        && mod_fam(m) == r_fam
                        && mod_val(m) == r_val
                        && (!is_dead_fam
                            || (mod_tier(m) == mod_tier(rtok) && mod_ilvl(m) == mod_ilvl(rtok))))
            }) {
                root_min_mask |= 1u64 << (ri & 63);
            }
        }
        let extra_sig = es_rech
            | (eldra_val << 16)
            | (crafted_chase << 32)
            | (root_min_mask << 48);
        if extra_sig != 0 {
            h1 = (h1.rotate_left(13) ^ extra_sig.wrapping_mul(0xbf58476d1ce4e5b9))
                .wrapping_mul(0x517cc1b727220a95);
            h2 = (h2.rotate_left(19) ^ extra_sig.wrapping_mul(0x94d049bb133111eb))
                .wrapping_mul(0x9e3779b97f4a7c15);
        }
        let extra_sig2 = (has_horror_bit)
            | ((flat_es_sig & 0xFFFF) << 1)
            | ((pct_es_sig & 0xFFFF) << 17)
            | ((ring_as_min_sig & 0xFFFF) << 33)
            | ((ring_as_ply_sig & 0x7FFF) << 49);
        if extra_sig2 != 0 {
            h1 = (h1.rotate_left(7) ^ extra_sig2.wrapping_mul(0x94d049bb133111eb))
                .wrapping_mul(0x517cc1b727220a95);
            h2 = (h2.rotate_left(23) ^ extra_sig2.wrapping_mul(0xbf58476d1ce4e5b9))
                .wrapping_mul(0x9e3779b97f4a7c15);
        }
    }
    let eff_len = len.max(N_BASE_FEATURES);
    for (i, &val) in x.iter().enumerate().take(eff_len) {
        let bits = if val.is_finite() {
            (val * 100.0).round() as i64 as u64
        } else {
            0
        };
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
    ((h1 ^ (h1 >> 32), h2 ^ (h2 >> 32)), eff_len)
}

#[inline]
pub(crate) fn eval_feature_hash(st: &CraftState, meta: &ItemMeta) -> (u64, u64) {
    let mut x = [0.0f64; MAX_SLOT_FEATURES];
    eval_feature_hash_and_vec(st, meta, true, &mut x).0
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

type UnveilCacheKey = (u64, u64, u8, bool, u8, Option<usize>);
type UnveilCache = HashMap<UnveilCacheKey, Vec<(f64, u64)>>;

struct ExpectimaxEngine<'a> {
    meta: ItemMeta,
    pr: &'a SolverPrices,
    rpr: crate::orbs::ResolvedPrices,
    caps: std::borrow::Cow<'a, SlotCapabilities>,
    pools: &'a ModPools,
    valuator: &'a dyn LeafValuator,
    risk: SolverRiskConfig,
    finishing_cost_div: f64,
    finishing_cost_astrid_div: f64,
    finishing_cost_breach_div: f64,
    chaos_c_floor: f64,
    /// True when the search root is a Normal (`0`-mod) base so nested Magic->Regal subtrees
    /// don't expand all 40 Regal outcomes at `d=1` on top of Transmute fanout.
    root_is_normal: bool,
    /// When the search root is a clean unfractured `P_max/(S_max-1)` or `(P_max-1)/S_max` item with a
    /// cycle scrubber on the almost-full side, allow `ACT_HIDE_2X_P/S` on that side at inner nodes
    /// (after a side-filling Exalt) without blowing up full `3P/3S` or `2`-open-slot items.
    allow_inner_hide_2x_side: Option<u8>,
    /// Bitmask of top-ranked `caps.essences` indices allowed for `ACT_ESSENCE_RARE` at inner nodes (`u128::MAX` = all).
    inner_rare_essence_mask: u128,
    /// Bitmask of top-ranked `caps.essences` indices allowed for `ACT_G_ESSENCE` at inner nodes (`u128::MAX` = all).
    inner_greater_essence_mask: u128,
    state_eval_cache: FastMap<CraftState, f64>,
    eval_cache: FastMap<(u64, u64), f64>,
    unveil_cache: UnveilCache,
    memo: FastMap<ExpKey, (f64, Action)>,
    /// Reusable per-ply scratch buffers (max depth <= 4 -> eliminates ~26k heap alloc/frees per solve!).
    scratch_acts: Vec<Vec<Action>>,
    scratch_pbuf: Vec<Vec<(f64, u64)>>,
    scratch_trans: Vec<Vec<(f64, CraftState)>>,
    /// Reusable leaf feature buffer (avoids 2KB stack zero-init per `eval_q50` call).
    scratch_feat: [f64; MAX_SLOT_FEATURES],
    /// Reusable scratch buffers for `eval_essence_desec_cycle` (zero per-call heap allocations).
    scratch_unveil_buf: Vec<(f64, u64)>,
    scratch_cycle_scored: Vec<(f64, u64, f64, CraftState)>,
    scratch_tok_val_cache: Vec<(u64, f64)>,
}

impl<'a> ExpectimaxEngine<'a> {
    #[inline]
    fn eval_q50(&mut self, st: &CraftState) -> f64 {
        let sh = st.fx_hash();
        if let Some(&v) = self.state_eval_cache.get(*st, sh) {
            return v;
        }
        let (fh, len) = eval_feature_hash_and_vec(
            st,
            &self.meta,
            self.valuator.uses_flags_in_eval(),
            &mut self.scratch_feat,
        );
        let p50 = if let Some(&v) = self.eval_cache.get(fh, fh.0) {
            v
        } else {
            let raw_q50 = self
                .valuator
                .eval_q50_with_features(st, &self.meta, &self.scratch_feat, len);
            let floor = effective_base_floor_d_fast(
                st,
                &self.meta,
                self.valuator,
                self.chaos_c_floor,
                self.rpr.cpd,
            );
            let eff_fin = if st.astrid_socketed {
                self.finishing_cost_astrid_div
            } else if self.meta.slot_id == SLOT_RING && st.has_crafted_chase() {
                self.finishing_cost_breach_div
            } else {
                self.finishing_cost_div
            };
            let net_q50 = ((raw_q50 - eff_fin).max(floor).max(0.0) * 100.0).round() * 0.01;
            self.eval_cache.insert(fh, fh.0, net_q50, |k| k.0);
            net_q50
        };
        self.state_eval_cache.insert(*st, sh, p50, |k| k.fx_hash());
        p50
    }

    /// Ensure `(blk, other_archetype_mask, side, echo, min_ilvl, lord_idx)` is populated in
    /// `self.unveil_cache` using exact valuator-backed Well of Souls ranking (`eval_q50(&base.with_added(tok))`).
    ///
    /// Keeping the active side's full `blk` PLUS the opposite side's build-archetype bits
    /// (`Minion`/`Spell`/`Melee`/`Proj`/`Horror`/`MS`) preserves full build-context sensitivity
    /// (e.g. Minion Focus vs Spell Focus vs Horror Boots) while cutting redundant inner-tree
    /// GBDT unveil rescorings by ~10x.
    fn ensure_unveil_cached(
        &mut self,
        base: &CraftState,
        side: u8,
        echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
    ) -> UnveilCacheKey {
        const ARCHETYPE_MASK: u64 = (1u64 << FAM_MINION)
            | (1u64 << FAM_SPELL_LVL)
            | (1u64 << FAM_MELEE_LVL)
            | (1u64 << FAM_PROJ_LVL)
            | (1u64 << FAM_HORROR)
            | (1u64 << FAM_CRAFTED_CHASE)
            | (1u64 << FAM_MS);
        let p_blk = base.prefix_blocked_mask();
        let s_blk = base.suffix_blocked_mask();
        let (blk, other_arch) = if side == 0 {
            (p_blk, s_blk & ARCHETYPE_MASK)
        } else {
            (s_blk, p_blk & ARCHETYPE_MASK)
        };
        let key = (blk, other_arch, side, echo, min_ilvl, lord_idx);
        if !self.unveil_cache.contains_key(&key) {
            let pools = self.pools;
            let meta = self.meta;
            let mut v = Vec::with_capacity(28);
            pools.unveil_outcomes_with_scorer(
                side,
                blk,
                &meta,
                echo,
                min_ilvl,
                lord_idx,
                |tok| self.eval_q50(&base.with_added(tok)),
                &mut v,
            );
            self.unveil_cache.insert(key, v);
        }
        key
    }

    /// Copy cached valuator-backed Well of Souls unveil outcomes into `out` (zero per-call `Vec` allocation).
    fn unveil_outcomes_into(
        &mut self,
        base: &CraftState,
        side: u8,
        echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
        out: &mut Vec<(f64, u64)>,
    ) {
        let key = self.ensure_unveil_cached(base, side, echo, min_ilvl, lord_idx);
        out.clear();
        if let Some(src) = self.unveil_cache.get(&key) {
            out.extend_from_slice(src);
        }
    }

    /// Cached transitions for `ACT_UNVEIL_NO_ECHO` / `ACT_UNVEIL_ECHO` using exact valuator-backed
    /// Well of Souls ranking over `(base, side, echo, min_ilvl, lord_idx)`.
    fn transitions_cached(
        &mut self,
        st: &CraftState,
        act: &Action,
        pbuf: &mut Vec<(f64, u64)>,
        pbuf2: &mut Vec<(f64, u64)>,
        out: &mut Vec<(f64, CraftState)>,
    ) {
        if matches!(act.kind, ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO) {
            out.clear();
            let Some(v_idx) =
                (0..(st.len as usize)).find(|&i| (mod_flags(st.mods[i]) & FLG_VEILED) != 0)
            else {
                return;
            };
            let vm = st.mods[v_idx];
            let base = st.with_removed(v_idx);
            let side = mod_side(vm);
            let (min_ilvl, lord_idx) = match mod_fam(vm) {
                FAM_DESEC_VEIL_ANC_P | FAM_DESEC_VEIL_ANC_S => (40u8, None),
                FAM_LORD_ULAMAN_VEIL => (0u8, Some(0usize)),
                FAM_LORD_AMANAMU_VEIL => (0u8, Some(1usize)),
                FAM_LORD_KURGAL_VEIL => (0u8, Some(2usize)),
                _ => (0u8, None),
            };
            let echo = act.kind == ACT_UNVEIL_ECHO;
            let key = self.ensure_unveil_cached(&base, side, echo, min_ilvl, lord_idx);
            if let Some(outcomes) = self.unveil_cache.get(&key) {
                for &(pr, tok) in outcomes {
                    if pr > 1e-12 {
                        out.push((pr, base.with_added(tok)));
                    }
                }
            }
            return;
        }
        transitions(st, act, &self.meta, self.pools, pbuf, pbuf2, out);
    }

    /// Exact `~10µs` closed-form Pandora's Box optimal-stopping evaluator for the Double-Fracture
    /// Essence-Desecration Cycle ("Free Omen of Light" Loop) on `side` (`0`=Prefix, `1`=Suffix).
    ///
    /// Evaluates over `bone ∈ {Preserved, Ancient (ilvl >= 40)}` and
    /// `lord ∈ {None, Ulaman/Amanamu/Kurgal (Weapon/Quiver/Jewellery)}` without recursion,
    /// returning the highest-EV legal cycle plan with `P_hit >= 0.02`.
    fn eval_essence_desec_cycle(
        &mut self,
        st: &CraftState,
        side: u8,
        need_keep_list: bool,
    ) -> Option<EssenceDesecCyclePlan> {
        let (lone_idx, lone_is_desec) =
            crate::orbs::find_essence_desec_cycle_target(st, &self.meta, side)?;
        let has_pool = !self.caps.from_poe2db
            || if side == 0 {
                self.caps.has_desecrated_p || !self.pools.p0.is_empty()
            } else {
                self.caps.has_desecrated_s || !self.pools.s0.is_empty()
            };
        if !has_pool {
            return None;
        }
        let (ess_idx, ess_c) = {
            let (ess_entry, ess_c) = crate::orbs::cheapest_cycle_essence_resolved(
                st,
                &self.meta,
                side,
                lone_idx,
                lone_is_desec,
                &self.caps,
                &self.rpr,
            )?;
            let idx = self.caps.cycle_essences[side as usize]
                .iter()
                .position(|e| std::ptr::eq(e, ess_entry))
                .unwrap_or(0);
            (idx, ess_c)
        };
        let necro_c = if side == 0 {
            self.rpr.sin_necro?
        } else {
            self.rpr.dex_necro?
        };
        let cpd = self.rpr.cpd;
        let ess_d = ess_c / cpd;
        let (pres_nm, anc_nm, _) = crate::orbs::slot_bone_names(self.meta.slot_id);
        let cat = slot_category(self.meta.slot_id);

        // Stack-allocated candidate `(bone_name, bone_c, min_ilvl, lord_idx, lord_c)` array (max 5).
        let mut variants: [(&'static str, f64, u8, Option<usize>, f64); 6] =
            [("", 0.0, 0, None, 0.0); 6];
        let mut n_variants = 0usize;
        if !pres_nm.is_empty()
            && let Some(bc) = self.rpr.bone_pres
        {
            variants[n_variants] = (pres_nm, bc, 0u8, None, 0.0);
            n_variants += 1;
            if matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY) {
                for (li, &lord_opt) in self.rpr.lord_omens.iter().enumerate() {
                    let has_lord_pool = if side == 0 {
                        !self.pools.desec_p_lords[li].is_empty()
                    } else {
                        !self.pools.desec_s_lords[li].is_empty()
                    };
                    if has_lord_pool
                        && let Some(lc) = lord_opt
                    {
                        variants[n_variants] = (pres_nm, bc, 0u8, Some(li), lc);
                        n_variants += 1;
                    }
                }
            }
        }
        if self.meta.ilvl >= 40
            && !anc_nm.is_empty()
            && let Some(ac) = self.rpr.bone_anc
        {
            variants[n_variants] = (anc_nm, ac, 40u8, None, 0.0);
            n_variants += 1;
        }
        if n_variants == 0 {
            return None;
        }

        let cur_val = self.eval_q50(st);
        let opp_side = 1u8 - side;
        let base = st.with_removed(lone_idx);
        let has_opp_finisher = !self.meta.corrupted
            && !self.caps.essences.is_empty()
            && (0..(base.len as usize))
                .filter(|&i| (mod_flags(base.mods[i]) & FLG_CRAFTED) != 0)
                .count()
                < (base.eff_crafted_mod_cap(&self.meta) as usize)
            && (0..(base.len as usize)).any(|i| {
                mod_side(base.mods[i]) == opp_side && (mod_flags(base.mods[i]) & FLG_FRAC) == 0
            })
            && self.caps.essences.iter().enumerate().any(|(ei, ess)| {
                ess.is_perfect
                    && ess.side == opp_side
                    && (ess.fam == FAM_HORROR || is_chase_family(ess.fam))
                    && self.rpr.essences.get(ei).copied().flatten().is_some()
                    && !(0..(base.len as usize)).any(|i| {
                        mod_side(base.mods[i]) == opp_side
                            && mod_fams_collide(mod_fam(base.mods[i]), ess.fam)
                    })
            });
        let base_stop_val = if has_opp_finisher {
            self.eval_post_cycle_finisher(st, opp_side)
        } else {
            cur_val
        };

        let mut best_plan: Option<EssenceDesecCyclePlan> = None;
        let mut unveil_buf = std::mem::take(&mut self.scratch_unveil_buf);
        let mut scored = std::mem::take(&mut self.scratch_cycle_scored);
        let mut tok_val_cache = std::mem::take(&mut self.scratch_tok_val_cache);
        tok_val_cache.clear();

        for &(bone_name, bone_c, min_ilvl, lord_idx, lord_c) in &variants[..n_variants] {
            self.unveil_outcomes_into(&base, side, false, min_ilvl, lord_idx, &mut unveil_buf);
            if unveil_buf.is_empty() {
                continue;
            }

            let c_cyc = (ess_c + necro_c + bone_c + lord_c) / cpd;
            if !c_cyc.is_finite() || c_cyc <= 0.0 {
                continue;
            }
            let c_first = if lone_is_desec {
                c_cyc
            } else {
                (c_cyc - ess_d).max(1e-4)
            };

            scored.clear();
            for &(p_i, tok_i) in &unveil_buf {
                if p_i <= 1e-12 {
                    continue;
                }
                let ns_i = base.with_added(tok_i);
                let v_i = if has_opp_finisher && mod_is_good_for_slot(tok_i, self.meta.slot_id) {
                    if let Some(&(_, cached_v)) = tok_val_cache.iter().find(|&&(k, _)| k == tok_i) {
                        cached_v
                    } else {
                        let v = self.eval_post_cycle_finisher(&ns_i, opp_side);
                        tok_val_cache.push((tok_i, v));
                        v
                    }
                } else {
                    self.eval_q50(&ns_i)
                };
                scored.push((p_i, tok_i, v_i, ns_i));
            }
            if scored.is_empty() {
                continue;
            }
            scored.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.1.cmp(&b.1)));

            let min_loop_v = base_stop_val.max(cur_val).max(0.0);
            let mut sum_p = 0.0f64;
            let mut sum_pv = 0.0f64;
            let mut best_v_loop = f64::NEG_INFINITY;
            let mut best_k = 0usize;
            let mut best_p_hit = 0.0f64;
            for (idx, &(p_i, _, v_i, _)) in scored.iter().enumerate() {
                if v_i <= min_loop_v {
                    break;
                }
                sum_p += p_i;
                sum_pv += p_i * v_i;
                if sum_p >= 0.02 {
                    let v_loop = (sum_pv - c_cyc) / sum_p;
                    if v_loop > min_loop_v && v_i > v_loop && v_loop > best_v_loop {
                        best_v_loop = v_loop;
                        best_k = idx + 1;
                        best_p_hit = sum_p;
                    }
                }
            }
            if best_k == 0 || !best_v_loop.is_finite() {
                continue;
            }
            if !lone_is_desec && best_p_hit >= 0.999 {
                continue;
            }
            let v_start = if lone_is_desec {
                best_v_loop
            } else {
                best_v_loop + ess_d
            };
            let p_hit_clamped = best_p_hit.clamp(0.02, 1.0);
            let expected_cycles = 1.0 / p_hit_clamped;
            let expected_total_spend_d = c_first + (expected_cycles - 1.0).max(0.0) * c_cyc;
            let click_friction_d = self.risk.click_friction_div(cpd);
            let min_gain_d = self.risk.min_actionable_gain_div(cpd);
            let sigma_spend = c_cyc * (1.0 - p_hit_clamped).max(0.0).sqrt() / p_hit_clamped;
            let ce_ev_d = v_start
                - self.risk.risk_aversion_lambda * sigma_spend
                - (click_friction_d * expected_cycles);
            if ce_ev_d <= base_stop_val.max(cur_val) + min_gain_d {
                continue;
            }
            let is_better = match &best_plan {
                None => true,
                Some(prev) => ce_ev_d > prev.ce_ev_d + 1e-9,
            };
            if is_better {
                let keep_outcomes = if need_keep_list {
                    scored
                        .iter()
                        .take(best_k)
                        .map(|&(p_i, tok_i, v_i, ns_i)| {
                            (p_i, tok_i, v_i, projected_es(&ns_i, &self.meta, false))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                best_plan = Some(EssenceDesecCyclePlan {
                    side,
                    lone_idx,
                    essence_name: self.caps.cycle_essences[side as usize][ess_idx].name.clone(),
                    bone_name,
                    lord_idx,
                    first_step_needs_essence: lone_is_desec,
                    first_cycle_cost_d: c_first,
                    v_loop_d: best_v_loop,
                    optimal_ev_d: v_start,
                    p_hit: p_hit_clamped,
                    miss_prob: (1.0 - p_hit_clamped).max(0.0),
                    expected_cycles,
                    expected_total_spend_d,
                    std_spend_d: sigma_spend,
                    ce_ev_d,
                    keep_outcomes,
                });
            }
        }
        self.scratch_unveil_buf = unveil_buf;
        self.scratch_cycle_scored = scored;
        self.scratch_tok_val_cache = tok_val_cache;
        best_plan
    }

    /// Value a post-cycle state `st` including any legal, zero-recursion 1-step opposite-side anchor
    /// Perfect/Corrupted Essence or Alloy finisher (e.g. `Essence of Horror` after finishing a
    /// 2-fractured Prefix Essence-Desecration Cycle on 2S Gloves/Boots, or `Perfect Essence of Battle`
    /// / `Sovereign Alloy` on Weapons, or `Perfect Essence of Sorcery` on Wands/Staves).
    fn eval_post_cycle_finisher(&mut self, st: &CraftState, opp_side: u8) -> f64 {
        let mut best = self.eval_q50(st);
        if self.caps.essences.is_empty() || self.meta.corrupted {
            return best;
        }
        let crafted_cap = st.eff_crafted_mod_cap(&self.meta);
        let crafted_cnt = (0..(st.len as usize))
            .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
            .count() as u8;
        if crafted_cnt >= crafted_cap {
            return best;
        }
        let (open_p, open_s) = st.open_ps_for(&self.meta);
        let open_opp = if opp_side == 0 { open_p } else { open_s };
        let mut opp_unfrac = [0usize; 6];
        let mut opp_unfrac_cnt = 0usize;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == opp_side && (mod_flags(m) & FLG_FRAC) == 0 {
                opp_unfrac[opp_unfrac_cnt] = i;
                opp_unfrac_cnt += 1;
            }
        }
        if opp_unfrac_cnt == 0 {
            return best;
        }
        let cpd = self.rpr.cpd;
        let omen_c_opt = if open_opp > 0 {
            if opp_side == 0 {
                self.rpr.sin_cryst
            } else {
                self.rpr.dex_cryst
            }
        } else {
            Some(0.0)
        };
        let Some(omen_c) = omen_c_opt else {
            return best;
        };
        let inv_n = 1.0 / (opp_unfrac_cnt as f64);
        let n_ess = self.caps.essences.len();
        for ei in 0..n_ess {
            let (side, fam, tier, ilvl, val, is_perfect) = {
                let ess = &self.caps.essences[ei];
                (ess.side, ess.fam, ess.tier, ess.ilvl, ess.val, ess.is_perfect)
            };
            if !is_perfect
                || side != opp_side
                || !(fam == FAM_HORROR || is_chase_family(fam))
            {
                continue;
            }
            let Some(ess_c) = self.rpr.essences.get(ei).copied().flatten() else {
                continue;
            };
            let already_has = (0..(st.len as usize)).any(|i| {
                mod_side(st.mods[i]) == opp_side && mod_fams_collide(mod_fam(st.mods[i]), fam)
            });
            if already_has {
                continue;
            }
            let tok = pack_mod(side, fam, tier, ilvl, val, FLG_CRAFTED);
            let mut ev = -((ess_c + omen_c) / cpd);
            for &idx in &opp_unfrac[..opp_unfrac_cnt] {
                let ns = st.with_replaced(idx, tok);
                ev += inv_n * self.eval_q50(&ns);
            }
            if ev > best {
                best = ev;
            }
        }
        best
    }

    /// Leaf evaluator that preserves the exact O(1) Double-Fracture Essence-Desecration Cycle
    /// continuation whenever `st` has `max_side - 1` fractured mods on a full side (e.g. immediately
    /// after `ACT_HIDE_2X_P/S` or `ACT_UNVEIL_FM` reveal at depth 0/1!).
    #[inline]
    fn eval_leaf_with_cycle(&mut self, st: &CraftState) -> f64 {
        let flg = st.flags_union();
        if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
            return self.solve(*st, 0).0;
        }
        if (flg & FLG_FRAC) != 0
            && st.is_rare()
            && !self.meta.corrupted
            && slot_category(self.meta.slot_id) != CAT_JEWEL
            && (crate::orbs::find_essence_desec_cycle_target(st, &self.meta, 0).is_some()
                || crate::orbs::find_essence_desec_cycle_target(st, &self.meta, 1).is_some())
        {
            return self.solve(*st, 0).0;
        }
        self.eval_q50(st)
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
                let ek = ExpKey { st, d: 0 };
                let eh = ek.hash();
                if let Some(&res) = self.memo.get(ek, eh) {
                    return res;
                }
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
                let mut pbuf = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
                let mut pbuf2 = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
                let mut trans = self.scratch_trans.pop().unwrap_or_else(|| Vec::with_capacity(32));
                self.transitions_cached(&st, &reveal_act, &mut pbuf, &mut pbuf2, &mut trans);
                let res_opt = if !trans.is_empty() {
                    let mut ev = 0.0f64;
                    for &(pr, ns) in &trans {
                        ev += pr * self.eval_q50(&ns);
                    }
                    Some((ev, reveal_act))
                } else {
                    None
                };
                self.scratch_pbuf.push(pbuf);
                self.scratch_pbuf.push(pbuf2);
                self.scratch_trans.push(trans);
                if let Some(res) = res_opt {
                    self.memo.insert(ek, eh, res, |k| k.hash());
                    return res;
                }
            }
            // Fast O(1) leaf continuation for Double-Fracture Essence-Desecration Cycle
            // (e.g. immediately after `ACT_HIDE_2X_P/S` reveals 2 fractured mods on a full side!).
            let leaf_val = self.eval_q50(&st);
            if st.is_rare()
                && !self.meta.corrupted
                && (flg & FLG_FRAC) != 0
                && slot_category(self.meta.slot_id) != CAT_JEWEL
            {
                let t0 = crate::orbs::find_essence_desec_cycle_target(&st, &self.meta, 0);
                let t1 = crate::orbs::find_essence_desec_cycle_target(&st, &self.meta, 1);
                if t0.is_some() || t1.is_some() {
                    let ek = ExpKey { st, d: 0 };
                    let eh = ek.hash();
                    if let Some(&res) = self.memo.get(ek, eh) {
                        return res;
                    }
                    let mut best_v = leaf_val;
                    let mut best_a = stop_act;
                    let min_gain_d = self.risk.min_actionable_gain_div(self.pr.effective_cpd());
                    for (side, tgt) in [(0u8, t0), (1u8, t1)] {
                        if let Some((lone_idx, _)) = tgt
                            && let Some(plan) = self.eval_essence_desec_cycle(&st, side, false)
                            && plan.p_hit >= 0.02
                            && plan.ce_ev_d > best_v + min_gain_d
                        {
                            best_v = plan.ce_ev_d;
                            best_a = Action {
                                kind: if side == 0 {
                                    ACT_ESSENCE_DESEC_CYCLE_P
                                } else {
                                    ACT_ESSENCE_DESEC_CYCLE_S
                                },
                                grade_perfect: false,
                                target_idx: lone_idx as i8,
                                cost_d: plan.first_cycle_cost_d,
                            };
                        }
                    }
                    let res = (best_v, best_a);
                    self.memo.insert(ek, eh, res, |k| k.hash());
                    return res;
                }
            }
            return (leaf_val, stop_act);
        }
        let ek = ExpKey { st, d };
        let eh = ek.hash();
        if let Some(&res) = self.memo.get(ek, eh) {
            return res;
        }

        let flg_cur = st.flags_union();
        let must_resolve_veil =
            !self.meta.corrupted && !st.is_unique() && (flg_cur & (FLG_VEILED | FLG_FM_VEILED)) != 0;
        let cur_eval = self.eval_q50(&st);
        let mut best_v = if must_resolve_veil {
            f64::NEG_INFINITY
        } else {
            cur_eval
        };
        let mut best_a = stop_act;

        let mut acts = self.scratch_acts.pop().unwrap_or_else(|| Vec::with_capacity(20));
        let filter = crate::orbs::ActionEmitFilter::inner(
            d,
            cur_eval,
            self.allow_inner_hide_2x_side,
            self.inner_rare_essence_mask,
            self.inner_greater_essence_mask,
        );
        crate::orbs::generate_legal_actions_resolved(
            &st,
            &self.meta,
            &self.rpr,
            Some(self.pools),
            &self.caps,
            filter,
            &mut acts,
        );
        let mut pbuf = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
        let mut pbuf2 = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
        let mut trans = self.scratch_trans.pop().unwrap_or_else(|| Vec::with_capacity(64));

        prune_dynamic_actions_with_valuator(
            &st,
            &self.meta,
            self.chaos_c_floor,
            self.rpr.cpd,
            self.pools,
            self.valuator,
            self.finishing_cost_div,
            Some(&mut self.state_eval_cache),
            Some(&mut self.eval_cache),
            &mut self.scratch_feat,
            &mut pbuf,
            &mut pbuf2,
            &mut trans,
            false,
            d >= 2,
            &mut acts,
        );

        for &act in &acts {
            if act.kind == ACT_STOP {
                continue;
            }
            // Exact closed-form Double-Fracture Essence-Desecration Cycle (<15µs, zero recursion!)
            if matches!(
                act.kind,
                ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
            ) {
                let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
                if let Some(plan) = self.eval_essence_desec_cycle(&st, side, false)
                    && plan.p_hit >= 0.02
                    && plan.ce_ev_d > best_v + 1e-6
                {
                    best_v = plan.ce_ev_d;
                    best_a = Action {
                        kind: act.kind,
                        grade_perfect: false,
                        target_idx: plan.lone_idx as i8,
                        cost_d: plan.first_cycle_cost_d,
                    };
                }
                continue;
            }
            let next_d = d - 1;
            // Exact optimal stopping for Omen of Abyssal Echoes over single-roll D_3:
            // EV_echo = sum_{i in D_3} p_i * max(V(i), EV_no_echo) - cost_echo
            // (guaranteed EV_echo + cost_echo >= EV_no_echo for ANY pool & valuator!).
            if act.kind == ACT_UNVEIL_ECHO {
                let no_echo_act = Action {
                    kind: ACT_UNVEIL_NO_ECHO,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: 0.0,
                };
                self.transitions_cached(&st, &no_echo_act, &mut pbuf, &mut pbuf2, &mut trans);
                if trans.is_empty() {
                    continue;
                }
                let echo_max_rec = if next_d == 0 {
                    0usize
                } else if d >= 3 {
                    3usize
                } else if d >= 2 {
                    if trans.len() > 16 || st.len <= 2 { 3usize } else { 4usize }
                } else {
                    trans.len()
                };
                if echo_max_rec > 0 && trans.len() > echo_max_rec {
                    trans.sort_by(|a, b| {
                        state_chase_priority(&b.1)
                            .cmp(&state_chase_priority(&a.1))
                            .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                    });
                }
                let mut d3_stack = [(0.0f64, 0.0f64); 64];
                let mut d3_len = 0usize;
                let mut d3_overflow: Vec<(f64, f64)> = Vec::new();
                let mut ev_no_echo = 0.0f64;
                for (i, &(pr, ns)) in trans.iter().enumerate() {
                    let sv = if next_d == 0 || i >= echo_max_rec {
                        if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                            self.solve(ns, 0).0
                        } else {
                            self.eval_q50(&ns)
                        }
                    } else {
                        self.solve(ns, next_d).0
                    };
                    if d3_overflow.is_empty() && d3_len < d3_stack.len() {
                        d3_stack[d3_len] = (pr, sv);
                        d3_len += 1;
                    } else {
                        if d3_overflow.is_empty() {
                            d3_overflow.extend_from_slice(&d3_stack[..d3_len]);
                        }
                        d3_overflow.push((pr, sv));
                    }
                    ev_no_echo += pr * sv;
                }
                let mut ev = -act.cost_d;
                let d3_slice: &[(f64, f64)] = if d3_overflow.is_empty() {
                    &d3_stack[..d3_len]
                } else {
                    &d3_overflow[..]
                };
                for &(pr, sv) in d3_slice {
                    ev += pr * sv.max(ev_no_echo);
                }
                if ev > best_v + 1e-6 {
                    best_v = ev;
                    best_a = act;
                }
                continue;
            }
            self.transitions_cached(&st, &act, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                continue;
            }
            let is_hide_2x = matches!(act.kind, ACT_HIDE_2X_P | ACT_HIDE_2X_S);
            let eff_next_d = if is_hide_2x {
                // 2x Forgemark reveals & fractures 2 mods immediately; leaf O(1) Essence-Desec Cycle
                // captures its exact continuation without expanding 80 subtrees at inner nodes!
                0
            } else {
                next_d
            };
            let mut ev = -act.cost_d;
            if eff_next_d == 0 {
                for &(pr, ns) in &trans {
                    let sv = if is_hide_2x {
                        self.eval_leaf_with_cycle(&ns)
                    } else if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                        self.solve(ns, 0).0
                    } else {
                        self.eval_q50(&ns)
                    };
                    ev += pr * sv;
                }
            } else {
                // Keep exact probabilities across ALL outcomes: recurse into the top-K highest-leverage
                // branches and value the remaining tail at exact terminal `eval_leaf_with_cycle`
                // (never renormalizing surviving probabilities to 1.0).
                let is_inner_exalt = matches!(
                    act.kind,
                    ACT_EXALT_P | ACT_EXALT_S | ACT_EXALT_P2 | ACT_EXALT_S2
                );
                let max_rec = if d >= 3 {
                    if is_inner_exalt { 16 } else { 3 }
                } else if d == 2
                    && st.is_magic()
                    && matches!(act.kind, ACT_REGAL | ACT_G_ESSENCE)
                {
                    // Symmetric lookahead with root REGAL/G_ESSENCE: full expansion on compact pools
                    // (e.g. Helmet <= 12 outcomes, preserving exact Magic Augment vs Regal symmetry)
                    // while capping wide 35-45 outcome Jewellery/Weapon pools chase-first so
                    // Normal->Transmute->Regal and Magic->Augment->Regal stay <85ms p95.
                    if self.root_is_normal {
                        trans.len().min(6)
                    } else if trans.len() <= 22 {
                        trans.len()
                    } else {
                        12
                    }
                } else if d >= 2 {
                    if is_inner_exalt && trans.len() <= 16 {
                        6
                    } else if trans.len() > 16 || st.len <= 2 {
                        3
                    } else {
                        4
                    }
                } else {
                    trans.len()
                };
                if trans.len() > max_rec {
                    if is_inner_exalt && d >= 3 {
                        // Hybrid chase + bulk-mass selection for deep inner Exalts:
                        // keep top-3 chase jackpots (e.g. 9% Flat ES) first, then highest-probability
                        // outcomes so BOTH jackpot lines AND bulk `2x Exalt S -> Horror -> Rib` lines
                        // are accurately evaluated!
                        trans.sort_by(|a, b| {
                            state_chase_priority(&b.1)
                                .cmp(&state_chase_priority(&a.1))
                                .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                        });
                        let k_chase = 3usize.min(max_rec);
                        trans[k_chase..].sort_by(|a, b| {
                            b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal)
                        });
                    } else {
                        trans.sort_by(|a, b| {
                            state_chase_priority(&b.1)
                                .cmp(&state_chase_priority(&a.1))
                                .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                        });
                    }
                }
                for (i, &(pr, ns)) in trans.iter().enumerate() {
                    let sv = if i < max_rec {
                        self.solve(ns, eff_next_d).0
                    } else if is_hide_2x {
                        self.eval_leaf_with_cycle(&ns)
                    } else if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                        self.solve(ns, 0).0
                    } else {
                        self.eval_q50(&ns)
                    };
                    ev += pr * sv;
                }
            }
            if ev > best_v + 1e-6 {
                best_v = ev;
                best_a = act;
            }
        }

        self.scratch_acts.push(acts);
        self.scratch_pbuf.push(pbuf);
        self.scratch_pbuf.push(pbuf2);
        self.scratch_trans.push(trans);

        if !best_v.is_finite() {
            best_v = cur_eval;
            best_a = stop_act;
        }
        self.memo.insert(ek, eh, (best_v, best_a), |k| k.hash());
        (best_v, best_a)
    }
}

/// Exact undiscounted Pandora's Box / optimal-stopping fixed point for repeatable Chaos Spam
/// using effective per-click cost `eff_cost_d = cost_d + click_friction_d`:
/// solves `V* = (sum_{i <= k} p_i * v_i - eff_cost_d) / sum_{i <= k} p_i` in `O(K log K)`
/// (same exact optimal-stopping math as `eval_essence_desec_cycle`, with zero arbitrary `gamma`).
fn chaos_spam_bellman_ev(
    outcomes: &[(f64, f64)],
    cost_d: f64,
    click_friction_d: f64,
    fallback_ev: f64,
) -> f64 {
    let mut sorted: Vec<(f64, f64)> = outcomes.to_vec();
    sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    let eff_cost_d = (cost_d + click_friction_d.max(0.0)).max(1e-6);
    let mut best_v = fallback_ev;
    let mut sum_p = 0.0f64;
    let mut sum_pv = 0.0f64;
    for &(p, v) in &sorted {
        if p <= 0.0 {
            continue;
        }
        sum_p += p;
        sum_pv += p * v;
        if sum_p >= 1e-6 {
            let cand = (sum_pv - eff_cost_d) / sum_p;
            if v > cand && cand > best_v {
                best_v = cand;
            }
        }
    }
    best_v
}

/// Sort ranked lines descending by EV with deterministic, strictly transitive tie-breaking
/// governed by [`SolverRiskConfig`] scaled by `cpd` (zero hardcoded Divine thresholds or item-specific hacks).
fn sort_ranked_lines_with_tie_break(
    ranked: &mut [RawRankedLine],
    root_unfrac_undesec: bool,
    risk: SolverRiskConfig,
    cpd: f64,
) {
    if ranked.len() <= 1 {
        return;
    }
    let tie_prio = |kind: &str| -> u8 {
        if kind == "UNVEIL_NO_ECHO" {
            return 0;
        }
        if root_unfrac_undesec {
            match kind {
                "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => 1,
                "ESSENCE_RARE" | "HORROR" => 2,
                "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" => 3,
                "HIDE_35" | "HIDE_50" | "HIDE_1" | "HIDE_2X_P" => 4,
                "EXALT_S2" | "EXALT_P2" | "EXALT_S" | "EXALT_P" => 5,
                "STOP" => 6,
                "HIDE_S_35" | "HIDE_S_50" | "HIDE_S_1" | "HIDE_2X_S" => 7,
                "ELDRA" => 8,
                _ => 9,
            }
        } else {
            match kind {
                "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => 1,
                "ESSENCE_RARE" | "HORROR" => 2,
                "HIDE_35" | "HIDE_50" | "HIDE_1" | "HIDE_2X_P" => 3,
                "EXALT_S2" | "EXALT_P2" | "EXALT_S" | "EXALT_P" | "RIB_P" | "RIB_S"
                | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" => 4,
                "STOP" => 5,
                "HIDE_S_35" | "HIDE_S_50" | "HIDE_S_1" | "HIDE_2X_S" => 6,
                "ELDRA" => 7,
                _ => 8,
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

    let min_gain_d = risk.min_actionable_gain_div(cpd);
    let tie_band_d = risk.tie_band_div(cpd);

    // 2. Never break a tie in favor of paid gambling over STOP; if STOP is within `min_actionable_gain_div`
    //    of the best EV, prefer selling cleanly over risking a finished item for sub-noise variance.
    //    Exception: FREE (0.00d cost) `UNVEIL_NO_ECHO` on a pending veiled mod strictly dominates `STOP`
    //    whenever its EV >= STOP (non-destructive free option value — never sell an unrevealed veil!).
    let best_ev = ranked[0].ev_d;
    if ranked[0].kind != "UNVEIL_NO_ECHO"
        && let Some(stop_idx) = ranked.iter().position(|l| l.kind == "STOP")
        && best_ev - ranked[stop_idx].ev_d <= min_gain_d
    {
        if stop_idx > 0 {
            ranked[..=stop_idx].rotate_right(1);
        }
        return;
    }

    // 3. Break tight top-band commutative/risk ties within `tie_band_div`.
    let mut best_idx = 0usize;
    let mut best_prio = tie_prio(&ranked[0].kind);
    for (i, line) in ranked.iter().enumerate().skip(1) {
        if best_ev - line.ev_d > tie_band_d {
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
    let risk = SolverRiskConfig::default();
    let eff_cpd = pr.effective_cpd();
    let min_gain_d = risk.min_actionable_gain_div(eff_cpd);
    let click_friction_d = risk.click_friction_div(eff_cpd);
    let finishing_cost_div = compute_finishing_cost_for_state(&root, &meta, pr).total_div;
    let mut astrid_probe = root;
    astrid_probe.astrid_socketed = true;
    let finishing_cost_astrid_div = compute_finishing_cost_for_state(&astrid_probe, &meta, pr).total_div;
    let finishing_cost_breach_div = if meta.slot_id == SLOT_RING {
        let breach_probe = if root.has_crafted_chase() {
            root
        } else {
            root.with_added(pack_mod(
                0,
                FAM_CRAFTED_CHASE,
                1,
                1,
                20,
                FLG_CRAFTED | FLG_FRAC,
            ))
        };
        compute_finishing_cost_for_state(&breach_probe, &meta, pr).total_div
    } else {
        finishing_cost_div
    };
    let (root_p_cnt_init, root_s_cnt_init) = root.count_ps();
    let (root_max_p_init, root_max_s_init) = meta.max_ps();
    let root_caps_init = resolve_caps(&meta, Some(pools));
    let root_clean_unfrac_init = root.is_rare()
        && !meta.corrupted
        && !meta.fractured_item
        && (root.flags_union() & (FLG_FRAC | FLG_DESEC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED))
            == 0;
    let allow_inner_hide_2x_side = if root_clean_unfrac_init {
        if root_p_cnt_init == root_max_p_init
            && root_s_cnt_init == root_max_s_init.saturating_sub(1)
            && !root_caps_init.cycle_essences[1].is_empty()
        {
            Some(1u8)
        } else if root_s_cnt_init == root_max_s_init
            && root_p_cnt_init == root_max_p_init.saturating_sub(1)
            && !root_caps_init.cycle_essences[0].is_empty()
        {
            Some(0u8)
        } else {
            None
        }
    } else {
        None
    };
    let rpr = crate::orbs::ResolvedPrices::resolve(&meta, pr, &root_caps_init);
    let chaos_c_floor = rpr.chaos.unwrap_or(1.0);
    let mut eng = ExpectimaxEngine {
        meta,
        pr,
        rpr,
        caps: root_caps_init,
        pools,
        valuator,
        risk,
        finishing_cost_div,
        finishing_cost_astrid_div,
        finishing_cost_breach_div,
        chaos_c_floor,
        root_is_normal: root.is_normal(),
        allow_inner_hide_2x_side,
        inner_rare_essence_mask: u128::MAX,
        inner_greater_essence_mask: u128::MAX,
        state_eval_cache: FastMap::with_capacity(8192, CraftState::empty().with_rarity(255), 0.0),
        eval_cache: FastMap::with_capacity(8192, (u64::MAX, u64::MAX), 0.0),
        unveil_cache: HashMap::with_capacity(32),
        memo: FastMap::with_capacity(
            16384,
            ExpKey {
                st: CraftState::empty(),
                d: 255,
            },
            (0.0, Action::stop()),
        ),
        scratch_acts: Vec::with_capacity(6),
        scratch_pbuf: Vec::with_capacity(12),
        scratch_trans: Vec::with_capacity(6),
        scratch_feat: [0.0f64; MAX_SLOT_FEATURES],
        scratch_unveil_buf: Vec::with_capacity(28),
        scratch_cycle_scored: Vec::with_capacity(28),
        scratch_tok_val_cache: Vec::with_capacity(28),
    };

    let (cur_q30, cur_q50) = eval_terminal_net_with_valuator(&root, &meta, valuator, pr);
    let cur_val = cur_q50;

    let mut root_acts = Vec::with_capacity(28);
    crate::orbs::generate_legal_actions_resolved(
        &root,
        &meta,
        &eng.rpr,
        Some(pools),
        &eng.caps,
        crate::orbs::ActionEmitFilter::root(),
        &mut root_acts,
    );
    let root_rare_ess_before = root_acts
        .iter()
        .filter(|a| {
            matches!(
                a.kind,
                ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S
            )
        })
        .count();
    let root_greater_ess_before = root_acts
        .iter()
        .filter(|a| a.kind == ACT_G_ESSENCE)
        .count();
    let mut root_pbuf = Vec::with_capacity(28);
    let mut root_pbuf2 = Vec::with_capacity(28);
    let mut root_trans = Vec::with_capacity(16);
    prune_dynamic_actions_with_valuator(
        &root,
        &meta,
        eng.chaos_c_floor,
        eng.rpr.cpd,
        pools,
        valuator,
        finishing_cost_div,
        Some(&mut eng.state_eval_cache),
        Some(&mut eng.eval_cache),
        &mut eng.scratch_feat,
        &mut root_pbuf,
        &mut root_pbuf2,
        &mut root_trans,
        true,
        true,
        &mut root_acts,
    );
    // Restrict inner nodes to top-4 slot-relevant Perfect/Alloy Essences and top-4 Greater Essences
    // across ALL root rarities (Normal, Magic, and Rare), preventing 15-22x redundant inner Essence
    // evaluations at `d == 1` Rare leaves reached from Normal/Magic starts.
    if root_rare_ess_before > 4 {
        let mut mask = 0u128;
        let mut kept = 0usize;
        for a in &root_acts {
            if matches!(
                a.kind,
                ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S
            ) {
                let idx = a.target_idx.max(0) as u32;
                let is_anchor = pools
                    .caps
                    .essences
                    .get(idx as usize)
                    .is_some_and(|e| e.fam == FAM_HORROR || e.is_alloy);
                if idx < 128 && (kept < 4 || is_anchor) {
                    mask |= 1u128 << idx;
                    kept += 1;
                }
            }
        }
        // Retain opposite-side chase/Horror anchor essences (e.g. `Essence of Horror` on `S1/3 [Frac]`
        // Gloves/Boots) when that side had 0 unfractured mods at root and was absent from `root_acts`,
        // without leaking pruned dead Alloys back into inner nodes on full 3P/3S weapons!
        let (_, r_unfrac_p, _) = crate::orbs::select_remove_indices(
            &root,
            crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Prefix),
        );
        let (_, r_unfrac_s, _) = crate::orbs::select_remove_indices(
            &root,
            crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Suffix),
        );
        if r_unfrac_p == 0 || r_unfrac_s == 0 {
            for (idx, e) in resolve_caps(&meta, Some(pools)).essences.iter().enumerate() {
                let missing_side = (e.side == 0 && r_unfrac_p == 0) || (e.side == 1 && r_unfrac_s == 0);
                if idx < 128
                    && e.is_perfect
                    && missing_side
                    && (e.fam == FAM_HORROR || is_chase_family(e.fam))
                {
                    mask |= 1u128 << (idx as u32);
                }
            }
        }
        if mask != 0 {
            eng.inner_rare_essence_mask = mask;
        }
    } else if root.is_normal() || root.is_magic() {
        let caps = resolve_caps(&meta, Some(pools));
        let mut scored: Vec<(usize, f64, bool)> = Vec::new();
        let probe_rare = if root.is_magic() {
            root.as_rare()
        } else {
            CraftState::empty().as_rare()
        };
        let cpd = pr.effective_cpd();
        for (idx, e) in caps.essences.iter().enumerate() {
            if e.is_greater || idx >= 128 {
                continue;
            }
            let Some(cost_c) = pr.price_chaos(&e.name) else {
                continue;
            };
            let tok = pack_mod(e.side, e.fam, e.tier, e.ilvl, e.val, FLG_CRAFTED);
            let sc = eng.eval_q50(&probe_rare.with_added(tok)) - (cost_c / cpd);
            scored.push((idx, sc, e.fam == FAM_HORROR || e.is_alloy));
        }
        if scored.len() > 4 {
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
            let mut mask = 0u128;
            for (rank, &(idx, _, is_anchor)) in scored.iter().enumerate() {
                if rank < 4 || is_anchor {
                    mask |= 1u128 << (idx as u32);
                }
            }
            if mask != 0 {
                eng.inner_rare_essence_mask = mask;
            }
        }
    }
    if root_greater_ess_before > 4 {
        let mut mask = 0u128;
        let mut kept = 0usize;
        for a in &root_acts {
            if a.kind == ACT_G_ESSENCE {
                let idx = a.target_idx.max(0) as u32;
                if idx < 128 && kept < 4 {
                    mask |= 1u128 << idx;
                    kept += 1;
                }
            }
        }
        if mask != 0 {
            eng.inner_greater_essence_mask = mask;
        }
    } else if root.is_normal() {
        let caps = resolve_caps(&meta, Some(pools));
        let mut scored: Vec<(usize, f64)> = Vec::new();
        let probe_rare = CraftState::empty().as_rare();
        let cpd = pr.effective_cpd();
        for (idx, e) in caps.essences.iter().enumerate() {
            if !e.is_greater || idx >= 128 {
                continue;
            }
            let Some(cost_c) = pr.price_chaos(&e.name) else {
                continue;
            };
            let tok = pack_mod(e.side, e.fam, e.tier, e.ilvl, e.val, 0);
            let sc = eng.eval_q50(&probe_rare.with_added(tok)) - (cost_c / cpd);
            scored.push((idx, sc));
        }
        if scored.len() > 4 {
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
            let mut mask = 0u128;
            for &(idx, _) in scored.iter().take(4) {
                mask |= 1u128 << (idx as u32);
            }
            if mask != 0 {
                eng.inner_greater_essence_mask = mask;
            }
        }
    }

    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(64);
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(root_acts.len());

    let (root_p_cnt, root_s_cnt) = root.count_ps();
    let (root_max_p, root_max_s) = meta.max_ps();
    let root_caps = resolve_caps(&meta, Some(pools));
    let root_flg_pre = root.flags_union();
    let root_clean_unfrac = !meta.fractured_item
        && (root_flg_pre & (FLG_FRAC | FLG_DESEC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0;
    let slot_has_horror = !root.has_horror()
        && root_caps
            .essences
            .iter()
            .any(|e| e.is_perfect && e.fam == FAM_HORROR);
    let has_root_suffix_essence = root_acts.iter().any(|a| {
        a.kind == ACT_ESSENCE_RARE
            && root_caps
                .essences
                .get(a.target_idx.max(0) as usize)
                .is_some_and(|e| e.side == 1)
    });
    let has_root_prefix_essence = root_acts.iter().any(|a| {
        a.kind == ACT_ESSENCE_RARE
            && root_caps
                .essences
                .get(a.target_idx.max(0) as usize)
                .is_some_and(|e| e.side == 0)
    });
    let (_, root_unfrac_p, _) = crate::orbs::select_remove_indices(
        &root,
        crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Prefix),
    );
    let (_, root_unfrac_s, _) = crate::orbs::select_remove_indices(
        &root,
        crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Suffix),
    );
    // Filling a `2/3` (or `1/3` via 2x Exalt) side unlocks:
    // 1. `0-Omen Perfect/Corrupted Essence -> 0-Omen Bone -> Unveil` (saving Crystallisation & Necromancy), AND
    // 2. Clean `2x Forgemark -> Reveal -> 5c Essence-Desecration Cycle` (e.g. `P3/3 S2/3` or `P2/3 S3/3`).
    // Giving these cheap side-fill prep steps `root_next_d = 3` avoids prep-step depth starvation.
    let is_essence_fill_prep = |act: Action| -> bool {
        if !root.is_rare() || meta.corrupted || depth < 3 {
            return false;
        }
        let ess_fill = (act.kind == ACT_EXALT_S
            && root_s_cnt == root_max_s.saturating_sub(1)
            && (slot_has_horror || (has_root_suffix_essence && root_p_cnt < root_max_p)))
            || (act.kind == ACT_EXALT_S2
                && root_s_cnt == root_max_s.saturating_sub(2)
                && slot_has_horror)
            || (act.kind == ACT_EXALT_P
                && root_p_cnt == root_max_p.saturating_sub(1)
                && has_root_prefix_essence
                && root_s_cnt < root_max_s);
        let cycle_fill = root_clean_unfrac
            && ((act.kind == ACT_EXALT_S
                && root_s_cnt == root_max_s.saturating_sub(1)
                && root_p_cnt == root_max_p
                && !root_caps.cycle_essences[1].is_empty())
                || (act.kind == ACT_EXALT_P
                    && root_p_cnt == root_max_p.saturating_sub(1)
                    && root_s_cnt == root_max_s
                    && !root_caps.cycle_essences[0].is_empty()));
        ess_fill || cycle_fill
    };
    // Surgical 1-sided Annul (e.g. `0` removable Suffixes + `2-3` removable Prefixes on a Fractured
    // item): has only 2-3 outcomes and can open a prefix/suffix slot for `2x Exalt -> Horror -> Rib -> Unveil`,
    // which needs `root_next_d = 3` (4-ply total) and must not be truncated by Pass-1 root-beam screening.
    let is_surgical_annul_prep = |act: Action| -> bool {
        act.kind == ACT_ANNUL
            && root.is_rare()
            && !meta.corrupted
            && depth >= 3
            && (root_unfrac_p == 0 || root_unfrac_s == 0)
            && (root_unfrac_p + root_unfrac_s) <= 3
    };

    // 2-Pass Iterative Deepening Root Beam for `depth >= 3`:
    // Screen all root actions quickly at `child_d = 1` (2-ply total, warming `eval_cache`, `unveil_cache`,
    // and `memo`), then promote top contenders to full `depth = 3/4` search. Hopeless -3d..-7d
    // gambles keep their honest 2-ply EV without burning 150ms on dead 3/4-ply subtrees.
    let use_root_beam = depth >= 3 && root_acts.len() > 8;
    let mut promote_depth: Vec<u8> = vec![depth.saturating_sub(1); root_acts.len()];
    let mut skip_dominated_root: Vec<bool> = vec![false; root_acts.len()];
    if use_root_beam {
        let mut screen_scores: Vec<(usize, f64)> = Vec::with_capacity(root_acts.len());
        let mut best_screen = cur_val;
        for (idx, act) in root_acts.iter().enumerate() {
            if act.kind == ACT_STOP {
                screen_scores.push((idx, cur_val));
                continue;
            }
            if matches!(
                act.kind,
                ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
            ) {
                let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
                let sev = eng
                    .eval_essence_desec_cycle(&root, side, false)
                    .filter(|p| p.p_hit >= 0.02 && p.ce_ev_d > cur_val + min_gain_d)
                    .map_or(f64::NEG_INFINITY, |p| p.ce_ev_d);
                if sev > best_screen {
                    best_screen = sev;
                }
                screen_scores.push((idx, sev));
                continue;
            }
            eng.transitions_cached(&root, act, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                screen_scores.push((idx, f64::NEG_INFINITY));
                continue;
            }
            // Fast screen pass: 1-ply (`d=0`) for wide/expensive surgical gambles and wide Exalt/Catalyst
            // tails, and 2-ply (`d=1`) for compact multi-step lines (<= 10 outcomes, plus top-8 of wider
            // lines) so screening takes <10ms while spotting every multi-step contender accurately.
            let screen_d = if matches!(
                act.kind,
                ACT_VOID_FLUX
                    | ACT_BLAZING_FLUX
                    | ACT_CHILLING_FLUX
                    | ACT_CRACKLING_FLUX
                    | ACT_WHITTLE_G
                    | ACT_WHITTLE_P
                    | ACT_ERASURE_P
                    | ACT_ERASURE_S
                    | ACT_WHITTLE_ERASURE_P
                    | ACT_WHITTLE_ERASURE_S
                    | ACT_FRACTURE
                    | ACT_HIDE_2X_P
                    | ACT_HIDE_2X_S
            ) {
                0
            } else {
                1
            };
            let screen_rec = if screen_d >= 1 && trans.len() > 8 {
                trans.sort_by(|a, b| {
                    state_chase_priority(&b.1)
                        .cmp(&state_chase_priority(&a.1))
                        .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                });
                8usize
            } else {
                trans.len()
            };
            let mut sev = -act.cost_d;
            for (ti, &(p, ns)) in trans.iter().enumerate() {
                let sv = if ti < screen_rec {
                    eng.solve(ns, screen_d).0
                } else {
                    eng.solve(ns, 0).0
                };
                sev += p * sv;
            }
            if sev > best_screen {
                best_screen = sev;
            }
            screen_scores.push((idx, sev));
        }
        promote_depth.fill(1);
        let mut sorted = screen_scores.clone();
        sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        let band_d3 = (best_screen.max(cur_val) * 0.20).clamp(0.15, 2.5);
        let full_d = depth.saturating_sub(1);
        let d3_cap = full_d.min(2);
        // Promote top 5 + contention band to at least depth-3 (`child_d = 2`)
        for (rank, &(idx, sc)) in sorted.iter().enumerate() {
            if rank < 5 || (best_screen - sc) <= band_d3 {
                promote_depth[idx] = promote_depth[idx].max(d3_cap);
            }
        }
        // For depth-4 (`full_d >= 3`), promote ONLY contenders within `band_d4`
        // (stop promoting `-5d` dead buckets to full `child_d = 3`!).
        let band_d4 = (best_screen.max(cur_val) * 0.15).clamp(0.25, 1.5);
        let bucket_band_d4 = (best_screen.max(cur_val) * 0.08).clamp(0.20, 1.0);
        let mut seen_core_bucket = [false; 8];
        for (rank, &(idx, sc)) in sorted.iter().enumerate() {
            if !sc.is_finite() {
                continue;
            }
            let gap = best_screen - sc;
            let act = root_acts[idx];
            if depth >= 4
                && rank < 3
                && gap <= band_d4
                && (!matches!(act.kind, ACT_HIDE_50 | ACT_HIDE_S_50) || gap <= 0.40)
            {
                promote_depth[idx] = full_d;
            }
            let bucket = match act.kind {
                ACT_STOP => Some(0),
                ACT_ESSENCE_RARE
                    | ACT_ESSENCE_RARE_CROSS_P
                    | ACT_ESSENCE_RARE_CROSS_S
                    | ACT_G_ESSENCE
                    | ACT_SOCKET_ASTRID => Some(1),
                ACT_RIB_P | ACT_ANCIENT_RIB_P => Some(2),
                ACT_RIB_S | ACT_ANCIENT_RIB_S => Some(3),
                ACT_LORD_DESEC => Some(4),
                ACT_HIDE_1
                    | ACT_HIDE_35
                    | ACT_HIDE_50
                    | ACT_HIDE_S_1
                    | ACT_HIDE_S_35
                    | ACT_HIDE_S_50
                    | ACT_ELDRA => Some(5),
                ACT_EXALT_P | ACT_EXALT_P2 => Some(6),
                ACT_EXALT_S | ACT_EXALT_S2 => Some(7),
                _ => None,
            };
            if let Some(b) = bucket
                && !seen_core_bucket[b]
            {
                seen_core_bucket[b] = true;
                if gap <= bucket_band_d4 {
                    promote_depth[idx] = promote_depth[idx].max(full_d);
                } else if gap <= band_d3 {
                    promote_depth[idx] = promote_depth[idx].max(d3_cap);
                }
            }
        }
        // Always promote cheap side-filling Exalt prep and surgical 1-sided Annul prep past Pass-1
        // screening so multi-step continuations (`Exalt -> 2x Hide -> 5c Cycle`, `Exalt -> 0-Omen Horror -> Rib`,
        // `Annul -> 2x Exalt -> 0-Omen Horror -> Rib`) compete fairly without depth starvation.
        for (i, &a) in root_acts.iter().enumerate() {
            if (is_essence_fill_prep(a) && !a.grade_perfect) || is_surgical_annul_prep(a) {
                promote_depth[i] = promote_depth[i].max(3);
            }
        }
        // Promote only the top-ranked `ACT_HIDE_2X_P` and `ACT_HIDE_2X_S` pair to `d=1` (`promote_depth = 1`),
        // keeping clearly dominated alternate pairs at their exact `d=0` (with O(1) Cycle) EV so 6-pair
        // clean 3P/3S weapons stay well under 75ms!
        for k2x in [ACT_HIDE_2X_P, ACT_HIDE_2X_S] {
            for gp in [false, true] {
                let best_i = root_acts
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.kind == k2x && a.grade_perfect == gp)
                    .max_by(|&(i, _), &(j, _)| {
                        screen_scores[i]
                            .1
                            .partial_cmp(&screen_scores[j].1)
                            .unwrap_or(Ordering::Equal)
                    })
                    .map(|(i, _)| i);
                if let Some(bi) = best_i {
                    let best_sc = screen_scores[bi].1;
                    for (i, a) in root_acts.iter().enumerate() {
                        if a.kind == k2x && a.grade_perfect == gp && i != bi {
                            promote_depth[i] = 0;
                            if best_sc.is_finite() && (best_sc - screen_scores[i].1) > 0.50 {
                                skip_dominated_root[i] = true;
                            }
                        }
                    }
                }
            }
        }
        // Keep Forgemark tier siblings (`HIDE_1/35/50` and `HIDE_S_1/35/50`) at identical depth
        // up to `d3_cap` (`d=2`), so Undying Hide / Sovereign Iron (i50+) preserves exact gross-EV
        // tier dominance over i35+ without triggering expensive `d=3` (Depth-4) trees on `-4d` losers.
        for group in [
            [ACT_HIDE_1, ACT_HIDE_35, ACT_HIDE_50],
            [ACT_HIDE_S_1, ACT_HIDE_S_35, ACT_HIDE_S_50],
        ] {
            let max_d_g = root_acts
                .iter()
                .enumerate()
                .filter(|(_, a)| group.contains(&a.kind))
                .map(|(i, _)| promote_depth[i])
                .max()
                .unwrap_or(1)
                .min(d3_cap);
            if max_d_g > 1 {
                for (i, a) in root_acts.iter().enumerate() {
                    if group.contains(&a.kind)
                        && (depth <= 3 || !matches!(a.kind, ACT_HIDE_50 | ACT_HIDE_S_50))
                    {
                        promote_depth[i] = promote_depth[i].max(max_d_g);
                    }
                }
            }
        }
        // Keep competitive Greater vs Perfect Exalt sibling grades at identical depth (zero asymmetric bias),
        // without promoting hopeless -1.5d Perfect Exalts on 0.2d bases.
        let sib_band = (best_screen.max(cur_val) * 0.25).clamp(0.25, 1.0);
        for k in [ACT_EXALT_P, ACT_EXALT_S, ACT_EXALT_P2, ACT_EXALT_S2] {
            let max_d_k = root_acts
                .iter()
                .enumerate()
                .filter(|(_, a)| a.kind == k)
                .map(|(i, _)| promote_depth[i])
                .max()
                .unwrap_or(1);
            if max_d_k > 1 {
                for (i, a) in root_acts.iter().enumerate() {
                    if a.kind == k && (best_screen - screen_scores[i].1) <= sib_band {
                        promote_depth[i] = promote_depth[i].max(max_d_k);
                    }
                }
            }
        }
    }

    let mut downsides_by_key: HashMap<(String, String), f64> = HashMap::with_capacity(root_acts.len());
    let mut raw_evs_by_key: HashMap<(String, String), f64> = HashMap::with_capacity(root_acts.len());
    for (act_idx, act) in root_acts.into_iter().enumerate() {
        if skip_dominated_root[act_idx] {
            continue;
        }
        let lbl = action_label_with_pools(&root, &act, &meta, pr, Some(pools));
        let kstr = action_kind_str(act.kind).to_string();
        if act.kind == ACT_STOP {
            ranked.push(stop_ranked_line(lbl, &root, &meta, cur_val, cur_q30, false));
            continue;
        }
        if matches!(
            act.kind,
            ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
        ) {
            let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
            if let Some(plan) = eng.eval_essence_desec_cycle(&root, side, true)
                && plan.p_hit >= 0.02
                && plan.ce_ev_d > cur_val + min_gain_d
            {
                let cyc_lbl = format_essence_desec_cycle_label(&plan, pr.effective_cpd());
                let outs = build_essence_desec_cycle_outcomes(&root, &meta, &plan);
                let cyc_targets = if plan.lone_idx < (root.len as usize) {
                    vec![root.mods[plan.lone_idx]]
                } else {
                    Vec::new()
                };
                // Pass real geometric spend-tail downside into risk calibration (never hardcoded 0.0).
                downsides_by_key.insert((kstr.clone(), cyc_lbl.clone()), plan.std_spend_d);
                raw_evs_by_key.insert((kstr.clone(), cyc_lbl.clone()), plan.ce_ev_d);
                ranked.push(RawRankedLine {
                    action: cyc_lbl,
                    kind: kstr,
                    cost_d: ((plan.first_cycle_cost_d * 10_000.0).round() * 0.0001).max(0.0001),
                    ev_d: (plan.ce_ev_d * 100.0).round() * 0.01,
                    floor_ev_d: None,
                    gain_d: ((plan.ce_ev_d - cur_val) * 100.0).round() * 0.01,
                    exp_total_spend_d: Some((plan.expected_total_spend_d * 100.0).round() * 0.01),
                    std_d: Some((plan.std_spend_d * 100.0).round() * 0.01),
                    outcomes: outs,
                    target_mods: cyc_targets,
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                });
            }
            continue;
        }
        let is_unveil_echo = act.kind == ACT_UNVEIL_ECHO;
        let query_act = if is_unveil_echo {
            Action {
                kind: ACT_UNVEIL_NO_ECHO,
                grade_perfect: false,
                target_idx: -1,
                cost_d: 0.0,
            }
        } else {
            act
        };
        eng.transitions_cached(&root, &query_act, &mut pbuf, &mut pbuf2, &mut trans);
        if trans.is_empty() {
            continue;
        }
        trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
        // Keep root EXALT_P2/S2 snappy without distorting EV
        if depth >= 3 && matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) && trans.len() > 24 {
            prune_states_top_k(&mut trans, 24);
        }
        let full_root_next_d = if matches!(
            act.kind,
            ACT_VOID_FLUX | ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX
        ) {
            // Resistance Flux is a finisher swap (never optimal before Horror/prefix crafting); evaluate 1-step net directly
            0
        } else if matches!(act.kind, ACT_TRANSMUTE | ACT_AUGMENT) {
            // Magic prep step: give Augment/Transmute fair Rare lookahead alongside direct Regal/Essence
            depth.min(3)
        } else if is_essence_fill_prep(act) || is_surgical_annul_prep(act) {
            // Side-fill Exalt prep / surgical 1-sided Annul prep needs 3 post-root plies
            3
        } else if depth >= 2 && matches!(act.kind, ACT_HIDE_2X_P | ACT_HIDE_2X_S) {
            // 2x Forgemark reveals & fractures both mods immediately; 1 post-reveal ply captures
            // optimal follow-up while staying <5ms and preserving Bellman monotonicity.
            1
        } else if (depth >= 3
            && matches!(
                act.kind,
                ACT_WHITTLE_G
                    | ACT_WHITTLE_P
                    | ACT_ERASURE_P
                    | ACT_ERASURE_S
                    | ACT_WHITTLE_ERASURE_P
                    | ACT_WHITTLE_ERASURE_S
                    | ACT_FRACTURE
            ))
            || (depth >= 4
                && !matches!(
                    act.kind,
                    ACT_ESSENCE_RARE
                        | ACT_ESSENCE_RARE_CROSS_P
                        | ACT_ESSENCE_RARE_CROSS_S
                        | ACT_SOCKET_ASTRID
                        | ACT_HIDE_1
                        | ACT_HIDE_S_1
                        | ACT_HIDE_35
                        | ACT_HIDE_S_35
                        | ACT_HIDE_50
                        | ACT_HIDE_S_50
                        | ACT_ELDRA
                        | ACT_RIB_P
                        | ACT_RIB_S
                        | ACT_ANCIENT_RIB_P
                        | ACT_ANCIENT_RIB_S
                        | ACT_LORD_DESEC
                ))
        {
            2
        } else {
            depth.saturating_sub(1)
        };
        let root_next_d = if use_root_beam {
            if act.kind == ACT_SOCKET_ASTRID {
                full_root_next_d.min(2)
            } else {
                full_root_next_d.min(promote_depth[act_idx])
            }
        } else {
            full_root_next_d
        };
        // Keep compact Exalts (<= 24 buckets, e.g. Gloves/Boots/Helmets) 100% full-depth across all buckets so
        // Greater vs Perfect Exalt never suffer asymmetric truncation; cap Depth-4 (`root_next_d >= 3`) at 8
        // and wide (>24-bucket) or multi-outcome Chaos/2x-Exalt/Catalyst tails while preserving chase jackpots first.
        let essence_prep = is_essence_fill_prep(act) || is_surgical_annul_prep(act);
        let max_root_rec = if essence_prep && trans.len() <= 48 {
            // Keep ALL 1-mod Exalt buckets at full `root_next_d = 3` so tail buckets never drop to
            // `d = 1` (which would skip `0-Omen Bone -> Unveil` and lose ~2d of true EV!). Memoized
            // post-Essence states collapse across outcomes so this stays fast (<15ms).
            trans.len()
        } else if essence_prep {
            24usize
        } else if (matches!(act.kind, ACT_HIDE_2X_P | ACT_HIDE_2X_S) && root_next_d >= 1)
            || root_next_d >= 3
        {
            6usize
        } else if root_next_d >= 2 {
            if matches!(
                act.kind,
                ACT_CHAOS_1C
                    | ACT_WHITTLE_G
                    | ACT_WHITTLE_P
                    | ACT_ERASURE_P
                    | ACT_ERASURE_S
                    | ACT_WHITTLE_ERASURE_P
                    | ACT_WHITTLE_ERASURE_S
                    | ACT_FRACTURE
                    | ACT_EXALT_P2
                    | ACT_EXALT_S2
                    | ACT_CATALYSE_P
                    | ACT_CATALYSE_S
            ) || (matches!(
                act.kind,
                ACT_TRANSMUTE | ACT_EXALT_P | ACT_EXALT_S | ACT_UNVEIL_FM
            ) && trans.len() > 12)
            {
                8usize
            } else if matches!(act.kind, ACT_AUGMENT | ACT_REGAL) && trans.len() > 18 {
                10usize
            } else {
                trans.len()
            }
        } else {
            trans.len()
        };
        if trans.len() > max_root_rec {
            if essence_prep {
                // Preserve highest-probability buckets first (including dead filler) so EV is unbiased
                trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
            } else {
                trans.sort_by(|a, b| {
                    state_chase_priority(&b.1)
                        .cmp(&state_chase_priority(&a.1))
                        .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                });
            }
        }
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
        for (ti, &(p, ns)) in trans.iter().enumerate() {
            let eff_child_d = if ti < max_root_rec {
                root_next_d
            } else {
                root_next_d.saturating_sub(1).min(1)
            };
            let (sv, sa) = eng.solve(ns, eff_child_d);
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
                next_steps.push(concise_action_label_with_prices(
                    &ns,
                    &sa,
                    &meta,
                    pr,
                    Some(pools),
                ));
                // Look up dominant 2nd continuation step strictly from already-memoized `eng.memo`
                // (never launching new unmemoized recursive subtrees during report formatting!).
                if eff_child_d >= 1 && (trans.len() <= 8 || p >= 0.03) {
                    eng.transitions_cached(
                        &ns,
                        &sa,
                        &mut step2_pbuf,
                        &mut step2_pbuf2,
                        &mut step2_trans,
                    );
                    if !step2_trans.is_empty() {
                        let d2 = eff_child_d.saturating_sub(1);
                        let mut step2_weights: Vec<(String, f64)> = Vec::new();
                        let mut step2_is_fm_stack_w = 0.0f64;
                        for &(p2, ns2) in &step2_trans {
                            let sa2 = if d2 == 0 {
                                let flg2 = ns2.flags_union();
                                if (flg2 & FLG_VEILED) != 0 {
                                    Action {
                                        kind: ACT_UNVEIL_NO_ECHO,
                                        grade_perfect: false,
                                        target_idx: -1,
                                        cost_d: 0.0,
                                    }
                                } else if (flg2 & FLG_FM_VEILED) != 0 {
                                    Action {
                                        kind: ACT_UNVEIL_FM,
                                        grade_perfect: false,
                                        target_idx: -1,
                                        cost_d: 0.0,
                                    }
                                } else {
                                    Action::stop()
                                }
                            } else {
                                let ek2 = ExpKey { st: ns2, d: d2 };
                                eng.memo
                                    .get(ek2, ek2.hash())
                                    .map(|&(_, a)| a)
                                    .unwrap_or_else(Action::stop)
                            };
                            if sa2.kind != ACT_STOP {
                                if matches!(
                                    sa2.kind,
                                    ACT_HIDE_1
                                        | ACT_HIDE_35
                                        | ACT_HIDE_50
                                        | ACT_HIDE_S_1
                                        | ACT_HIDE_S_35
                                        | ACT_HIDE_S_50
                                        | ACT_ELDRA
                                        | ACT_UPGRADE_FM
                                ) {
                                    step2_is_fm_stack_w += p2;
                                }
                                add_weighted_key(
                                    &mut step2_weights,
                                    concise_action_label_with_prices(
                                        &ns2,
                                        &sa2,
                                        &meta,
                                        pr,
                                        Some(pools),
                                    ),
                                    p2,
                                );
                            }
                        }
                        step2_weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                        if let Some((top2, p2_tot)) = step2_weights.first()
                            && *p2_tot >= 0.20
                        {
                            next_steps.push(top2.clone());
                            // When a 3-veil Forgemark/Bloodvial stack is planned, terminate with Reveal Forgemark!
                            if step2_is_fm_stack_w >= 0.20 && !top2.contains("Reveal Forgemark") {
                                next_steps.push("Reveal Forgemark".to_string());
                            }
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
        // Exact optimal stopping for Omen of Abyssal Echoes over D_3:
        // EV_echo = sum_{i in D_3} p_i * max(V(i), EV_no_echo) - cost_echo
        // with induced post-reroll outcome probabilities matching EV_echo exactly!
        if is_unveil_echo {
            let ev_no_echo: f64 = raw_outs.iter().map(|o| o.prob * o.ev_from_here_d).sum();
            let p_reroll: f64 = raw_outs
                .iter()
                .filter(|o| o.ev_from_here_d < ev_no_echo)
                .map(|o| o.prob)
                .sum();
            ev = -act.cost_d;
            for o in &mut raw_outs {
                let p_eff = if o.ev_from_here_d >= ev_no_echo {
                    o.prob * (1.0 + p_reroll)
                } else {
                    o.prob * p_reroll
                };
                o.prob = p_eff;
                ev += p_eff * o.ev_from_here_d;
            }
        }
        let expected_downside_d: f64 = raw_outs
            .iter()
            .filter(|o| o.ev_from_here_d < cur_val)
            .map(|o| o.prob * (cur_val - o.ev_from_here_d))
            .sum();
        downsides_by_key.insert((kstr.clone(), lbl.clone()), expected_downside_d);
        let (unveil_picks, unveil_pick_hint) =
            compute_unveil_pick_targets(act.kind, &meta, &raw_outs, eff_cpd);
        let outs = summarize_raw_outcomes(&act, cur_val, &meta, raw_outs);
        // Generic stationary-renewal Bellman EV for repeatable un-omened Chaos Spam across ALL slots:
        // applies to fractured 1-unfrac-mod bases, 0-strong-unfrac brick bases, OR unfractured/uncrafted
        // Rare bases sitting right at their clean crafting base floor (zero mod equity lost on misses!).
        let root_flg = root.flags_union();
        let root_floor_d = effective_base_floor_d(&root, &meta, valuator, pr);
        let at_unfrac_base_floor = !meta.fractured_item
            && (root_flg & (FLG_FRAC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0
            && root_floor_d > 0.0
            && cur_val <= root_floor_d + 0.05;
        if act.kind == ACT_CHAOS_1C
            && (crate::orbs::is_repeatable_chaos_base(&root, &meta) || at_unfrac_base_floor)
            && !chaos_pvs.is_empty()
        {
            ev = chaos_spam_bellman_ev(&chaos_pvs, act.cost_d, click_friction_d, ev);
        }
        raw_evs_by_key.insert((kstr.clone(), lbl.clone()), ev);
        let target_mods = action_target_mods(&root, &act, &meta);
        ranked.push(RawRankedLine {
            action: lbl,
            kind: kstr,
            cost_d: if act.cost_d > 0.0 {
                ((act.cost_d * 10_000.0).round() * 0.0001).max(0.0001)
            } else {
                0.0
            },
            ev_d: (ev * 100.0).round() * 0.01,
            floor_ev_d: None,
            gain_d: ((ev - cur_val) * 100.0).round() * 0.01,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: outs,
            target_mods,
            unveil_picks,
            unveil_pick_hint,
        });
    }

    dedup_stacked_forgemark_pairs(&mut ranked, &raw_evs_by_key, &downsides_by_key);
    let root_unfrac_undesec = (root.flags_union() & (FLG_FRAC | FLG_DESEC | FLG_VEILED)) == 0;
    sort_ranked_lines_with_tie_break(&mut ranked, root_unfrac_undesec, risk, eff_cpd);
    // Risk / Brick-Downside Calibration:
    // Promote STOP ahead of risky gambles (`expected_downside_d > 0.25`) unless
    // `gain_d > max(min_gain_d, 0.015 * cur_val, 0.08 * expected_downside_d)`.
    // Zero-downside open-slot moves (`expected_downside_d <= 0.25`) stay unaffected!
    if let Some(stop_idx) = ranked.iter().position(|l| l.kind == "STOP")
        && stop_idx > 0
    {
        let mut keep_above = Vec::with_capacity(stop_idx);
        let mut demote_below = Vec::new();
        let tail = ranked.split_off(stop_idx);
        let mut tail_iter = tail.into_iter();
        let stop_line = tail_iter.next().unwrap();
        for line in ranked {
            let ds = downsides_by_key
                .get(&(line.kind.clone(), line.action.clone()))
                .copied()
                .unwrap_or(0.0);
            let min_req_gain = min_gain_d.max(0.015 * cur_val).max(0.08 * ds);
            if ds > 0.25 && line.gain_d <= min_req_gain && line.kind != "UNVEIL_NO_ECHO" {
                demote_below.push(line);
            } else {
                keep_above.push(line);
            }
        }
        ranked = keep_above;
        ranked.push(stop_line);
        ranked.extend(demote_below);
        ranked.extend(tail_iter);
    }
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
    pools: &'a ModPools,
    bank: Option<&'a GbdtBank>,
    act_ctx: MdpActionCtx<'a>,
    memo: FastMap<ExpKey, f64>,
    scratch: MdpScratch,
    scratch_acts: Vec<Vec<Action>>,
    scratch_trans: Vec<Vec<(f64, CraftState)>>,
    nodes_left: usize,
}

impl<'a> MdpFrontierExpectimax<'a> {
    #[inline]
    fn eval_q50(&mut self, st: &CraftState) -> f64 {
        let sh = st.fx_hash();
        if let Some(&v) = self.act_ctx.state_eval_cache.get(*st, sh) {
            return v;
        }
        let (fh, len) =
            eval_feature_hash_and_vec(st, &self.meta, false, &mut self.act_ctx.feat_buf);
        let p50 = if let Some(&v) = self.act_ctx.eval_cache.get(fh, fh.0) {
            v
        } else {
            let val = GbdtValuator(self.bank);
            let raw_q50 =
                val.eval_q50_with_features(st, &self.meta, &self.act_ctx.feat_buf, len);
            let floor = effective_base_floor_d_fast(
                st,
                &self.meta,
                &val,
                self.act_ctx.chaos_c,
                self.act_ctx.rpr.cpd,
            );
            let net = ((raw_q50 - self.act_ctx.finishing_cost_div)
                .max(floor)
                .max(0.0)
                * 100.0)
                .round()
                * 0.01;
            self.act_ctx.eval_cache.insert(fh, fh.0, net, |k| k.0);
            net
        };
        self.act_ctx
            .state_eval_cache
            .insert(*st, sh, p50, |k| k.fx_hash());
        p50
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
        let mut acts = self
            .scratch_acts
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(20));
        mdp_legal_actions(
            &st,
            &self.meta,
            self.pools,
            self.bank,
            false,
            &mut self.act_ctx,
            &mut acts,
        );
        let mut trans = self
            .scratch_trans
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(32));

        for &act in &acts {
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
        self.scratch_acts.push(acts);
        self.scratch_trans.push(trans);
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
    let mut act_ctx = MdpActionCtx::new(&meta, pr, pools);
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
        mdp_legal_actions(&st, &meta, pools, bank, sid == 0, &mut act_ctx, &mut acts);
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
            pools,
            bank,
            act_ctx,
            memo: FastMap::with_capacity(
                16384,
                ExpKey {
                    st: CraftState::empty(),
                    d: 255,
                },
                0.0,
            ),
            scratch,
            scratch_acts: Vec::with_capacity(4),
            scratch_trans: Vec::with_capacity(4),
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
            ranked.push(stop_ranked_line(lbl, &states[0], &meta, cur_val, cur_floor, true));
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
                next_steps.push(concise_action_label_with_prices(
                    &states[ns],
                    nb_act,
                    &meta,
                    pr,
                    Some(pools),
                ));
                let mut step2_weights: Vec<(String, f64)> = Vec::new();
                for &(p2, ns2) in nb_edges {
                    let nb_act2 = &adj[ns2][pol_idx[ns2]].0;
                    if nb_act2.kind != ACT_STOP {
                        add_weighted_key(
                            &mut step2_weights,
                            concise_action_label_with_prices(
                                &states[ns2],
                                nb_act2,
                                &meta,
                                pr,
                                Some(pools),
                            ),
                            p2,
                        );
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
        let (unveil_picks, unveil_pick_hint) =
            compute_unveil_pick_targets(act.kind, &meta, &raw_outs, pr.effective_cpd());
        let outs = summarize_raw_outcomes(act, cur_val, &meta, raw_outs);
        let target_mods = action_target_mods(&states[0], act, &meta);
        ranked.push(RawRankedLine {
            action: lbl,
            kind: kstr,
            cost_d: if act.cost_d > 0.0 {
                ((act.cost_d * 10_000.0).round() * 0.0001).max(0.0001)
            } else {
                0.0
            },
            ev_d: (q_ev * 100.0).round() * 0.01,
            floor_ev_d: Some((q_fl.min(q_ev) * 100.0).round() * 0.01),
            gain_d: ((q_ev - cur_val) * 100.0).round() * 0.01,
            exp_total_spend_d: Some((q_sp * 100.0).round() * 0.01),
            std_d: Some((q_std * 100.0).round() * 0.01),
            outcomes: outs,
            target_mods,
            unveil_picks,
            unveil_pick_hint,
        });
    }
    let empty_map: HashMap<(String, String), f64> = HashMap::new();
    dedup_stacked_forgemark_pairs(&mut ranked, &empty_map, &empty_map);
    let root_unfrac_undesec =
        (states[0].flags_union() & (FLG_FRAC | FLG_DESEC | FLG_VEILED)) == 0;
    sort_ranked_lines_with_tie_break(
        &mut ranked,
        root_unfrac_undesec,
        SolverRiskConfig::default(),
        pr.effective_cpd(),
    );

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

        // Magic Ring with 1 prefix -> Opulence legal, DOES stamp FLG_CRAFTED (verified live PoE2 1.0:
        // Greater Essence upgrades Magic -> Rare with a `{ Crafted ... }` modifier, consuming the 1/1 cap!),
        // val=17, ilvl=40, so Rare Perfect/Corrupted Essences are blocked until the crafted mod is removed!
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
        assert_ne!(
            mod_flags(added) & FLG_CRAFTED,
            0,
            "Greater Essence (Magic->Rare) MUST stamp FLG_CRAFTED (verified live PoE2 1.0)"
        );
        assert_eq!(mod_val(added), 17);
        assert_eq!(mod_ilvl(added), 40);
        // Crafted count is 1/1, so Rare Perfect/Corrupted Essences are blocked afterward!
        let crafted_cnt = (0..(ns.len as usize))
            .filter(|&i| (mod_flags(ns.mods[i]) & FLG_CRAFTED) != 0)
            .count();
        assert_eq!(crafted_cnt, 1);
        legal_actions_with_pools(&ns, &ring_meta, &pr, Some(&ring_pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
            "Rare item after Greater Essence has 1/1 Crafted cap -> Perfect/Corrupted Essences must be BLOCKED"
        );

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

        // P0-7: Belt Sevira blocked at ilvl 64, legal at ilvl 65+ (mod ilvl is 65; 75 is currency drop level);
        // ACT_HIDE_S_35 always legal with dead suffix
        let belt_dead_s = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_LIFE, 1, 60, 90, 0),
            pack_mod(1, FAM_DEAD_S, 4, 40, 0, 0),
        ]);
        let belt_meta64 = ItemMeta { slot_id: SLOT_BELT, ilvl: 64, ..ItemMeta::default() };
        legal_actions(&belt_dead_s, &belt_meta64, &pr, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira blocked at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_35), "HIDE_S_35 always allowed when dead_s exists");
        let belt_meta65 = ItemMeta { slot_id: SLOT_BELT, ilvl: 65, ..ItemMeta::default() };
        legal_actions(&belt_dead_s, &belt_meta65, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira legal at ilvl 65");
        let belt_meta70 = ItemMeta { slot_id: SLOT_BELT, ilvl: 70, ..ItemMeta::default() };
        legal_actions(&belt_dead_s, &belt_meta70, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira legal at ilvl 70");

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
            target_mods: vec![],
            unveil_picks: vec![],
            unveil_pick_hint: None,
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
    fn test_forgemark_and_bloodvial_allowed_on_revealed_desec_while_fracture_excludes_desec() {
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        let pools = ModPools::default();

        // 1) Revealed FLG_DESEC dead prefix/suffix -> Forgemarks & Bloodvials ARE legal and clear FLG_DESEC!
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
        let hide_p = acts
            .iter()
            .find(|a| a.kind == ACT_HIDE_35)
            .copied()
            .expect("Incurable Hide MUST be legal on revealed FLG_DESEC Prefix");
        assert!(
            acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvial of Eldra MUST be legal on revealed FLG_DESEC Suffix"
        );
        // Fracturing Orb STILL excludes FLG_DESEC from its >= 4 fracturable mod gate (only 2 non-desec mods)!
        assert!(
            !acts.iter().any(|a| a.kind == ACT_FRACTURE),
            "Fracturing Orb must still exclude FLG_DESEC from 4-mod gate"
        );
        transitions(&st_desec_dead, &hide_p, &meta82, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let veiled_st = trans[0].1;
        let p_desec_left = (0..(veiled_st.len as usize)).any(|i| {
            mod_side(veiled_st.mods[i]) == 0 && (mod_flags(veiled_st.mods[i]) & FLG_DESEC) != 0
        });
        assert!(
            !p_desec_left,
            "Veiling a revealed FLG_DESEC Prefix with Incurable Hide must clear FLG_DESEC on that mod"
        );

        // 2) ilvl <= 35 Upgrading Forgemark is also legal on revealed FLG_DESEC and clears FLG_DESEC
        let st_desec_upg = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 2, 30, 100, FLG_DESEC)]);
        let meta35 = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 35,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&st_desec_upg, &meta35, &pr, None, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
            "Upgrading Forgemark MUST be legal on revealed FLG_DESEC targets"
        );
    }

    #[test]
    fn test_plain_ctrl_c_sovereign_alloy_sets_crafted_and_cb_never_spoofs_desec() {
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
        assert_eq!(
            st.flags_union() & FLG_DESEC,
            0,
            "FLG_DESEC must come strictly from m.desecrated || veiled, NEVER from FAM_DESEC_CB"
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
        let upg_sum = crate::orbs::describe_orb_move(&st_init, &upg_act, &meta_init, &pr, Some(&pools)).outcome_summary;
        assert!(upg_sum.contains("Choose target") && !upg_sum.to_ascii_lowercase().contains("random"));
        let unveil_act = Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 };
        let unveil_sum = crate::orbs::describe_orb_move(&st_init, &unveil_act, &meta_init, &pr, Some(&pools)).outcome_summary;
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
    fn test_unified_risk_config_tie_breaker_prefers_rib_within_tie_band_without_doom_pace_hack() {
        let risk = SolverRiskConfig::default();
        let cpd = 22.5;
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
            target_mods: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };

        // Case 1: Exact tie (8.23d vs 8.23d) on Fractured=false, Desecrated=false -> RIB_S wins over HIDE_35.
        let mut lines = vec![mk("HIDE_35", 8.23), mk("RIB_S", 8.23), mk("ELDRA", 7.87)];
        sort_ranked_lines_with_tie_break(&mut lines, true, risk, cpd);
        assert_eq!(lines[0].kind, "RIB_S");

        // Case 2: Within unified tie_band (~0.025d at 22.5 c/d) -> RIB_S wins over HIDE_35.
        let mut lines = vec![mk("HIDE_35", 8.25), mk("RIB_S", 8.23), mk("HIDE_S_35", 8.24)];
        sort_ranked_lines_with_tie_break(&mut lines, true, risk, cpd);
        assert_eq!(lines[0].kind, "RIB_S");

        // Case 3: Gap > tie_band (0.04d > 0.025d) -> NO Doom Pace hack, higher EV HIDE_35 keeps #1!
        let mut lines = vec![mk("HIDE_35", 8.25), mk("RIB_S", 8.21)];
        sort_ranked_lines_with_tie_break(&mut lines, true, risk, cpd);
        assert_eq!(lines[0].kind, "HIDE_35");

        // Case 4: Already Fractured or Desecrated (root_unfrac_undesec = false) -> HIDE_35 beats RIB_S on exact tie.
        let mut lines = vec![mk("RIB_S", 8.23), mk("HIDE_35", 8.23)];
        sort_ranked_lines_with_tie_break(&mut lines, false, risk, cpd);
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

        // 3. Rare ilvl gates: Ancient Rib >= 40, Gnawed Rib <= 64, Scarlet Hide <= 64, Hide35 >= 35, Hide50 >= 50
        let rare = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
        meta.ilvl = 30;
        legal_actions(&rare, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_1), "Scarlet Hide legal at ilvl 30");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_1), "Suffix Scarlet Hide legal at ilvl 30");
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_HIDE_S_50)));
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S)), "Ancient Rib blocked < 40");
        assert!(acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P), "Gnawed Rib legal <= 64");
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S)), "Greater Exalt blocked < 35");

        meta.ilvl = 64;
        legal_actions(&rare, &meta, &pr, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_1), "Scarlet Hide legal at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_1), "Suffix Scarlet Hide legal at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P), "Ancient Rib legal at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P), "Gnawed Rib legal at ilvl 64");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_50), "Suffix Undying Hide legal at ilvl 64");

        meta.ilvl = 65;
        legal_actions(&rare, &meta, &pr, &mut acts);
        assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_S_1)), "Scarlet Hide blocked >= 65");
        assert!(acts.iter().any(|a| a.kind == ACT_HIDE_35), "Incurable Hide legal at ilvl 65");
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

        // 2. Bloodvial slot accuracy (PoE2 1.0.1):
        //    Eldra = Armour + Focus/Shield/Buckler (ilvl >= 65, NOT Belt/Ring/Amulet/Weapon/Quiver);
        //    Komaki NOT Quiver/Sceptre; Amulet supports BOTH Rithva (!grade_perfect) AND Sevira (grade_perfect = true).
        for &no_bm_slot in &[SLOT_QUIVER, SLOT_SCEPTRE, SLOT_JEWEL] {
            let meta = ItemMeta { slot_id: no_bm_slot, ilvl: 82, ..boots_i82_meta() };
            legal_actions(&base_rare, &meta, &pr, &mut acts);
            assert!(
                !acts.iter().any(|a| a.kind == ACT_ELDRA),
                "Bloodvials must be blocked on slot_id={no_bm_slot}"
            );
        }
        for &offhand_eldra_slot in &[SLOT_FOCUS, SLOT_SHIELD] {
            let meta64 = ItemMeta { slot_id: offhand_eldra_slot, ilvl: 64, ..boots_i82_meta() };
            legal_actions(&base_rare, &meta64, &pr, &mut acts);
            assert!(
                !acts.iter().any(|a| a.kind == ACT_ELDRA),
                "Bloodvial of Eldra must be blocked at ilvl 64 on slot_id={offhand_eldra_slot}"
            );
            let meta65 = ItemMeta { slot_id: offhand_eldra_slot, ilvl: 65, ..boots_i82_meta() };
            legal_actions(&base_rare, &meta65, &pr, &mut acts);
            assert!(
                acts.iter().any(|a| a.kind == ACT_ELDRA && !a.grade_perfect),
                "PoE2 1.0.1 unlocked Bloodvial of Eldra at ilvl 65+ on slot_id={offhand_eldra_slot}"
            );
            assert!(
                !acts.iter().any(|a| a.kind == ACT_ELDRA && a.grade_perfect),
                "Bloodvial of Sevira must NOT be offered on Focus/Shield slot_id={offhand_eldra_slot}"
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

        // D10: Repeatable exact undiscounted optimal-stopping EV beats single-step EV when rare jackpot exists on cheap Chaos spam
        let outcomes = vec![(0.05, 20.0), (0.95, 0.30)];
        let single_ev = 0.05 * 20.0 + 0.95 * 0.30 - 0.005;
        let bellman = chaos_spam_bellman_ev(&outcomes, 0.005, 1.0 / 22.5, single_ev);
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

    #[test]
    fn prune_states_top_k_preserves_rare_chase_jackpot_with_exact_probability() {
        let frac_spirit = pack_mod(0, FAM_GOOD_SPIRIT, 1, 54, 50, FLG_FRAC);
        let plus3_spell_st = CraftState::from_slice(&[
            frac_spirit,
            pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
        ]);
        let t1_es_st = CraftState::from_slice(&[
            frac_spirit,
            pack_mod(0, FAM_FLAT_ES, 1, 80, 85, 0),
        ]);

        // 1 rare 0.4% +3 Spell jackpot + 1 T1 Flat ES chase (1.6%) + 18 higher-prob non-chase states (98.0%)
        let mut states: Vec<(f64, CraftState)> = Vec::with_capacity(20);
        states.push((0.004, plus3_spell_st));
        states.push((0.016, t1_es_st));
        let reg_probs = [
            0.10, 0.09, 0.08, 0.075, 0.07, 0.065, 0.06, 0.055, 0.05, 0.048,
            0.045, 0.042, 0.04, 0.038, 0.035, 0.032, 0.03, 0.025,
        ];
        let reg_sum: f64 = reg_probs.iter().sum();
        assert!((reg_sum - 0.980).abs() < 1e-12);
        for (idx, &rp) in reg_probs.iter().enumerate() {
            let dead_tok = pack_mod(1, FAM_GOOD_RES, 3, 40 + (idx as u8), 20 + (idx as u16), 0);
            states.push((rp, CraftState::from_slice(&[frac_spirit, dead_tok])));
        }
        let in_tot: f64 = states.iter().map(|&(p, _)| p).sum();
        assert!((in_tot - 1.0).abs() < 1e-12);

        prune_states_top_k(&mut states, 8);
        assert_eq!(states.len(), 8);

        let out_tot: f64 = states.iter().map(|&(p, _)| p).sum();
        assert!(
            (out_tot - 1.0).abs() < 1e-9,
            "Pruned probabilities must sum to 1.0, got {out_tot}"
        );

        let spell_p = states
            .iter()
            .find(|&&(_, s)| s == plus3_spell_st)
            .map(|&(p, _)| p)
            .expect("0.4% +3 Spell chase jackpot must survive max_k=8 pruning");
        assert!(
            (spell_p - 0.004).abs() < 1e-9,
            "+3 Spell jackpot probability must remain EXACTLY 0.004 (never inflated!), got {spell_p}"
        );

        let es_p = states
            .iter()
            .find(|&&(_, s)| s == t1_es_st)
            .map(|&(p, _)| p)
            .expect("T1 Flat ES chase state must survive max_k=8 pruning");
        assert!(
            (es_p - 0.016).abs() < 1e-9,
            "T1 Flat ES probability must remain EXACTLY 0.016, got {es_p}"
        );

        // Kept non-chase states must absorb ONLY the dropped tail mass (summing to 0.980)
        let kept_reg_tot: f64 = states
            .iter()
            .filter(|&&(_, s)| s != plus3_spell_st && s != t1_es_st)
            .map(|&(p, _)| p)
            .sum();
        assert!(
            (kept_reg_tot - 0.980).abs() < 1e-9,
            "Kept non-chase states must sum to 0.980, got {kept_reg_tot}"
        );

        // Fallback check: when ALL states are chase, standard renormalization sums to 1.0 cleanly
        let mut all_chase: Vec<(f64, CraftState)> = (0..10)
            .map(|i| {
                let tok = pack_mod(1, FAM_SPELL_LVL, 1, 70 + (i as u8), 3, 0);
                (0.10, CraftState::from_slice(&[tok]))
            })
            .collect();
        prune_states_top_k(&mut all_chase, 4);
        assert_eq!(all_chase.len(), 4);
        let all_chase_tot: f64 = all_chase.iter().map(|&(p, _)| p).sum();
        assert!((all_chase_tot - 1.0).abs() < 1e-9);
    }

    #[test]
    fn chaos_orb_on_fractured_spirit_amulet_preserves_plus3_skill_outcomes() {
        let amulet_json = r#"{
          "Amulet": {
            "prefix": [
              {"family": "IncreasedLife", "tiers": [
                {"ilvl": 60, "weight": 3000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
                {"ilvl": 30, "weight": 6000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Virile"}
              ]},
              {"family": "IncreasedMana", "tiers": [
                {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(180—189) to maximum Mana", "name": "Zaffre"},
                {"ilvl": 30, "weight": 9000, "weight_known": true, "str": "+(80—99) to maximum Mana", "name": "Azure"}
              ]},
              {"family": "IncreasedEnergyShield", "tiers": [
                {"ilvl": 80, "weight": 1000, "weight_known": true, "str": "+(80—89) to maximum Energy Shield", "name": "Resplendent"},
                {"ilvl": 40, "weight": 5000, "weight_known": true, "str": "+(40—49) to maximum Energy Shield", "name": "Glittering"}
              ]},
              {"family": "EnergyShieldPercent", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(45—50)% increased maximum Energy Shield", "name": "Unfaltering"},
                {"ilvl": 40, "weight": 5000, "weight_known": true, "str": "(25—30)% increased maximum Energy Shield", "name": "Dauntless"}
              ]},
              {"family": "IncreasedPhysicalDamageReductionRatingPercent", "tiers": [
                {"ilvl": 75, "weight": 3500, "weight_known": true, "str": "(45—50)% increased Armour", "name": "Impenetrable"},
                {"ilvl": 35, "weight": 3500, "weight_known": true, "str": "(25—30)% increased Armour", "name": "Sturdy"}
              ]},
              {"family": "EvasionRatingPercent", "tiers": [
                {"ilvl": 77, "weight": 3500, "weight_known": true, "str": "(45—50)% increased Evasion Rating", "name": "Mirage's"},
                {"ilvl": 35, "weight": 3500, "weight_known": true, "str": "(25—30)% increased Evasion Rating", "name": "Fleet"}
              ]},
              {"family": "IncreasedAccuracy", "tiers": [
                {"ilvl": 67, "weight": 3000, "weight_known": true, "str": "+(347—450) to Accuracy Rating", "name": "Falcon's"},
                {"ilvl": 30, "weight": 3000, "weight_known": true, "str": "+(120—180) to Accuracy Rating", "name": "Hawk's"}
              ]},
              {"family": "ItemFoundRarityIncreasePrefix", "tiers": [
                {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16—19)% increased Rarity of Items found", "name": "Dragon's"},
                {"ilvl": 29, "weight": 2000, "weight_known": true, "str": "(12—15)% increased Rarity of Items found", "name": "Magpie's"}
              ]},
              {"family": "BaseSpirit", "tiers": [
                {"ilvl": 54, "weight": 400, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Countess'"},
                {"ilvl": 35, "weight": 2000, "weight_known": true, "str": "+(35—39) to Spirit", "name": "Baroness'"}
              ]},
              {"family": "SpellDamage", "tiers": [
                {"ilvl": 75, "weight": 3000, "weight_known": true, "str": "(39—45)% increased Spell Damage", "name": "Runic"},
                {"ilvl": 35, "weight": 3000, "weight_known": true, "str": "(20—26)% increased Spell Damage", "name": "Glyphic"}
              ]}
            ],
            "suffix": [
              {"family": "Strength", "tiers": [
                {"ilvl": 74, "weight": 4000, "weight_known": true, "str": "+(31—33) to Strength", "name": "of the Gods"},
                {"ilvl": 30, "weight": 4000, "weight_known": true, "str": "+(15—20) to Strength", "name": "of the Brute"}
              ]},
              {"family": "Dexterity", "tiers": [
                {"ilvl": 74, "weight": 4000, "weight_known": true, "str": "+(31—33) to Dexterity", "name": "of the Wind"},
                {"ilvl": 30, "weight": 4000, "weight_known": true, "str": "+(15—20) to Dexterity", "name": "of the Lynx"}
              ]},
              {"family": "Intelligence", "tiers": [
                {"ilvl": 74, "weight": 4000, "weight_known": true, "str": "+(31—33) to Intelligence", "name": "of the Genius"},
                {"ilvl": 30, "weight": 4000, "weight_known": true, "str": "+(15—20) to Intelligence", "name": "of the Student"}
              ]},
              {"family": "AllAttributes", "tiers": [
                {"ilvl": 82, "weight": 3600, "weight_known": true, "str": "+(23—24) to all Attributes", "name": "of the Heavens"},
                {"ilvl": 35, "weight": 3600, "weight_known": true, "str": "+(10—14) to all Attributes", "name": "of the Comet"}
              ]},
              {"family": "FireResistance", "tiers": [
                {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of the Volcano"},
                {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(20—25)% to Fire Resistance", "name": "of the Furnace"}
              ]},
              {"family": "ColdResistance", "tiers": [
                {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Cold Resistance", "name": "of the Yeti"},
                {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(20—25)% to Cold Resistance", "name": "of the Seal"}
              ]},
              {"family": "LightningResistance", "tiers": [
                {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Lightning Resistance", "name": "of the Tempest"},
                {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(20—25)% to Lightning Resistance", "name": "of the Storm"}
              ]},
              {"family": "ChaosResistance", "tiers": [
                {"ilvl": 81, "weight": 750, "weight_known": true, "str": "+(24—27)% to Chaos Resistance", "name": "of Bameth"},
                {"ilvl": 44, "weight": 750, "weight_known": true, "str": "+(12—15)% to Chaos Resistance", "name": "of Exile"}
              ]},
              {"family": "LifeRegeneration", "tiers": [
                {"ilvl": 75, "weight": 5000, "weight_known": true, "str": "(29.1—33) Life Regeneration per second", "name": "of the Troll"},
                {"ilvl": 30, "weight": 5000, "weight_known": true, "str": "(9.1—13) Life Regeneration per second", "name": "of the Newt"}
              ]},
              {"family": "ManaRegeneration", "tiers": [
                {"ilvl": 79, "weight": 3000, "weight_known": true, "str": "(60—69)% increased Mana Regeneration Rate", "name": "of Nirvana"},
                {"ilvl": 30, "weight": 3000, "weight_known": true, "str": "(30—39)% increased Mana Regeneration Rate", "name": "of Excitement"}
              ]},
              {"family": "ItemFoundRarityIncrease", "tiers": [
                {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"},
                {"ilvl": 24, "weight": 2000, "weight_known": true, "str": "(11—14)% increased Rarity of Items found", "name": "of Archaeology"}
              ]},
              {"family": "IncreasedCastSpeed", "tiers": [
                {"ilvl": 66, "weight": 2400, "weight_known": true, "str": "(21—24)% increased Cast Speed", "name": "of Finesse"},
                {"ilvl": 35, "weight": 2400, "weight_known": true, "str": "(15—16)% increased Cast Speed", "name": "of Legerdemain"}
              ]},
              {"family": "IncreaseSocketedGemLevel", "tiers": [
                {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage"},
                {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Necromancer"},
                {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Champion"},
                {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Marksman"},
                {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Spell Skills", "name": "of the Mage"},
                {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Minion Skills", "name": "of the Summoner"},
                {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Melee Skills", "name": "of the Fighter"},
                {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Projectile Skills", "name": "of the Archer"},
                {"ilvl": 10, "weight": 500, "weight_known": true, "str": "+1 to Level of all Spell Skills", "name": "of the Apprentice"},
                {"ilvl": 5, "weight": 500, "weight_known": true, "str": "+1 to Level of all Minion Skills", "name": "of the Acolyte"},
                {"ilvl": 5, "weight": 500, "weight_known": true, "str": "+1 to Level of all Melee Skills", "name": "of the Squire"},
                {"ilvl": 5, "weight": 500, "weight_known": true, "str": "+1 to Level of all Projectile Skills", "name": "of the Scout"}
              ]}
            ]
          }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(amulet_json).unwrap();
        let (pools, _) = pdb.build_mod_pools("Amulet", 82);
        let pr = SolverPrices::test_fixture();

        let am_meta = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            fractured_item: true,
            ..ItemMeta::default()
        };
        let am_st = CraftState::empty()
            .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 54, 50, FLG_FRAC))
            .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));

        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();

        for &(target_idx, min_i, label) in &[
            (-1i8, 0u8, "Regular Chaos"),
            (1i8, 35u8, "Greater Chaos"),
            (2i8, 50u8, "Perfect Chaos"),
        ] {
            let act = Action {
                kind: ACT_CHAOS_1C,
                grade_perfect: target_idx == 2,
                target_idx,
                cost_d: 0.05,
            };
            transitions(&am_st, &act, &am_meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
            assert!(
                !trans.is_empty() && trans.len() <= 28,
                "{label}: expected 1..=28 outcomes, got {}",
                trans.len()
            );
            let p_sum: f64 = trans.iter().map(|&(p, _)| p).sum();
            assert!(
                (p_sum - 1.0).abs() < 1e-9,
                "{label}: probabilities must sum to 1.0, got {p_sum}"
            );

            // Compute exact analytical combined probability of rolling +3 Spell Skills on this 3-mod base
            // (FAM_GOOD_SPIRIT is fractured so it stays blocked on both removal branches).
            let p_blk = am_st.prefix_blocked_mask();
            let s_blk = am_st.suffix_blocked_mask();
            let p_w = pools.unblocked_prefix_weight(min_i, p_blk);
            let s_w = pools.unblocked_suffix_weight(min_i, s_blk);
            let exact_plus3_spell_p = 100.0 / (p_w + s_w);

            for &(fam, nm) in &[
                (FAM_SPELL_LVL, "+3 Spell"),
                (FAM_MINION, "+3 Minion"),
                (FAM_MELEE_LVL, "+3 Melee"),
                (FAM_PROJ_LVL, "+3 Projectile"),
            ] {
                let fam_p: f64 = trans
                    .iter()
                    .filter(|&&(_, ns)| {
                        (0..(ns.len as usize))
                            .any(|i| mod_fam(ns.mods[i]) == fam && mod_val(ns.mods[i]) == 3)
                    })
                    .map(|&(p, _)| p)
                    .sum();
                assert!(
                    fam_p > 0.0,
                    "{label}: Fractured +50 Spirit Amulet MUST preserve {nm} outcome after pruning!"
                );
                assert!(
                    (fam_p - exact_plus3_spell_p).abs() < 1e-9,
                    "{label}: {nm} probability must stay exact ({exact_plus3_spell_p:.8}), got {fam_p:.8}"
                );
            }
        }

        // Verify Expectimax evaluates all 3 Chaos grades at root while staying fast via inner-node Chaos pruning
        let exp = run_expectimax(am_st, am_meta, &pr, &pools, None, 2);
        let root_chaos_cnt = exp
            .ranked_lines
            .iter()
            .filter(|l| l.kind == "CHAOS_1C")
            .count();
        assert_eq!(
            root_chaos_cnt, 3,
            "Root Expectimax must evaluate Regular, Greater, and Perfect Chaos grades cleanly"
        );
    }

    #[test]
    fn wave2b_normal_and_magic_crafting_base_floors_are_positive_and_respect_corruption() {
        let pr = SolverPrices::default();
        let norm = CraftState::empty().with_rarity(RARITY_NORMAL);

        let vile_robe = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 202,
            ilvl: 82,
            sockets: 3,
            actual_sockets: 3,
            quality: 26,
            actual_quality: 26,
            ..ItemMeta::default()
        };
        let (_, v_robe) = eval_terminal_net(&norm, &vile_robe, None, &pr);
        assert!(v_robe >= 1.0, "i82 3S Q26% Vile Robe floor must be >= 1.0d, got {v_robe}");

        let slippers = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 73,
            ilvl: 82,
            sockets: 2,
            actual_sockets: 2,
            quality: 20,
            actual_quality: 20,
            ..ItemMeta::default()
        };
        let (_, v_boot) = eval_terminal_net(&norm, &slippers, None, &pr);
        assert!(v_boot >= 0.15, "i82 2S Luxurious Slippers floor must be >= 0.15d, got {v_boot}");

        let xbow_meta = ItemMeta {
            slot_id: SLOT_CROSSBOW,
            ilvl: 82,
            sockets: 2,
            actual_sockets: 2,
            ..ItemMeta::default()
        };
        let (_, v_xbow) = eval_terminal_net(&norm, &xbow_meta, None, &pr);
        assert!(v_xbow >= 0.10, "i82 2S Crossbow base floor must be >= 0.10d, got {v_xbow}");

        let magic_proj5 = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0)])
            .with_rarity(RARITY_MAGIC);
        let (_, v_m_xbow) = eval_terminal_net(&magic_proj5, &xbow_meta, None, &pr);
        assert!(
            v_m_xbow >= 0.50 && v_m_xbow > v_xbow,
            "Magic +5 Proj Crossbow ({v_m_xbow}d) must exceed white base ({v_xbow}d)"
        );

        let mut solar_meta = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            ..ItemMeta::default()
        };
        solar_meta.extra_bonus[5] = 15.0;
        let (_, v_solar) = eval_terminal_net(&norm, &solar_meta, None, &pr);
        assert!(v_solar >= 0.05, "i82 Solar Amulet floor must be >= 0.05d, got {v_solar}");

        // Corrupted Normal base MUST NOT receive an uncorrupted crafting-base floor!
        let corr_robe = ItemMeta {
            corrupted: true,
            ..vile_robe
        };
        let (_, v_corr) = eval_terminal_net(&norm, &corr_robe, None, &pr);
        assert_eq!(v_corr, 0.0, "corrupted white base must have 0.0 crafting base floor");
    }

    #[test]
    fn wave4a_chaos_spam_bellman_uses_exact_undiscounted_optimal_stopping() {
        // Exact analytical check: p_hit = 0.10 -> 20d, p_miss = 0.90 -> 0.2d.
        // With cost_d = 0.05 and click_friction_d = 0.05 -> eff_cost_d = 0.10d.
        // Exact undiscounted V* = (0.10 * 20.0 - 0.10) / 0.10 = 19.00d!
        // (Old gamma=0.94 hack gave (2.0 - 0.05) / (1 - 0.94*0.90) = 12.66d!)
        let outcomes = vec![(0.10, 20.0), (0.90, 0.20)];
        let single_ev = 0.10 * 20.0 + 0.90 * 0.20 - 0.05;
        let v_star = chaos_spam_bellman_ev(&outcomes, 0.05, 0.05, single_ev);
        assert!(
            (v_star - 19.0).abs() < 1e-9,
            "undiscounted optimal stopping must equal exact 19.00d (no gamma=0.94 distortion!), got {v_star:.6}d"
        );

        // Two-tier optimal stopping: p1=0.05 -> 40d, p2=0.15 -> 18d, p3=0.80 -> 0.5d, eff_cost=0.50d
        // Keep {1}: (2.0 - 0.5) / 0.05 = 30.0d (18 < 30 -> do NOT keep tier 2!)
        // Keep {1,2}: (2.0 + 2.7 - 0.5) / 0.20 = 21.0d (< 30.0d)
        let outcomes2 = vec![(0.05, 40.0), (0.15, 18.0), (0.80, 0.50)];
        let v2 = chaos_spam_bellman_ev(&outcomes2, 0.40, 0.10, 0.0);
        assert!(
            (v2 - 30.0).abs() < 1e-9,
            "optimal stopping must stop ONLY on >V* outcomes (expected 30.0d, got {v2:.6}d)"
        );
    }

    #[test]
    fn wave_b1_aura_magnitude_crafted_never_spoofs_desec_or_omen_of_light() {
        let txt = "Item Class: Sceptres\n\
Rarity: Rare\n\
Chronal Test\n\
Chronal Sceptre\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Overlord's\" (Tier: 1) }\n\
+4 to Level of all Minion Skills\n\
{ Crafted Suffix Modifier \"of Command\" }\n\
Aura Skills have 18(15-20)% increased Magnitudes (crafted)\n\
{ Suffix Modifier \"of the Lizard\" (Tier: 5) }\n\
6.0 Life Regeneration per second\n";
        let pdb = crate::poe2db::Poe2Db::empty();
        let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse sceptre");
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        assert_eq!(st.flags_union() & FLG_DESEC, 0, "Crafted Aura Magnitude must NOT set FLG_DESEC");
        assert_ne!(st.flags_union() & FLG_CRAFTED, 0, "Crafted Aura Magnitude must set FLG_CRAFTED");
        assert!(
            (0..(st.len as usize)).all(|i| mod_fam(st.mods[i]) != FAM_DESEC_CB),
            "Aura Magnitude must NOT route to FAM_DESEC_CB"
        );

        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, None, &mut acts);
        assert!(
            acts.iter().any(|a| matches!(a.kind, ACT_RIB_P | ACT_RIB_S)),
            "Desecration must remain LEGAL when only Crafted Aura Magnitude is present"
        );
        assert!(
            !acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
            "Omen of Light must NOT be legal on a Crafted mod"
        );
    }

    #[test]
    fn wave_b1_cross_side_crystallisation_preserves_both_prefixes_on_fixture_3_solar_amulet() {
        let json = r#"{
            "Amulet": {
                "prefix": [
                    {"family": "BaseSpirit", "tiers": [{"ilvl": 75, "weight": 500, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Empress'"}]},
                    {"family": "IncreasedEnergyShield", "tiers": [{"ilvl": 75, "weight": 800, "weight_known": true, "str": "+(80—89) to maximum Energy Shield", "name": "Incandescent"}]}
                ],
                "suffix": [
                    {"family": "MinionSkills", "tiers": [{"ilvl": 75, "weight": 200, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Overseer"}]},
                    {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "(5.1—8.0) Life Regeneration per second", "name": "of the Lizard"}]},
                    {"family": "StunThreshold", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "+(55—84) to Stun Threshold", "name": "of the Crab"}]}
                ],
                "perfect_essence": [
                    {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Enhancement", "family": "AllDefences", "is_alloy": false, "tags": [], "str": "(20—30)% increased Global Armour, Evasion and Energy Shield"}
                ]
            }
        }"#;
        let pdb = crate::poe2db::Poe2Db::load_from_str(json).expect("load amulet db");
        let txt = "Item Class: Amulets\n\
Rarity: Rare\n\
Loath Torc\n\
Solar Amulet\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Implicit Modifier }\n\
+14(10-15) to Spirit (implicit)\n\
--------\n\
{ Prefix Modifier \"Empress'\" (Tier: 1) }\n\
+49(47-50) to Spirit\n\
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Defences }\n\
+85(80-89) to maximum Energy Shield\n\
{ Fractured Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion }\n\
+3 to Level of all Minion Skills (fractured)\n\
{ Suffix Modifier \"of the Lizard\" (Tier: 5) — Life }\n\
6.2(5.1-8.0) Life Regeneration per second\n\
{ Suffix Modifier \"of the Crab\" (Tier: 5) }\n\
+68(55-84) to Stun Threshold\n\
--------\n\
Fractured Item\n";
        let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse fixture 3");
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        let (pools, _) = pdb.build_mod_pools("Amulet", 82);
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);

        let cross_enh = acts
            .iter()
            .find(|a| {
                a.kind == ACT_ESSENCE_RARE_CROSS_S
                    && action_label_with_pools(&st, a, &meta, &pr, Some(&pools))
                        .contains("Dextral Crystallisation")
                    && action_label_with_pools(&st, a, &meta, &pr, Some(&pools))
                        .contains("Perfect Essence of Enhancement")
            })
            .copied()
            .expect("must emit Omen of Dextral Crystallisation + Perfect Essence of Enhancement");

        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        transitions(&st, &cross_enh, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert!(!trans.is_empty(), "cross-side Crystallisation must emit valid transitions");
        let p_sum: f64 = trans.iter().map(|&(p, _)| p).sum();
        assert!((p_sum - 1.0).abs() < 1e-6, "transition probabilities must sum to 1.0");
        for &(_, ns) in &trans {
            let has_spirit = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_GOOD_SPIRIT);
            let has_es = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_FLAT_ES);
            let has_enh = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_PCT_AR_EV_ES);
            let has_minion = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_MINION);
            assert!(has_spirit && has_es, "100% of both Prefixes (Spirit + Flat ES) must be preserved!");
            assert!(has_enh, "Enhancement must be added into open P3!");
            assert!(has_minion, "Fractured +3 Minion must be preserved!");
            assert_eq!(ns.count_ps(), (3, 2));
        }
    }

    #[test]
    fn wave_b1_socket_astrid_on_fixture_2_sword_unlocks_2nd_crafted_and_prices_iron_penalty() {
        let txt = "Item Class: Two Hand Swords\n\
Rarity: Rare\n\
Brood Edge\n\
Exceptional Broad Greatsword\n\
--------\n\
Quality: +20% (augmented)\n\
Physical Damage: 412-698 (augmented)\n\
Critical Hit Chance: 5.00%\n\
Attacks per Second: 1.52 (augmented)\n\
--------\n\
Sockets: S S\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Merciless\" (Tier: 1) }\n\
175(170-179)% increased Physical Damage\n\
{ Prefix Modifier \"Flaring\" (Tier: 1) }\n\
Adds 44(34-51) to 75(58-86) Physical Damage\n\
{ Prefix Modifier \"Dictator's\" (Tier: 1) }\n\
77(75-79)% increased Physical Damage\n\
+188(175-200) to Accuracy Rating\n\
{ Crafted Suffix Modifier \"of Battle\" }\n\
+3 to Level of all Attack Skills (crafted)\n\
{ Suffix Modifier \"of Celebration\" (Tier: 1) }\n\
27(26-28)% increased Attack Speed\n\
{ Suffix Modifier \"of the Hearth\" (Tier: 5) }\n\
18(15-20)% increased Light Radius\n";
        let pdb = crate::poe2db::Poe2Db::empty();
        let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse fixture 2 sword");
        let (st, meta) = crate::parser::state_from_parsed(&parsed);
        let pools = ModPools {
            caps: SlotCapabilities::fallback(SLOT_SWORD, Some("Two-Hand Sword")),
            ..ModPools::default()
        };
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);

        assert!(
            !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
            "At 1/1 crafted cap, 2nd Essence must be blocked before socketing Astrid's"
        );
        let astrid_act = acts
            .iter()
            .find(|a| a.kind == ACT_SOCKET_ASTRID)
            .copied()
            .expect("ACT_SOCKET_ASTRID must be emitted on 2S Broad Greatsword with 1/1 Crafted mod");

        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        transitions(&st, &astrid_act, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert_eq!(trans.len(), 1);
        let ns = trans[0].1;
        assert!(ns.astrid_socketed);
        assert_eq!(ns.eff_crafted_mod_cap(&meta), 2);
        assert_eq!(ns.eff_astrids_rune_sockets(&meta), 1);

        // Unsocketed Q20 sword (`weapon_rune_phys_inc == 0`) must clamp at 0% (never -18% phys!)
        let (dps_unsock_before, _, _) = projected_defences(&st, &meta, false);
        let (dps_unsock_after, _, _) = projected_defences(&ns, &meta, false);
        assert_eq!(
            dps_unsock_after, dps_unsock_before,
            "Unsocketed Q20 sword must clamp rune phys inc at 0 (never -18%)"
        );
        // Socketed 2x Iron Rune sword (`weapon_rune_phys_inc == 36`) prices in the 1-socket penalty (36% -> 18%)!
        let mut meta_iron = meta;
        meta_iron.weapon_rune_phys_inc = 36;
        let (dps_before, _, _) = projected_defences(&st, &meta_iron, false);
        let (dps_after, _, _) = projected_defences(&ns, &meta_iron, false);
        assert!(
            dps_after < dps_before,
            "Socketing Astrid's must price in the 1-socket Iron Rune DPS penalty ({dps_after} < {dps_before})"
        );
        // Finishing cost must need 1 fewer Iron Rune!
        let fc_before = compute_finishing_cost_for_state(&st, &meta, &pr);
        let fc_after = compute_finishing_cost_for_state(&ns, &meta, &pr);
        assert_eq!(fc_before.missing_iron_runes, 2);
        assert_eq!(fc_after.missing_iron_runes, 1);

        // Now a 2nd Perfect Essence / Alloy is legal on `ns`!
        legal_actions_with_pools(&ns, &meta, &pr, Some(&pools), &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
            "After ACT_SOCKET_ASTRID, 2nd Perfect Essence / Alloy must become legal"
        );
        assert!(
            !acts.iter().any(|a| a.kind == ACT_SOCKET_ASTRID),
            "Must not allow socketing Astrid's twice"
        );
    }

    #[test]
    fn wave_b1_legal_moves_guards_and_feature_integrity() {
        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();

        // 1. Regular 1c Chaos on Whittling, Erasure, and stacked Whittling+Erasure
        let st_wh = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 80, 90, 0),
            pack_mod(0, FAM_PCT_ES, 1, 80, 100, 0),
            pack_mod(0, FAM_GOOD_SPIRIT, 2, 50, 51, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 77, 43, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 77, 44, 0),
            pack_mod(1, FAM_DEAD_S, 2, 76, 48, 0),
        ]);
        let body_meta = ItemMeta { slot_id: SLOT_BODY, ilvl: 82, ..ItemMeta::default() };
        legal_actions_with_pools(&st_wh, &body_meta, &pr, None, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_WHITTLE_ERASURE_S && !a.grade_perfect && a.target_idx == 1),
            "Regular 1c Chaos must be emitted for stacked Whittling + Dextral Erasure"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_ERASURE_S && !a.grade_perfect && a.target_idx == 1),
            "Regular 1c Chaos must be emitted for Dextral Erasure"
        );

        // 2. LowestIlvl must NOT skip FLG_FM_VEILED (unrevealed veil does not shield Whittling)
        let st_fm_low = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 80, 90, 0),
            pack_mod(1, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED),
        ]);
        let (lo_idxs, lo_cnt, lo_i) = crate::orbs::select_remove_indices(
            &st_fm_low,
            crate::orbs::RemoveSelector::LowestIlvl(crate::orbs::SideFilter::Any),
        );
        assert_eq!(lo_cnt, 1);
        assert_eq!(lo_i, 35);
        assert_ne!(mod_flags(st_fm_low.mods[lo_idxs[0]]) & FLG_FM_VEILED, 0);

        // 3. 2x Tier-50 Forgemark emitted when ilvl >= 50 and 2 dead mods exist
        let st_2dead = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
            pack_mod(1, FAM_DEAD_S, 5, 25, 0, 0),
        ]);
        let boot_meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 82, ..ItemMeta::default() };
        legal_actions_with_pools(&st_2dead, &boot_meta, &pr, None, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_HIDE_2X_S && a.grade_perfect),
            "2x Tier-50 Forgemark (Undying Hide) must be emitted at ilvl >= 50"
        );

        // 4. Komaki blocked on Axe / Claw / Flail
        for sk in ["One-Hand Axe", "Two-Hand Axe", "Claw", "Flail"] {
            let meta = ItemMeta {
                slot_id: slot_key_to_id(sk),
                slot_key_idx: slot_key_to_canonical_idx(sk),
                ilvl: 82,
                ..ItemMeta::default()
            };
            let (_, _, bv, _) = crate::orbs::slot_forgemark_names_for_meta(&meta);
            assert!(bv.is_empty(), "Bloodvial of Komaki must be blocked on {sk}");
        }

        // 5. Quiver Ulaman FAM_DESEC_CB x Proj Speed couples into feature 21 (BowProjDmg)
        let q_meta = ItemMeta { slot_id: SLOT_QUIVER, ilvl: 82, ..ItemMeta::default() };
        let q_no_ulaman = CraftState::from_slice(&[pack_mod(1, FAM_MS, 1, 82, 41, 0)]);
        let q_ulaman = CraftState::from_slice(&[
            pack_mod(0, FAM_DESEC_CB, 1, 65, 1, FLG_DESEC),
            pack_mod(1, FAM_MS, 1, 82, 41, 0),
        ]);
        let fv_no = build_feature_vec(&q_no_ulaman, &q_meta);
        let fv_yes = build_feature_vec(&q_ulaman, &q_meta);
        assert!((fv_yes[21] - fv_no[21] - 41.0).abs() < 1e-6, "Quiver Ulaman must add Proj Speed (+41) into feature 21");

        // 6. Focus Q0 does NOT deduct Arcanist's Etcher, and non-Iron runes still count as missing Iron Runes
        let focus_txt = "Item Class: Foci\n\
Rarity: Rare\n\
Test Focus\n\
Tasalian Focus\n\
--------\n\
Energy Shield: 300 (augmented)\n\
Sockets: S\n\
--------\n\
Item Level: 82\n\
--------\n\
+12% to Fire Resistance (rune)\n\
--------\n\
{ Prefix Modifier \"Incandescent\" (Tier: 1) }\n\
+86 to maximum Energy Shield\n";
        let pdb = crate::poe2db::Poe2Db::empty();
        let pf = crate::parser::parse_poe2_item(focus_txt, &pdb).expect("parse focus");
        let (st_f, meta_f) = crate::parser::state_from_parsed(&pf);
        let fc_f = compute_finishing_cost_for_state(&st_f, &meta_f, &pr);
        assert_eq!(fc_f.quality_cost_div, 0.0, "Focus must NOT deduct Arcanist's Etcher");
        assert_eq!(fc_f.missing_iron_runes, 1, "Non-Iron Fire Res rune must still need 1 Iron Rune");

        // 7. is_breach_ring separated from Q40 catalyzed Amethyst Ring, and veiled Lord headers preserved
        let q40_amethyst = "Item Class: Rings\n\
Rarity: Rare\n\
Catalyzed Band\n\
Amethyst Ring\n\
--------\n\
Quality: +40% (augmented)\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Desecrated Prefix Modifier \"Ulaman's\" }\n\
Veiled Prefix\n";
        let p_am = crate::parser::parse_poe2_item(q40_amethyst, &pdb).expect("parse q40 amethyst");
        let (st_am, meta_am) = crate::parser::state_from_parsed(&p_am);
        assert!(!meta_am.is_breach_ring, "Q40 Amethyst Ring must NOT set is_breach_ring");
        assert_eq!(meta_am.quality, 40, "Q40 Amethyst Ring must preserve quality=40");
        assert_eq!(
            mod_fam(st_am.mods[0]),
            FAM_LORD_ULAMAN_VEIL,
            "Veiled Ulaman's header must preserve FAM_LORD_ULAMAN_VEIL"
        );

        // 8. Pure Minion Crit Ring zeroes player FAM_ATK_SPEED in GBDT features
        let m_ring = "Item Class: Rings\n\
Rarity: Rare\n\
Minion Loop\n\
Gold Ring\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Suffix Modifier \"of Command\" (Tier: 1) }\n\
Minions have 35% increased Critical Hit Chance\n\
{ Suffix Modifier \"of Skill\" (Tier: 1) }\n\
10% increased Attack Speed\n";
        let p_mr = crate::parser::parse_poe2_item(m_ring, &pdb).expect("parse minion crit ring");
        let (st_mr, meta_mr) = crate::parser::state_from_parsed(&p_mr);
        let fv_mr = build_feature_vec(&st_mr, &meta_mr);
        assert_eq!(fv_mr[8], 0.0, "Pure Minion Crit Ring without player flat dmg must zero out[8] (FAM_ATK_SPEED)");
    }

    #[test]
    fn wave_g2_fix2_eval_feature_hash_avoids_all_three_silent_collisions() {
        let mut x1 = [0.0f64; MAX_SLOT_FEATURES];
        let mut x2 = [0.0f64; MAX_SLOT_FEATURES];

        // 1. 1-socket Armour with `FAM_HORROR` vs non-Horror crafted mod (both have out[25] == 0.0)
        let meta_1s = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 82,
            sockets: 1,
            base_es: 68,
            ..ItemMeta::default()
        };
        let st_hor = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        let st_nohor = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(1, FAM_DEAD_S, 1, 1, 0, FLG_CRAFTED),
        ]);
        let (h_hor, _) = eval_feature_hash_and_vec(&st_hor, &meta_1s, true, &mut x1);
        let (h_nohor, _) = eval_feature_hash_and_vec(&st_nohor, &meta_1s, true, &mut x2);
        assert_ne!(
            h_hor, h_nohor,
            "1-socket Horror vs non-Horror crafted state must NEVER collide in eval_cache"
        );

        // 2. Jewellery (`base_es == 0`): +40 Flat ES vs +40% Max ES (both have out[0] == 40.0)
        let meta_am = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            base_es: 0,
            ..ItemMeta::default()
        };
        let st_flat = CraftState::from_slice(&[pack_mod(0, FAM_FLAT_ES, 1, 70, 40, 0)]);
        let st_pct = CraftState::from_slice(&[pack_mod(0, FAM_PCT_ES, 1, 70, 40, 0)]);
        let (h_flat, _) = eval_feature_hash_and_vec(&st_flat, &meta_am, true, &mut x1);
        let (h_pct, _) = eval_feature_hash_and_vec(&st_pct, &meta_am, true, &mut x2);
        assert_ne!(
            h_flat, h_pct,
            "Jewellery Flat ES vs %ES with equal out[0] must NEVER collide in eval_cache"
        );

        // 3. Ring: player FAM_ATK_SPEED (zeroed on Minion Crit Ring) vs no AS must NOT collide
        let root_crit = pack_mod(1, FAM_CRIT_CHANCE, 1, 76, 8, 0);
        let mut meta_ring = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 82,
            ..ItemMeta::default()
        };
        meta_ring.root_mod_minion_scores[0] = (root_crit, 80.0);
        let st_ply_as = CraftState::from_slice(&[
            root_crit,
            pack_mod(1, FAM_ATK_SPEED, 1, 72, 10, 0),
        ]);
        let st_dead = CraftState::from_slice(&[
            root_crit,
            pack_mod(1, FAM_DEAD_S, 1, 72, 0, 0),
        ]);
        let (h_pas, _) = eval_feature_hash_and_vec(&st_ply_as, &meta_ring, true, &mut x1);
        let (h_dead, _) = eval_feature_hash_and_vec(&st_dead, &meta_ring, true, &mut x2);
        assert_ne!(
            h_pas, h_dead,
            "Ring player FAM_ATK_SPEED vs dead suffix must NEVER collide in eval_cache"
        );

        // 4. Fractional feature quantization (`(val * 100.0).round() as i64`) distinguishes decimals
        let mut meta_br = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 82,
            is_breach_ring: true,
            actual_quality: 40,
            quality: 40,
            ..ItemMeta::default()
        };
        meta_br.extra_bonus[3] = 0.25;
        let st_min = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 70, 1, 0)]);
        let (h_dec1, _) = eval_feature_hash_and_vec(&st_min, &meta_br, false, &mut x1);
        meta_br.extra_bonus[3] = 0.75;
        let (h_dec2, _) = eval_feature_hash_and_vec(&st_min, &meta_br, false, &mut x2);
        assert_ne!(
            h_dec1, h_dec2,
            "1.25 vs 1.75 feature values must NOT collide under (val * 100.0).round() quantization"
        );
    }
}
