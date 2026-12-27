//! Slot capabilities, catalyst specs, essence tables, `ModPools`, and risk configuration.

use serde::{Deserialize, Serialize};

use crate::poe2db::PooledTier;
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
        } else if slot_id == SLOT_QUIVER
            || is_claw
            || is_axe_or_flail
        {
            (0, 0, Vec::new())
        } else if slot_id == SLOT_JEWEL {
            // Verified PoE2 1.0.1 ConquerorsCurrencyTypes.datc64: Bloodstone of Sevira
            // (`conquerors_vampire_jewel_mod`, no `min_mod_ilvl` gate) is legal on Magic/Rare Jewels.
            (
                1,
                1,
                vec![(1.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 1, 0, FLG_FRAC))],
            )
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
    /// Every ordinary family on each side (`[0]` = Prefix, `[1]` = Suffix). `A|B` is one mod in two groups.
    pub ordinary_families: [Vec<String>; 2],
    /// Every Desecrated-only mod on each side; `name` says which Abyssal Lord it is from.
    pub desecrated_only: [Vec<PooledTier>; 2],
    pub caps: SlotCapabilities,
    /// Exact `(side, fam_id, tier, ilvl, val)` tier table from `poe2db_1_0.json` for `ACT_UPGRADE_FM`.
    pub tier_table: Vec<(u8, u8, u8, u8, u16)>,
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

    /// How many ordinary families and Desecrated-only mods the Well of Souls can offer on `side`: those that
    /// share no group with a mod the item holds, on either side.
    pub fn unveil_pool_counts(&self, side: u8, meta: &ItemMeta) -> (usize, usize) {
        let side = usize::from(side.min(1));
        let free = |family: &str| !family.split('|').any(|g| meta.holds_group(g));
        (
            self.ordinary_families[side].iter().filter(|f| free(f)).count(),
            self.desecrated_only[side].iter().filter(|m| free(&m.family)).count(),
        )
    }

    /// Whether `lord` (as in `ABYSSAL_LORD_OMENS`) has a Desecrated-only mod on `side`.
    pub fn has_lord_mod(&self, side: u8, lord: &str) -> bool {
        self.desecrated_only[usize::from(side.min(1))].iter().any(|m| m.name.contains(lord))
    }
}
