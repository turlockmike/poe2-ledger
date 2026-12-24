//! Composable PoE2 1.0 Orb × Omen Rules Engine.
//!
//! Instead of duplicating 48 bespoke `ACT_*` cases across legality, transitions,
//! omen resolution, and human labels, every PoE2 1.0 crafting currency and Omen
//! composes from orthogonal primitives:
//! - [`SideFilter`]: `Any | Prefix (Sinistral) | Suffix (Dextral)`
//! - [`OrbGrade`]: `Regular (i1) | Greater (i35/i44) | Perfect (i50/i70)`
//! - [`RemoveSelector`]: `AnyUnfrac(SideFilter) | LowestIlvl(SideFilter) | Desecrated | ExplicitEleRes`
//! - [`OrbOp`]: 12 clean PoE2 1.0 crafting operations
//!
//! All transitions, omen checks, and descriptions flow through this single source of truth.

use crate::solver::{
    ACT_ALCHEMY, ACT_ANCIENT_RIB_P, ACT_ANCIENT_RIB_S, ACT_ANNUL, ACT_ANNUL_P, ACT_ANNUL_S,
    ACT_AUGMENT, ACT_BLAZING_FLUX, ACT_CATALYSE_P, ACT_CATALYSE_S, ACT_CHAOS_1C, ACT_CHAOS_LOOP,
    ACT_CHILLING_FLUX, ACT_CRACKLING_FLUX, ACT_ELDRA, ACT_ERASURE_P, ACT_ERASURE_S,
    ACT_ESSENCE_DESEC_CYCLE_P, ACT_ESSENCE_DESEC_CYCLE_S, ACT_ESSENCE_RARE,
    ACT_ESSENCE_RARE_CROSS_P, ACT_ESSENCE_RARE_CROSS_S, ACT_EXALT_P, ACT_EXALT_P2, ACT_EXALT_S,
    ACT_EXALT_S2, ACT_FRACTURE, ACT_G_ESSENCE, ACT_GNAWED_RIB_P, ACT_GNAWED_RIB_S, ACT_HIDE_1,
    ACT_HIDE_2X_P, ACT_HIDE_2X_S, ACT_HIDE_35, ACT_HIDE_50, ACT_HIDE_S_1, ACT_HIDE_S_35,
    ACT_HIDE_S_50, ACT_LORD_DESEC, ACT_OMEN_LIGHT, ACT_REGAL, ACT_RIB_P, ACT_RIB_S,
    ACT_SOCKET_ASTRID, ACT_STOP, ACT_TRANSMUTE, ACT_UNVEIL_ECHO, ACT_UNVEIL_FM,
    ACT_UNVEIL_NO_ECHO, ACT_UPGRADE_FM, ACT_VOID_FLUX, ACT_WHITTLE_ERASURE_P,
    ACT_WHITTLE_ERASURE_S, ACT_WHITTLE_G, ACT_WHITTLE_P, Action, CATALYST_SPECS,
    CycleEssenceEntry, ModPools, SlotCapabilities, SolverPrices, abbreviate_cycle_essence,
    add_trans, coalesce_trans, describe_mod_token, prune_states_top_k, resolve_caps,
};
use crate::state::{
    CAT_JEWEL, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, CraftState, FAM_DEAD_P, FAM_DEAD_S,
    FAM_DESEC_RES_T1, FAM_DESEC_S, FAM_DESEC_VEIL, FAM_DESEC_VEIL_ANC_P, FAM_DESEC_VEIL_ANC_S,
    FAM_DESEC_VEIL_P, FAM_ELDRA_DECOMP, FAM_ELDRA_VEIL, FAM_GOOD_CHAOS_RES, FAM_GOOD_RES,
    FAM_GOOD_RES_T1, FAM_HIDE1_VEIL, FAM_HIDE35_VEIL, FAM_HIDE50_VEIL, FAM_LORD_AMANAMU_VEIL,
    FAM_LORD_KURGAL_VEIL, FAM_LORD_ULAMAN_VEIL, FAM_SEVIRA_VEIL, FLG_CRAFTED, FLG_DESEC,
    FLG_FM_VEILED, FLG_FRAC, FLG_VEILED, ItemMeta, SLOT_AMULET, SLOT_BELT, SLOT_RING,
    SLOT_SCEPTRE, is_chase_family, mod_dead_priority, mod_fam, mod_fams_collide,
    mod_flags, mod_ilvl, mod_side, mod_tier, mod_val, pack_mod,
    slot_category,
};

pub const ABYSSAL_LORD_OMENS: &[(&str, &str)] = &[
    ("Omen of the Sovereign", "Ulaman"),
    ("Omen of the Liege", "Amanamu"),
    ("Omen of the Blackblooded", "Kurgal"),
];

/// Side restriction applied by directional Omens (`Sinistral` = Prefix, `Dextral` = Suffix).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SideFilter {
    Any,
    Prefix,
    Suffix,
}

impl SideFilter {
    #[inline]
    pub const fn from_side(side: u8) -> Self {
        if side == 0 {
            Self::Prefix
        } else {
            Self::Suffix
        }
    }

    #[inline]
    pub const fn matches(self, side: u8) -> bool {
        match self {
            Self::Any => true,
            Self::Prefix => side == 0,
            Self::Suffix => side == 1,
        }
    }

    #[inline]
    pub const fn side_u8(self) -> Option<u8> {
        match self {
            Self::Any => None,
            Self::Prefix => Some(0),
            Self::Suffix => Some(1),
        }
    }

    #[inline]
    pub const fn short(self) -> &'static str {
        match self {
            Self::Any => "P/S",
            Self::Prefix => "P",
            Self::Suffix => "S",
        }
    }

    #[inline]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Any => "Modifier",
            Self::Prefix => "Prefix",
            Self::Suffix => "Suffix",
        }
    }

    #[inline]
    pub const fn omen_prefix(self) -> &'static str {
        match self {
            Self::Any => "",
            Self::Prefix => "Sinistral",
            Self::Suffix => "Dextral",
        }
    }
}

/// PoE2 1.0 currency tier (`Regular` / `Greater` / `Perfect`) controlling `min_ilvl` with Family Retention.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum OrbGrade {
    Regular,
    Greater,
    Perfect,
}

impl OrbGrade {
    /// Minimum mod level for Rare-item currencies (Chaos, Exalt, Regal, Forgemark).
    #[inline]
    pub const fn rare_min_ilvl(self) -> u8 {
        match self {
            Self::Regular => 0,
            Self::Greater => 35,
            Self::Perfect => 50,
        }
    }

    /// Minimum mod level for Normal/Magic upgrade currencies (Transmute, Augment).
    #[inline]
    pub const fn magic_min_ilvl(self) -> u8 {
        match self {
            Self::Regular => 0,
            Self::Greater => 44,
            Self::Perfect => 70,
        }
    }

    #[inline]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Greater => "Greater",
            Self::Perfect => "Perfect",
        }
    }

    #[inline]
    pub const fn chaos_name(self) -> &'static str {
        match self {
            Self::Regular => "Chaos Orb",
            Self::Greater => "Greater Chaos Orb",
            Self::Perfect => "Perfect Chaos Orb",
        }
    }

    #[inline]
    pub const fn chaos_short(self) -> &'static str {
        match self {
            Self::Regular => "Chaos",
            Self::Greater => "Greater Chaos",
            Self::Perfect => "Perfect Chaos",
        }
    }

    #[inline]
    pub const fn exalt_short(self) -> &'static str {
        match self {
            Self::Regular => "Exalt",
            Self::Greater => "Greater Exalt",
            Self::Perfect => "Perfect Exalt",
        }
    }
}

/// Composable modifier removal selector shared by Chaos, Whittling, Erasure, Annul, and Omen of Light.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum RemoveSelector {
    /// Any unfractured modifier matching `SideFilter` (uniform random among candidates).
    AnyUnfrac(SideFilter),
    /// Lowest-`ilvl` unfractured modifier(s) matching `SideFilter` (`Omen of Whittling`, optionally stacked with `Sinistral/Dextral Erasure`).
    LowestIlvl(SideFilter),
    /// Unfractured Desecrated modifier (`Omen of Light`).
    Desecrated,
    /// Unfractured explicit non-crafted Elemental Resistance (`Void`/`Blazing`/`Chilling`/`Crackling Flux`).
    ExplicitEleRes,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum BoneGrade {
    Preserved,
    Ancient,
    Gnawed,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ForgemarkKind {
    Tier1,
    Tier35,
    Tier50,
    Bloodvial { is_sevira: bool },
    Upgrade,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ResFluxKind {
    Void,
    Blazing,
    Chilling,
    Crackling,
}

impl ResFluxKind {
    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Void => "Void Flux",
            Self::Blazing => "Blazing Flux",
            Self::Chilling => "Chilling Flux",
            Self::Crackling => "Crackling Flux",
        }
    }

    #[inline]
    pub const fn target_label(self) -> &'static str {
        match self {
            Self::Void => "Chaos Resistance",
            Self::Blazing => "Fire Resistance",
            Self::Chilling => "Cold Resistance",
            Self::Crackling => "Lightning Resistance",
        }
    }
}

/// First-principles PoE2 1.0 crafting operation decoded from [`Action`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum OrbOp {
    Stop,
    Transmute {
        grade: OrbGrade,
    },
    Augment {
        grade: OrbGrade,
    },
    Regal {
        grade: OrbGrade,
    },
    Alchemy,
    Exalt {
        grade: OrbGrade,
        side: SideFilter,
        count: u8,
        catalyst_idx: Option<usize>,
    },
    Chaos {
        grade: OrbGrade,
        remove: RemoveSelector,
    },
    Annul {
        remove: RemoveSelector,
    },
    Essence {
        idx: usize,
        is_magic_upgrade: bool,
        use_side_omen: bool,
        /// Which side to remove a modifier from (`Any` = same side as `ess.side`;
        /// `Prefix`/`Suffix` opposite `ess.side` = cross-side Crystallisation into open `ess.side`).
        remove_side: SideFilter,
    },
    /// Socket `Astrid's Creativity` permanently into 1 rune socket (consumes 1 Iron Rune slot,
    /// raises effective Crafted/Essence/Alloy cap from 1 -> 2).
    SocketAstrid,
    Forgemark {
        kind: ForgemarkKind,
        target_idx: i8,
    },
    /// Stacked 2x Forgemark on 2 distinct non-fractured, non-desecrated mods on the same side
    /// before Single Reveal (cost = `2x` orb price, fractures both simultaneously at 0% risk to kept mods).
    ForgemarkStacked2 {
        kind: ForgemarkKind,
        target_idx1: i8,
        target_idx2: i8,
    },
    RevealForgemarks,
    Desecrate {
        bone: BoneGrade,
        side: u8,
        lord_idx: Option<usize>,
    },
    Unveil {
        echo: bool,
    },
    ResFlux {
        flux: ResFluxKind,
    },
    Fracture,
    /// Double-Fracture Essence-Desecration Cycle ("Free Omen of Light" Loop):
    /// scrubs the lone unfractured mod on a full `max_side(s) - 1`-fractured side with the
    /// cheapest non-colliding Perfect Essence / Alloy, then deterministically replaces it via
    /// `Sinistral/Dextral Necromancy + Bone (+ optional Abyssal Lord Omen)` and unveils.
    EssenceDesecCycle {
        side: u8,
        target_idx: i8,
        bone_name: &'static str,
        min_ilvl: u8,
        lord_idx: Option<usize>,
    },
}

/// Decode a compact `Action` into its composable [`OrbOp`] representation.
#[inline]
pub fn decode_orb_op(act: &Action, meta: &ItemMeta) -> OrbOp {
    let gp = if act.grade_perfect {
        OrbGrade::Perfect
    } else {
        OrbGrade::Greater
    };
    let idx = act.target_idx.max(0) as usize;
    match act.kind {
        ACT_STOP | ACT_CHAOS_LOOP => OrbOp::Stop,
        ACT_TRANSMUTE => OrbOp::Transmute { grade: gp },
        ACT_AUGMENT => OrbOp::Augment { grade: gp },
        ACT_REGAL => OrbOp::Regal { grade: gp },
        ACT_ALCHEMY => OrbOp::Alchemy,
        ACT_EXALT_P | ACT_EXALT_P2 | ACT_EXALT_S | ACT_EXALT_S2 => OrbOp::Exalt {
            grade: gp,
            side: if matches!(act.kind, ACT_EXALT_P | ACT_EXALT_P2) {
                SideFilter::Prefix
            } else {
                SideFilter::Suffix
            },
            count: if matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) {
                2
            } else {
                1
            },
            catalyst_idx: None,
        },
        ACT_CATALYSE_P | ACT_CATALYSE_S => OrbOp::Exalt {
            grade: gp,
            side: if act.kind == ACT_CATALYSE_P {
                SideFilter::Prefix
            } else {
                SideFilter::Suffix
            },
            count: 1,
            catalyst_idx: Some(idx),
        },
        ACT_CHAOS_1C => OrbOp::Chaos {
            grade: match act.target_idx {
                1 => OrbGrade::Greater,
                2 => OrbGrade::Perfect,
                _ => OrbGrade::Regular,
            },
            remove: RemoveSelector::AnyUnfrac(SideFilter::Any),
        },
        ACT_WHITTLE_G | ACT_WHITTLE_P => OrbOp::Chaos {
            grade: if act.kind == ACT_WHITTLE_P {
                OrbGrade::Perfect
            } else if act.target_idx == 1 {
                OrbGrade::Regular
            } else {
                OrbGrade::Greater
            },
            remove: RemoveSelector::LowestIlvl(SideFilter::Any),
        },
        ACT_ERASURE_P | ACT_ERASURE_S => OrbOp::Chaos {
            grade: if act.grade_perfect {
                OrbGrade::Perfect
            } else if act.target_idx == 1 {
                OrbGrade::Regular
            } else {
                OrbGrade::Greater
            },
            remove: RemoveSelector::AnyUnfrac(if act.kind == ACT_ERASURE_P {
                SideFilter::Prefix
            } else {
                SideFilter::Suffix
            }),
        },
        ACT_WHITTLE_ERASURE_P | ACT_WHITTLE_ERASURE_S => OrbOp::Chaos {
            grade: if act.grade_perfect {
                OrbGrade::Perfect
            } else if act.target_idx == 1 {
                OrbGrade::Regular
            } else {
                OrbGrade::Greater
            },
            remove: RemoveSelector::LowestIlvl(if act.kind == ACT_WHITTLE_ERASURE_P {
                SideFilter::Prefix
            } else {
                SideFilter::Suffix
            }),
        },
        ACT_ANNUL => OrbOp::Annul { remove: RemoveSelector::AnyUnfrac(SideFilter::Any) },
        ACT_ANNUL_P => OrbOp::Annul { remove: RemoveSelector::AnyUnfrac(SideFilter::Prefix) },
        ACT_ANNUL_S => OrbOp::Annul { remove: RemoveSelector::AnyUnfrac(SideFilter::Suffix) },
        ACT_OMEN_LIGHT => OrbOp::Annul { remove: RemoveSelector::Desecrated },
        ACT_G_ESSENCE => OrbOp::Essence {
            idx,
            is_magic_upgrade: true,
            use_side_omen: false,
            remove_side: SideFilter::Any,
        },
        ACT_ESSENCE_RARE => OrbOp::Essence {
            idx,
            is_magic_upgrade: false,
            use_side_omen: act.grade_perfect,
            remove_side: SideFilter::Any,
        },
        ACT_ESSENCE_RARE_CROSS_P => OrbOp::Essence {
            idx,
            is_magic_upgrade: false,
            use_side_omen: act.grade_perfect,
            remove_side: SideFilter::Prefix,
        },
        ACT_ESSENCE_RARE_CROSS_S => OrbOp::Essence {
            idx,
            is_magic_upgrade: false,
            use_side_omen: act.grade_perfect,
            remove_side: SideFilter::Suffix,
        },
        ACT_SOCKET_ASTRID => OrbOp::SocketAstrid,
        ACT_HIDE_1 | ACT_HIDE_S_1 | ACT_HIDE_35 | ACT_HIDE_S_35 | ACT_HIDE_50 | ACT_HIDE_S_50 => {
            let kind = match act.kind {
                ACT_HIDE_1 | ACT_HIDE_S_1 => ForgemarkKind::Tier1,
                ACT_HIDE_50 | ACT_HIDE_S_50 => ForgemarkKind::Tier50,
                _ => ForgemarkKind::Tier35,
            };
            OrbOp::Forgemark { kind, target_idx: act.target_idx }
        }
        ACT_HIDE_2X_P | ACT_HIDE_2X_S => {
            let kind = if act.grade_perfect {
                ForgemarkKind::Tier50
            } else {
                ForgemarkKind::Tier35
            };
            OrbOp::ForgemarkStacked2 {
                kind,
                target_idx1: (act.target_idx >> 3) & 7,
                target_idx2: act.target_idx & 7,
            }
        }
        ACT_ELDRA => OrbOp::Forgemark {
            kind: ForgemarkKind::Bloodvial {
                is_sevira: meta.slot_id == SLOT_AMULET && act.grade_perfect,
            },
            target_idx: act.target_idx,
        },
        ACT_UPGRADE_FM => OrbOp::Forgemark {
            kind: ForgemarkKind::Upgrade,
            target_idx: act.target_idx,
        },
        ACT_UNVEIL_FM => OrbOp::RevealForgemarks,
        ACT_RIB_P | ACT_RIB_S | ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S | ACT_GNAWED_RIB_P
        | ACT_GNAWED_RIB_S => OrbOp::Desecrate {
            bone: match act.kind {
                ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S => BoneGrade::Ancient,
                ACT_GNAWED_RIB_P | ACT_GNAWED_RIB_S => BoneGrade::Gnawed,
                _ => BoneGrade::Preserved,
            },
            side: u8::from(matches!(act.kind, ACT_RIB_S | ACT_ANCIENT_RIB_S | ACT_GNAWED_RIB_S)),
            lord_idx: None,
        },
        ACT_LORD_DESEC => OrbOp::Desecrate {
            bone: BoneGrade::Preserved,
            side: u8::from(act.grade_perfect),
            lord_idx: Some(idx),
        },
        ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO => OrbOp::Unveil {
            echo: act.kind == ACT_UNVEIL_ECHO,
        },
        ACT_VOID_FLUX => OrbOp::ResFlux { flux: ResFluxKind::Void },
        ACT_BLAZING_FLUX => OrbOp::ResFlux { flux: ResFluxKind::Blazing },
        ACT_CHILLING_FLUX => OrbOp::ResFlux { flux: ResFluxKind::Chilling },
        ACT_CRACKLING_FLUX => OrbOp::ResFlux { flux: ResFluxKind::Crackling },
        ACT_FRACTURE => OrbOp::Fracture,
        ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S => {
            let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
            let (pres_nm, _, _) = slot_bone_names(meta.slot_id);
            OrbOp::EssenceDesecCycle {
                side,
                target_idx: act.target_idx,
                bone_name: pres_nm,
                min_ilvl: 0,
                lord_idx: None,
            }
        }
        _ => OrbOp::Stop,
    }
}

// =========================================================================
// Slot-Specific Currency Name Lookups (Data Table)
// =========================================================================

pub(crate) fn slot_forgemark_names_for_meta(
    meta: &ItemMeta,
) -> (&'static str, &'static str, &'static str, &'static str) {
    let (fm35, fm50, mut bv, bone) = slot_forgemark_names(meta.slot_id);
    if matches!(
        meta.canonical_slot_key(),
        Some("One-Hand Axe" | "Two-Hand Axe" | "Claw" | "Flail" | "Trap")
    ) {
        bv = "";
    }
    (fm35, fm50, bv, bone)
}

pub(crate) fn slot_forgemark_names(
    slot_id: u8,
) -> (&'static str, &'static str, &'static str, &'static str) {
    if slot_id == SLOT_BELT {
        return (
            "Incurable Hide",
            "Undying Hide",
            "Bloodvial of Sevira",
            "Preserved Collarbone",
        );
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
        CAT_QUIVER => ("Sanguine Iron", "Sovereign Iron", "", "Preserved Jawbone"),
        CAT_JEWEL => ("Raw Bloodstone", "Raw Bloodstone", "", "Preserved Cranium"),
        _ => (
            "Incurable Hide",
            "Undying Hide",
            "Bloodvial of Eldra",
            "Preserved Rib",
        ),
    }
}

pub(crate) fn slot_scarlet_fm_name(slot_id: u8) -> &'static str {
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

pub(crate) fn slot_bone_names(slot_id: u8) -> (&'static str, &'static str, &'static str) {
    match slot_category(slot_id) {
        CAT_JEWELLERY => (
            "Preserved Collarbone",
            "Ancient Collarbone",
            "Gnawed Collarbone",
        ),
        CAT_WEAPON | CAT_QUIVER => ("Preserved Jawbone", "Ancient Jawbone", "Gnawed Jawbone"),
        CAT_JEWEL => ("Preserved Cranium", "", ""),
        _ => ("Preserved Rib", "Ancient Rib", "Gnawed Rib"),
    }
}

pub(crate) fn slot_upgrade_fm_names(slot_id: u8) -> (&'static str, &'static [&'static str]) {
    match slot_category(slot_id) {
        CAT_JEWELLERY if slot_id != SLOT_BELT => {
            ("Sanguar Oil", &["Sanguar Oil", "Crimson Silver"])
        }
        CAT_WEAPON | CAT_QUIVER => ("Sanguar Resin", &["Sanguar Resin", "Crimson Copper"]),
        _ => ("Sanguar Thread", &["Sanguar Thread", "Crimson Leather"]),
    }
}

// =========================================================================
// Core Composable Primitives: Removal Selector + Weighted Pool Roll
// =========================================================================

/// Select the indices of all candidate modifiers targeted for removal by `sel` (uniformly chosen).
/// Also returns the minimum `ilvl` when `sel` is `LowestIlvl` (else `0`).
pub fn select_remove_indices(st: &CraftState, sel: RemoveSelector) -> ([usize; 6], usize, u8) {
    let mut idxs = [0usize; 6];
    let mut cnt = 0usize;
    match sel {
        RemoveSelector::AnyUnfrac(side_f) => {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0 && side_f.matches(mod_side(m)) {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, 0)
        }
        RemoveSelector::LowestIlvl(side_f) => {
            // Unrevealed Forgemark/Bloodmark veils (`FLG_FM_VEILED`) are NOT fractured yet and do NOT
            // shield or shift `Omen of Whittling` targeting.
            let skip_mask = FLG_FRAC | FLG_VEILED;
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & skip_mask) == 0
                    && side_f.matches(mod_side(m))
                    && mod_ilvl(m) > 0
                    && mod_ilvl(m) < lo_i
                {
                    lo_i = mod_ilvl(m);
                }
            }
            if lo_i == 255 {
                return (idxs, 0, 255);
            }
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & skip_mask) == 0
                    && side_f.matches(mod_side(m))
                    && mod_ilvl(m) == lo_i
                {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, lo_i)
        }
        RemoveSelector::Desecrated => {
            for i in 0..(st.len as usize) {
                let f = mod_flags(st.mods[i]);
                if (f & (FLG_DESEC | FLG_VEILED)) != 0 && (f & FLG_FRAC) == 0 {
                    idxs[cnt] = i;
                    cnt += 1;
                    break;
                }
            }
            (idxs, cnt, 0)
        }
        RemoveSelector::ExplicitEleRes => {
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
            (idxs, cnt, 0)
        }
    }
}

/// Add ONE random modifier from `pools` onto `base` according to `side`, `min_ilvl`, optional `catalyst_bit`,
/// and `fractured` flag, scaling all emitted probabilities by `prob_scale`.
/// When `dedup_linear` is false, entries are pushed directly (caller MUST call `coalesce_trans(out)`).
#[allow(clippy::too_many_arguments)]
fn roll_one_mod_raw_into(
    base: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    side: SideFilter,
    min_ilvl: u8,
    fractured: bool,
    catalyst_bit: u16,
    prob_scale: f64,
    dedup_linear: bool,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    #[inline]
    fn push_one(out: &mut Vec<(f64, CraftState)>, p: f64, ns: CraftState, dedup_linear: bool) {
        if dedup_linear {
            add_trans(out, p, ns);
        } else if p > 1e-12 {
            out.push((p, ns));
        }
    }
    match side {
        SideFilter::Prefix => {
            let blk = base.prefix_blocked_mask();
            let (bg, bgn) = pools.blocked_group_ids(base, meta, 0);
            if catalyst_bit != 0 {
                pools.prefix_outcomes_catalysed_with_groups(min_ilvl, blk, &bg[..bgn], catalyst_bit, pbuf);
            } else {
                pools.prefix_outcomes_with_groups(min_ilvl, blk, &bg[..bgn], fractured, pbuf);
            }
            for &(pr, tok) in pbuf.iter() {
                push_one(out, prob_scale * pr, base.with_added(tok), dedup_linear);
            }
        }
        SideFilter::Suffix => {
            let sblk = base.suffix_blocked_mask();
            let (sbg, sbgn) = pools.blocked_group_ids(base, meta, 1);
            if catalyst_bit != 0 {
                pools.suffix_outcomes_catalysed_with_groups(min_ilvl, sblk, &sbg[..sbgn], catalyst_bit, pbuf);
            } else {
                pools.suffix_outcomes_with_groups(min_ilvl, sblk, &sbg[..sbgn], fractured, pbuf);
            }
            for &(pr, tok) in pbuf.iter() {
                push_one(out, prob_scale * pr, base.with_added(tok), dedup_linear);
            }
        }
        SideFilter::Any => {
            let (op, os) = base.open_ps_for(meta);
            let p_open = op > 0;
            let s_open = os > 0;
            let blk = base.prefix_blocked_mask();
            let sblk = base.suffix_blocked_mask();
            let (pbg, pbgn) = pools.blocked_group_ids(base, meta, 0);
            let (sbg, sbgn) = pools.blocked_group_ids(base, meta, 1);
            if p_open {
                pools.prefix_outcomes_with_groups(min_ilvl, blk, &pbg[..pbgn], fractured, pbuf);
            } else {
                pbuf.clear();
            }
            if s_open {
                pools.suffix_outcomes_with_groups(min_ilvl, sblk, &sbg[..sbgn], fractured, pbuf2);
            } else {
                pbuf2.clear();
            }
            let p_w = if p_open && !pbuf.is_empty() {
                pools.unblocked_prefix_weight_with_groups(min_ilvl, blk, &pbg[..pbgn])
            } else {
                0.0
            };
            let s_w = if s_open && !pbuf2.is_empty() {
                pools.unblocked_suffix_weight_with_groups(min_ilvl, sblk, &sbg[..sbgn])
            } else {
                0.0
            };
            let tot = p_w + s_w;
            let p_share = if tot > 0.0 {
                p_w / tot
            } else if !pbuf.is_empty() && !pbuf2.is_empty() {
                0.5
            } else if !pbuf.is_empty() {
                1.0
            } else {
                0.0
            };
            if p_share > 0.0 {
                for &(pr, tok) in pbuf.iter() {
                    push_one(
                        out,
                        prob_scale * p_share * pr,
                        base.with_added(tok),
                        dedup_linear,
                    );
                }
            }
            if 1.0 - p_share > 0.0 {
                for &(pr, tok) in pbuf2.iter() {
                    push_one(
                        out,
                        prob_scale * (1.0 - p_share) * pr,
                        base.with_added(tok),
                        dedup_linear,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn roll_one_mod_into(
    base: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    side: SideFilter,
    min_ilvl: u8,
    fractured: bool,
    catalyst_bit: u16,
    prob_scale: f64,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    roll_one_mod_raw_into(
        base,
        meta,
        pools,
        side,
        min_ilvl,
        fractured,
        catalyst_bit,
        prob_scale,
        true,
        pbuf,
        pbuf2,
        out,
    );
}

// =========================================================================
// Unified Transition Engine (Replaces 874 lines of duplicated match arms!)
// =========================================================================

pub fn apply_orb_op(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: &ModPools,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    out.clear();
    if act.kind == ACT_CHAOS_LOOP {
        return;
    }
    let cat = slot_category(meta.slot_id);
    let caps = resolve_caps(meta, Some(pools));
    let op = decode_orb_op(act, meta);

    match op {
        OrbOp::Stop => out.push((1.0, *st)),

        OrbOp::Transmute { grade } => {
            let magic = st.as_magic();
            roll_one_mod_into(
                &magic,
                meta,
                pools,
                SideFilter::Any,
                grade.magic_min_ilvl(),
                false,
                0,
                1.0,
                pbuf,
                pbuf2,
                out,
            );
        }

        OrbOp::Augment { grade } => {
            let min_i = grade.magic_min_ilvl();
            let (p_cnt, s_cnt) = st.count_ps();
            let side = if p_cnt < 1 {
                SideFilter::Prefix
            } else if s_cnt < 1 {
                SideFilter::Suffix
            } else {
                out.push((1.0, *st));
                return;
            };
            roll_one_mod_into(st, meta, pools, side, min_i, false, 0, 1.0, pbuf, pbuf2, out);
            if out.is_empty() && min_i > 0 {
                roll_one_mod_into(st, meta, pools, side, 0, false, 0, 1.0, pbuf, pbuf2, out);
            }
        }

        OrbOp::Regal { grade } => {
            let rare = st.as_rare();
            roll_one_mod_into(
                &rare,
                meta,
                pools,
                SideFilter::Any,
                grade.rare_min_ilvl(),
                false,
                0,
                1.0,
                pbuf,
                pbuf2,
                out,
            );
        }

        OrbOp::Alchemy => apply_alchemy(st, meta, pools, pbuf, out),

        OrbOp::Exalt {
            grade,
            side,
            count,
            catalyst_idx,
        } => {
            let min_i = grade.rare_min_ilvl();
            let cat_bit = catalyst_idx
                .and_then(|ci| CATALYST_SPECS.get(ci))
                .map_or(0, |&(b, _)| b);
            if count <= 1 {
                roll_one_mod_raw_into(
                    st, meta, pools, side, min_i, false, cat_bit, 1.0, false, pbuf, pbuf2, out,
                );
                coalesce_trans(out);
            } else {
                let mut step1 = Vec::with_capacity(32);
                roll_one_mod_raw_into(
                    st, meta, pools, side, min_i, false, cat_bit, 1.0, false, pbuf, pbuf2, &mut step1,
                );
                coalesce_trans(&mut step1);
                if step1.len() > 24 {
                    prune_states_top_k(&mut step1, 24);
                }
                for &(pr1, ns1) in &step1 {
                    roll_one_mod_raw_into(
                        &ns1, meta, pools, side, min_i, false, cat_bit, pr1, false, pbuf, pbuf2, out,
                    );
                }
                coalesce_trans(out);
                if out.len() > 28 {
                    prune_states_top_k(out, 28);
                }
            }
        }

        // ONE unified Chaos transition handles Regular/Greater/Perfect Chaos,
        // Omen of Whittling, Sinistral/Dextral Erasure, AND stacked Whittling + Erasure!
        OrbOp::Chaos { grade, remove } => {
            let (idxs, cnt, _) = select_remove_indices(st, remove);
            if cnt == 0 {
                return;
            }
            let min_i = grade.rare_min_ilvl();
            let p_rem = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                let tmp = st.with_removed(idx);
                roll_one_mod_raw_into(
                    &tmp,
                    meta,
                    pools,
                    SideFilter::Any,
                    min_i,
                    false,
                    0,
                    p_rem,
                    false,
                    pbuf,
                    pbuf2,
                    out,
                );
            }
            coalesce_trans(out);
            if out.len() > 28 {
                prune_states_top_k(out, 28);
            }
        }

        // ONE unified Annul transition handles Plain Annul, Sinistral/Dextral Annul, and Omen of Light!
        OrbOp::Annul { remove } => {
            let (idxs, cnt, _) = select_remove_indices(st, remove);
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                add_trans(out, pr, st.with_removed(idx));
            }
        }

        OrbOp::Essence {
            idx,
            is_magic_upgrade,
            remove_side,
            ..
        } => {
            let Some(ess) = caps.essences.get(idx) else {
                return;
            };
            // Verified live PoE2 1.0: BOTH Greater Essences (Magic -> Rare) and Perfect/Corrupted
            // Essences (Rare -> Rare) stamp `FLG_CRAFTED`, consuming the 1/1 Crafted modifier cap.
            // `Essence of the Breach` (`+20% to Maximum Quality`) ALSO fractures its added mod
            // (`{ Fractured Crafted Prefix Modifier "Breachlord's" }`), making the item a
            // `Fractured Item` so NO Forgemark / Hide / Bloodvial / Fracturing Orb can be used
            // afterwards, and protecting `+20% Max Quality` from Annul/Chaos/Whittling!
            let flg = if ess.name.eq_ignore_ascii_case("Essence of the Breach") {
                FLG_CRAFTED | FLG_FRAC
            } else {
                FLG_CRAFTED
            };
            let tok = pack_mod(ess.side, ess.fam, ess.tier, ess.ilvl, ess.val, flg);
            if is_magic_upgrade {
                out.push((1.0, st.as_rare().with_added(tok)));
                return;
            }
            let same_f = SideFilter::from_side(ess.side);
            let eff_remove_side = if remove_side == SideFilter::Any {
                same_f
            } else {
                remove_side
            };
            if eff_remove_side != same_f {
                // Cross-side Crystallisation requires an open slot on `ess.side`.
                let (op, os) = st.open_ps_for(meta);
                let open_same = if ess.side == 0 { op } else { os };
                if open_same == 0 {
                    return;
                }
            }
            let (idxs, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(eff_remove_side));
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &rm in idxs.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(rm, tok));
            }
        }

        OrbOp::SocketAstrid => {
            if !meta.corrupted
                && st.is_rare()
                && meta.sockets >= 1
                && st.eff_astrids_rune_sockets(meta) == 0
                && st.eff_crafted_mod_cap(meta) == 1
            {
                out.push((1.0, st.with_astrid_socketed()));
            }
        }

        OrbOp::Forgemark { kind, target_idx } => {
            if target_idx < 0 || (target_idx as usize) >= (st.len as usize) {
                return;
            }
            let idx = target_idx as usize;
            let m = st.mods[idx];
            match kind {
                ForgemarkKind::Upgrade => {
                    if meta.ilvl > 35 || mod_tier(m) < 2 {
                        return;
                    }
                    let (side, fam) = (mod_side(m), mod_fam(m));
                    let Some((new_t, new_ilvl, new_v)) =
                        pools.next_tier_upgrade(side, fam, mod_tier(m), mod_val(m))
                    else {
                        return;
                    };
                    let new_flg =
                        (mod_flags(m) & !(FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) | FLG_FRAC;
                    let upg =
                        pack_mod(side, fam, new_t, mod_ilvl(m).max(new_ilvl), new_v, new_flg);
                    out.push((1.0, st.with_replaced(idx, upg)));
                }
                ForgemarkKind::Bloodvial { is_sevira } => {
                    let fam = if is_sevira {
                        FAM_SEVIRA_VEIL
                    } else {
                        FAM_ELDRA_VEIL
                    };
                    let veil = pack_mod(1, fam, 0, 65, 0, FLG_FM_VEILED);
                    out.push((1.0, st.with_replaced(idx, veil)));
                }
                ForgemarkKind::Tier1 | ForgemarkKind::Tier35 | ForgemarkKind::Tier50 => {
                    if kind == ForgemarkKind::Tier1 && meta.ilvl > 64 {
                        return;
                    }
                    let fam = match kind {
                        ForgemarkKind::Tier1 => FAM_HIDE1_VEIL,
                        ForgemarkKind::Tier50 => FAM_HIDE50_VEIL,
                        _ => FAM_HIDE35_VEIL,
                    };
                    let veil = pack_mod(mod_side(m), fam, 0, 65, 0, FLG_FM_VEILED);
                    out.push((1.0, st.with_replaced(idx, veil)));
                }
            }
        }

        OrbOp::ForgemarkStacked2 {
            kind,
            target_idx1,
            target_idx2,
        } => {
            if target_idx1 < 0
                || target_idx2 < 0
                || target_idx1 == target_idx2
                || (target_idx1 as usize) >= (st.len as usize)
                || (target_idx2 as usize) >= (st.len as usize)
            {
                return;
            }
            let (i1, i2) = (target_idx1 as usize, target_idx2 as usize);
            let (m1, m2) = (st.mods[i1], st.mods[i2]);
            let locked_mask = FLG_FRAC | FLG_VEILED | FLG_FM_VEILED;
            if (mod_flags(m1) & locked_mask) != 0 || (mod_flags(m2) & locked_mask) != 0 {
                return;
            }
            let vfam = match kind {
                ForgemarkKind::Tier50 => FAM_HIDE50_VEIL,
                _ => FAM_HIDE35_VEIL,
            };
            let v1 = pack_mod(mod_side(m1), vfam, 0, 65, 0, FLG_FM_VEILED);
            let v2 = pack_mod(mod_side(m2), vfam, 0, 65, 0, FLG_FM_VEILED);
            let mut st_veiled = st.empty_preserving_meta();
            for i in 0..(st.len as usize) {
                if i == i1 {
                    st_veiled = st_veiled.with_added(v1);
                } else if i == i2 {
                    st_veiled = st_veiled.with_added(v2);
                } else {
                    st_veiled = st_veiled.with_added(st.mods[i]);
                }
            }
            apply_forgemark_reveal(&st_veiled, meta, cat, pools, &caps, true, pbuf, out);
        }

        OrbOp::RevealForgemarks => {
            apply_forgemark_reveal(st, meta, cat, pools, &caps, false, pbuf, out);
        }

        // ONE unified Desecration transition handles Preserved/Ancient/Gnawed + Prefix/Suffix + Abyssal Lords!
        OrbOp::Desecrate {
            bone,
            side,
            lord_idx,
        } => {
            if bone == BoneGrade::Gnawed && meta.ilvl > 64 {
                return;
            }
            let vfam = match lord_idx {
                Some(0) => FAM_LORD_ULAMAN_VEIL,
                Some(1) => FAM_LORD_AMANAMU_VEIL,
                Some(_) => FAM_LORD_KURGAL_VEIL,
                None => match (bone, side) {
                    (BoneGrade::Ancient, 0) => FAM_DESEC_VEIL_ANC_P,
                    (BoneGrade::Ancient, _) => FAM_DESEC_VEIL_ANC_S,
                    (_, 0) => FAM_DESEC_VEIL_P,
                    _ => FAM_DESEC_VEIL,
                },
            };
            let veil = pack_mod(side, vfam, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (open_p, open_s) = st.open_ps_for(meta);
            let open_same = if side == 0 { open_p } else { open_s };
            if open_same > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            let side_f = SideFilter::from_side(side);
            let (idxs, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, veil));
            }
        }

        OrbOp::Unveil { echo } => {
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
            let blk = if side == 0 {
                base.prefix_blocked_mask()
            } else {
                base.suffix_blocked_mask()
            };
            pools.unveil_outcomes_with_opts(side, blk, meta, echo, min_ilvl, lord_idx, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, base.with_added(tok));
            }
        }

        OrbOp::ResFlux { flux } => {
            if flux != ResFluxKind::Void {
                out.push((1.0, *st));
                return;
            }
            let (idxs, cnt, _) = select_remove_indices(st, RemoveSelector::ExplicitEleRes);
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                let m = st.mods[idx];
                let raw_t = mod_tier(m);
                let t = if raw_t == 0 { 4 } else { raw_t.clamp(1, 6) };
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
                // Preserve FLG_DESEC if a Desecrated single Ele Res was converted
                let new_flg = mod_flags(m);
                let chaos_tok = pack_mod(1, FAM_GOOD_CHAOS_RES, t, c_ilvl, c_val, new_flg);
                add_trans(out, pr, st.with_replaced(idx, chaos_tok));
            }
        }

        OrbOp::Fracture => {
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

        OrbOp::EssenceDesecCycle {
            side,
            target_idx,
            min_ilvl,
            lord_idx,
            ..
        } => {
            if target_idx < 0 || (target_idx as usize) >= (st.len as usize) {
                return;
            }
            let base = st.with_removed(target_idx as usize);
            let blk = if side == 0 {
                base.prefix_blocked_mask()
            } else {
                base.suffix_blocked_mask()
            };
            pools.unveil_outcomes_with_opts(side, blk, meta, false, min_ilvl, lord_idx, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, base.with_added(tok));
            }
        }
    }
}

fn apply_alchemy(
    st: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    pbuf: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    let mut rare = st.empty_preserving_meta().as_rare();
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FRAC) != 0 {
            rare = rare.with_added(m);
        }
    }
    let (cur_p, cur_s) = rare.count_ps();
    let (max_p, max_s) = meta.max_ps();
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
            vec![(1.0, max_p.min(2), need.saturating_sub(max_p.min(2)))]
        }
    } else {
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
                pools.prefix_outcomes(0, s0.prefix_blocked_mask(), false, pbuf);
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
                pools.suffix_outcomes(0, s0.suffix_blocked_mask(), false, pbuf);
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

#[allow(clippy::too_many_arguments)]
fn apply_forgemark_reveal(
    st: &CraftState,
    meta: &ItemMeta,
    cat: u8,
    pools: &ModPools,
    caps: &SlotCapabilities,
    exact_two_mod: bool,
    pbuf: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    let mut fm_mods = [0u64; 6];
    let mut fm_cnt = 0usize;
    let mut base = st.empty_preserving_meta();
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
    // Fast zero-allocation path for single Forgemark/Bloodmark reveal (~95% of calls).
    if fm_cnt == 1 {
        let vm = fm_mods[0];
        let vfam = mod_fam(vm);
        if vfam == FAM_ELDRA_VEIL || vfam == FAM_SEVIRA_VEIL {
            let bm_slice =
                if vfam == FAM_SEVIRA_VEIL && !caps.sevira_bloodmark_outcomes.is_empty() {
                    &caps.sevira_bloodmark_outcomes
                } else {
                    &caps.bloodmark_outcomes
                };
            if !bm_slice.is_empty() {
                for &(dp, tok) in bm_slice {
                    add_trans(out, dp, base.with_added(tok));
                }
            } else {
                let t_other = pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC);
                add_trans(out, 1.0, base.with_added(t_other));
            }
        } else {
            let mi = if cat == CAT_JEWEL || vfam == FAM_HIDE1_VEIL {
                0
            } else if vfam == FAM_HIDE50_VEIL {
                50
            } else {
                35
            };
            if mod_side(vm) == 1 {
                let (sbg, sbgn) = pools.blocked_group_ids(&base, meta, 1);
                pools.suffix_outcomes_with_groups(mi, base.suffix_blocked_mask(), &sbg[..sbgn], true, pbuf);
            } else {
                let (pbg, pbgn) = pools.blocked_group_ids(&base, meta, 0);
                pools.prefix_outcomes_with_groups(mi, base.prefix_blocked_mask(), &pbg[..pbgn], true, pbuf);
            }
            for &(dp, tok) in pbuf.iter() {
                add_trans(out, dp, base.with_added(tok));
            }
        }
        return;
    }
    let mut cur: Vec<(f64, CraftState)> = vec![(1.0, base)];
    let mut nxt: Vec<(f64, CraftState)> = Vec::new();
    for (step, &vm) in fm_mods.iter().take(fm_cnt).enumerate() {
        nxt.clear();
        let vfam = mod_fam(vm);
        if vfam == FAM_ELDRA_VEIL || vfam == FAM_SEVIRA_VEIL {
            let bm_slice =
                if vfam == FAM_SEVIRA_VEIL && !caps.sevira_bloodmark_outcomes.is_empty() {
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
        } else {
            let mi = if cat == CAT_JEWEL || vfam == FAM_HIDE1_VEIL {
                0
            } else if vfam == FAM_HIDE50_VEIL {
                50
            } else {
                35
            };
            let is_suffix = mod_side(vm) == 1;
            for &(p0, s0) in &cur {
                if is_suffix {
                    let (sbg, sbgn) = pools.blocked_group_ids(&s0, meta, 1);
                    pools.suffix_outcomes_with_groups(mi, s0.suffix_blocked_mask(), &sbg[..sbgn], true, pbuf);
                } else {
                    let (pbg, pbgn) = pools.blocked_group_ids(&s0, meta, 0);
                    pools.prefix_outcomes_with_groups(mi, s0.prefix_blocked_mask(), &pbg[..pbgn], true, pbuf);
                }
                for &(dp, tok) in pbuf.iter() {
                    add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                }
            }
        }
        if fm_cnt == 2 {
            let cap = if exact_two_mod {
                if step == 0 { 24 } else { 48 }
            } else if step == 0 {
                18
            } else {
                36
            };
            prune_states_top_k(&mut nxt, cap);
        } else if fm_cnt >= 3 {
            let cap = if step + 1 < fm_cnt { 20 } else { 32 };
            prune_states_top_k(&mut nxt, cap);
        }
        std::mem::swap(&mut cur, &mut nxt);
    }
    for (p, s) in cur {
        add_trans(out, p, s);
    }
}

// =========================================================================
// Unified Move Descriptor (Replaces 4 separate 48-arm match functions!)
// =========================================================================

pub struct OrbMoveDesc {
    pub omen: String,
    pub label: String,
    pub concise: String,
    pub outcome_summary: String,
}

impl OrbMoveDesc {
    #[inline]
    fn new(
        omen: impl Into<String>,
        label: impl Into<String>,
        concise: impl Into<String>,
        outcome_summary: impl Into<String>,
    ) -> Self {
        Self {
            omen: omen.into(),
            label: label.into(),
            concise: concise.into(),
            outcome_summary: outcome_summary.into(),
        }
    }
}

pub fn describe_orb_move(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: Option<&ModPools>,
) -> OrbMoveDesc {
    let (p_cnt, s_cnt) = st.count_ps();
    let (max_p, max_s) = meta.max_ps();
    let (open_p, open_s) = st.open_ps_for(meta);
    let (fm35, fm50, bv_nm, bone_nm) = slot_forgemark_names(meta.slot_id);
    let cat = slot_category(meta.slot_id);
    let caps = resolve_caps(meta, pools);

    if act.kind == ACT_CHAOS_LOOP {
        let label = if st.len == 1 {
            "Roll 1c Chaos Loop from 1-mod CLEAN".into()
        } else {
            format!("Roll 1c Chaos Loop from {}-mod", st.len)
        };
        return OrbMoveDesc::new(
            "NONE",
            label,
            "Chaos Orb",
            "Remove 1 mod & roll replacement (ilvl>=35)",
        );
    }

    let side_force_tag = |side: SideFilter| -> String {
        let opp_open = if side == SideFilter::Prefix { open_s > 0 } else { open_p > 0 };
        if !opp_open {
            format!(" [100% forced {}]", side.short())
        } else {
            let opp_ch = if side == SideFilter::Prefix { 'S' } else { 'P' };
            format!(" [WARN: {opp_ch} open!]")
        }
    };

    match decode_orb_op(act, meta) {
        OrbOp::Stop => {
            let label = if meta.corrupted {
                "STOP & SELL AS-IS (Corrupted — list directly)"
            } else if matches!(cat, CAT_JEWELLERY | CAT_QUIVER | CAT_JEWEL) {
                "STOP & SELL AS-IS (list directly — no Q20/Iron Runes)"
            } else {
                "STOP & SELL AS-IS (Q20 + cheap Greater Iron Runes <1c; skip Perfect Iron unless warned)"
            };
            OrbMoveDesc::new(
                "NONE",
                label,
                "Sell As-Is",
                "Sell / list item as-is (net of Q20 + Iron Rune finishing cost)",
            )
        }

        OrbOp::Transmute { grade } => {
            let mi = grade.magic_min_ilvl();
            OrbMoveDesc::new(
                "NONE",
                format!("{} Orb of Transmutation (Normal -> Magic + i{mi}+ mod)", grade.word()),
                format!("{} Transmute", grade.word()),
                format!("Normal -> Magic (1 mod from combined Prefix+Suffix pool, ilvl>={mi}, Family Retention)"),
            )
        }

        OrbOp::Augment { grade } => {
            let mi = grade.magic_min_ilvl();
            let side = if p_cnt == 0 { "Prefix" } else { "Suffix" };
            OrbMoveDesc::new(
                "NONE",
                format!("{} Orb of Augmentation (Magic -> adds i{mi}+ 2nd mod)", grade.word()),
                format!("{} Augment", grade.word()),
                format!("Add 1 {side} to 1-mod Magic item (ilvl>={mi}, Family Retention)"),
            )
        }

        OrbOp::Regal { grade } => {
            let mi = grade.rare_min_ilvl();
            OrbMoveDesc::new(
                "NONE",
                format!("{} Regal Orb (Magic -> Rare + 1x i{mi}+ mod)", grade.word()),
                format!("{} Regal", grade.word()),
                format!("Magic -> Rare (+1 mod from combined Prefix+Suffix pool, ilvl>={mi}, Family Retention)"),
            )
        }

        OrbOp::Alchemy => OrbMoveDesc::new(
            "NONE",
            "Orb of Alchemy (Normal/Magic -> 4-mod Rare)",
            "Orb of Alchemy",
            "Normal/Magic -> Rare (4 random mods from Prefix/Suffix pools)",
        ),

        OrbOp::Exalt {
            grade,
            side,
            count,
            catalyst_idx,
        } => {
            let mi = grade.rare_min_ilvl();
            let opp_open = match side {
                SideFilter::Prefix => open_s > 0,
                SideFilter::Suffix => open_p > 0,
                SideFilter::Any => false,
            };
            let side_omen = if opp_open {
                format!("Omen of {} Exaltation", side.omen_prefix())
            } else {
                String::new()
            };
            let mut omens: Vec<&str> = Vec::new();
            if !side_omen.is_empty() {
                omens.push(&side_omen);
            }
            if count >= 2 {
                omens.push("Omen of Greater Exaltation");
            }
            if catalyst_idx.is_some() {
                omens.push("Omen of Catalysing Exaltation");
            }
            let omen = if omens.is_empty() {
                match side {
                    SideFilter::Prefix => format!("NONE ({max_s}/{max_s} Suffixes full)"),
                    SideFilter::Suffix => format!("NONE ({max_p}/{max_p} Prefixes full)"),
                    SideFilter::Any => "NONE".into(),
                }
            } else {
                omens.join(" + ")
            };
            let ctag = if opp_open {
                format!("{} + ", side.omen_prefix())
            } else {
                String::new()
            };
            let tag = if opp_open { ctag.as_str() } else { "[NO Omen] " };
            let (label, concise) = if let Some(ci) = catalyst_idx {
                let cat_nm = CATALYST_SPECS.get(ci).map_or("Catalyst", |&(_, n)| n);
                (
                    format!("{tag}Omen of Catalysing Exaltation + 20x {cat_nm} + {} ({})", grade.exalt_short(), side.word()),
                    format!("{ctag}Catalysing Exalt ({cat_nm})"),
                )
            } else if count >= 2 {
                (
                    format!("{tag}Omen of Greater Exaltation + {} (2x i{mi}+ {})", grade.exalt_short(), side.short()),
                    format!("{ctag}Greater Exaltation + {}", grade.exalt_short()),
                )
            } else {
                (
                    format!("{tag}{} (1x i{mi}+ {})", grade.exalt_short(), side.short()),
                    format!("{ctag}{}", grade.exalt_short()),
                )
            };
            let buckets = pools.map_or(0, |p| match side {
                SideFilter::Prefix => p.prefix_slice(mi).len(),
                SideFilter::Suffix => p.suffix_slice(mi).len(),
                SideFilter::Any => p.prefix_slice(mi).len() + p.suffix_slice(mi).len(),
            });
            let plural = if side == SideFilter::Prefix { "Prefix(es)" } else { "Suffix(es)" };
            OrbMoveDesc::new(
                omen,
                label,
                concise,
                format!("Roll {count} {plural} from poe2db pool ({buckets} buckets, ilvl>={mi})"),
            )
        }

        OrbOp::Chaos { grade, remove } => {
            let mi = grade.rare_min_ilvl();
            match remove {
                RemoveSelector::AnyUnfrac(SideFilter::Any) => {
                    let (label, concise) = match grade {
                        OrbGrade::Regular => (
                            format!("Regular 1c Chaos Orb (preserves {}-mod count)", st.len),
                            "Chaos Orb",
                        ),
                        OrbGrade::Greater => (
                            format!("Greater Chaos Orb (i35+, preserves {}-mod count)", st.len),
                            "Greater Chaos",
                        ),
                        OrbGrade::Perfect => (
                            format!("Perfect Chaos Orb (i50+, preserves {}-mod count)", st.len),
                            "Perfect Chaos",
                        ),
                    };
                    OrbMoveDesc::new(
                        "NONE",
                        label,
                        concise,
                        format!("Remove 1 random unfractured mod & roll replacement (ilvl>={mi})"),
                    )
                }
                RemoveSelector::LowestIlvl(SideFilter::Any) => {
                    let (idxs, cnt, lo_i) = select_remove_indices(st, remove);
                    let lo_side = if cnt > 0 { mod_side(st.mods[idxs[0]]) } else { 0 };
                    let side_ch = if lo_side == 0 { 'P' } else { 'S' };
                    let opp_open = (lo_side == 0 && open_s > 0) || (lo_side == 1 && open_p > 0);
                    let warn = if opp_open { " [WARN: opp side open!]" } else { "" };
                    OrbMoveDesc::new(
                        "Omen of Whittling",
                        format!("Omen of Whittling + {} (targets {side_ch} i{lo_i}){warn}", grade.chaos_short()),
                        format!("Whittling + {}", grade.chaos_short()),
                        format!("Remove lowest-ilvl mod & roll replacement (ilvl>={mi})"),
                    )
                }
                RemoveSelector::AnyUnfrac(side @ (SideFilter::Prefix | SideFilter::Suffix)) => {
                    let tag = side_force_tag(side);
                    let omen = format!("Omen of {} Erasure", side.omen_prefix());
                    let concise = if grade == OrbGrade::Perfect {
                        format!("{} Erasure + Perfect Chaos", side.omen_prefix())
                    } else {
                        format!("{} Erasure", side.omen_prefix())
                    };
                    OrbMoveDesc::new(
                        omen.clone(),
                        format!("{omen} + {} (rerolls 1 random {}, ignores ilvl){tag}", grade.chaos_short(), side.word()),
                        concise,
                        format!("Reroll 1 random {}", side.word()),
                    )
                }
                RemoveSelector::LowestIlvl(side @ (SideFilter::Prefix | SideFilter::Suffix)) => {
                    let (_, _, lo_i) = select_remove_indices(st, remove);
                    let tag = side_force_tag(side);
                    OrbMoveDesc::new(
                        format!("Omen of Whittling + Omen of {} Erasure", side.omen_prefix()),
                        format!("Omen of Whittling + {} Erasure + {} (snipes lowest {} i{lo_i}){tag}", side.omen_prefix(), grade.chaos_short(), side.short()),
                        format!("Whittling + {} Erasure + {}", side.omen_prefix(), grade.chaos_short()),
                        format!("Snipe lowest-ilvl {} & roll replacement", side.word()),
                    )
                }
                _ => OrbMoveDesc::new("NONE", "Chaos Orb", "Chaos Orb", "Remove 1 mod & roll replacement"),
            }
        }

        OrbOp::Annul { remove } => {
            let an_c = pr.price_chaos("Orb of Annulment").unwrap_or(0.0);
            match remove {
                RemoveSelector::AnyUnfrac(SideFilter::Any) => {
                    let kind_word = if st.is_magic() { "magic" } else { "rare" };
                    OrbMoveDesc::new(
                        "NONE",
                        format!("Orb of Annulment ({an_c:.1}c — removes 1 random mod -> {}-mod {kind_word})", st.len.saturating_sub(1)),
                        "Orb of Annulment",
                        "Remove 1 random unfractured modifier",
                    )
                }
                RemoveSelector::AnyUnfrac(side @ (SideFilter::Prefix | SideFilter::Suffix)) => {
                    let omen = format!("Omen of {} Annulment", side.omen_prefix());
                    let tot = pr.price_chaos(&omen).unwrap_or(0.0) + an_c;
                    OrbMoveDesc::new(
                        omen.clone(),
                        format!("{omen} + Orb of Annulment ({tot:.1}c — removes 1 random {})", side.word()),
                        format!("{} Annul", side.omen_prefix()),
                        format!("Remove 1 random unfractured {}", side.word()),
                    )
                }
                RemoveSelector::Desecrated => OrbMoveDesc::new(
                    "Omen of Light",
                    format!("Omen of Light ({:.1}c) + Annul (100% safely removes Desecrated mod!)", pr.price_chaos("Omen of Light").unwrap_or(0.0)),
                    "Omen of Light + Annul",
                    "Remove 1 Desecrated modifier",
                ),
                _ => OrbMoveDesc::new("NONE", "Orb of Annulment", "Orb of Annulment", "Remove 1 modifier"),
            }
        }

        OrbOp::Essence {
            idx,
            is_magic_upgrade,
            use_side_omen,
            remove_side,
        } => {
            let Some(e) = caps.essences.get(idx) else {
                let (lbl, conc) = if is_magic_upgrade {
                    ("Greater Essence (Magic -> Rare)", "Greater Essence")
                } else {
                    ("Essence / Alloy", "Essence / Alloy")
                };
                return OrbMoveDesc::new("NONE", lbl, conc, "Guaranteed essence modifier");
            };
            let sf = SideFilter::from_side(e.side);
            let outcome_summary = format!("[{}] {}", sf.word(), e.mod_text);
            if is_magic_upgrade {
                let tail = if e.mod_text.is_empty() { "guaranteed mod" } else { &e.mod_text };
                return OrbMoveDesc::new(
                    "NONE",
                    format!("{} (Magic -> Rare + {tail})", e.name),
                    e.name.clone(),
                    outcome_summary,
                );
            }
            let eff_rm = if remove_side == SideFilter::Any { sf } else { remove_side };
            let is_cross = eff_rm != sf;
            let open_same = if e.side == 0 { open_p } else { open_s };
            let omen_pref = eff_rm.omen_prefix();
            let omen = if use_side_omen {
                format!("Omen of {omen_pref} Crystallisation")
            } else if is_cross {
                format!("NONE (0 unfractured {}s)", sf.word())
            } else if e.side == 0 && p_cnt >= max_p {
                format!("NONE ({max_p}/{max_p} Prefixes full)")
            } else if e.side == 1 && s_cnt >= max_s {
                format!("NONE ({max_s}/{max_s} Suffixes full)")
            } else {
                "NONE".into()
            };
            let tag = if use_side_omen {
                format!("Omen of {omen_pref} Crystallisation + ")
            } else if is_cross {
                "[NO Omen — 0% risk] ".into()
            } else if open_same == 0 {
                let cap_s = if e.side == 0 { max_p } else { max_s };
                format!("[NO Omen — {cap_s}/{cap_s} {} full] ", sf.short())
            } else {
                "[NO Omen] ".into()
            };
            let tail = if e.mod_text.is_empty() { sf.short() } else { &e.mod_text };
            let concise = if use_side_omen {
                format!("{omen_pref} Crystallisation + {}", e.name)
            } else {
                e.name.clone()
            };
            let label = if is_cross {
                format!(
                    "{tag}{} ({tail} — removes 1 {}, 0% risk to {}s)",
                    e.name,
                    eff_rm.word(),
                    sf.word()
                )
            } else {
                format!("{tag}{} ({tail})", e.name)
            };
            OrbMoveDesc::new(omen, label, concise, outcome_summary)
        }

        OrbOp::SocketAstrid => OrbMoveDesc::new(
            "NONE",
            "Socket Astrid's Creativity (consumes 1 rune socket -> unlocks 2nd Crafted/Essence mod)",
            "Socket Astrid's Creativity",
            "Permanently consumes 1 rune socket to raise Crafted/Essence/Alloy cap from 1 -> 2",
        ),

        OrbOp::Forgemark { kind, target_idx } => {
            let target_tok = (target_idx >= 0 && (target_idx as usize) < (st.len as usize))
                .then(|| st.mods[target_idx as usize]);
            let target_side_word =
                target_tok.map_or("Prefix", |m| SideFilter::from_side(mod_side(m)).word());
            match kind {
                ForgemarkKind::Upgrade => {
                    let (unm, _) = slot_upgrade_fm_names(meta.slot_id);
                    OrbMoveDesc::new(
                        "NONE",
                        format!("{unm} (i<=35 Upgrading Forgemark: +1 tier ignoring ilvl cap & Fractures!)"),
                        unm,
                        "Choose target mod to upgrade +1 tier with Upgrading Forgemark (ilvl<=35 base; stackable before 1 Reveal)",
                    )
                }
                ForgemarkKind::Bloodvial { is_sevira } => {
                    let nm = if is_sevira { "Bloodvial of Sevira" } else { bv_nm };
                    let cnt = if is_sevira { caps.sevira_bloodmark_count } else { caps.bloodmark_count };
                    let concise = target_tok.map_or_else(
                        || nm.to_string(),
                        |tok| format!("{nm} ({})", describe_mod_token(tok, meta.slot_id)),
                    );
                    OrbMoveDesc::new(
                        "NONE",
                        format!("{nm} (choose dead Suffix — NOT fractured until unveiled!)"),
                        concise,
                        format!("Choose target Suffix to veil with Bloodmark ({cnt} slot outcomes; stackable before 1 Reveal)"),
                    )
                }
                ForgemarkKind::Tier1 | ForgemarkKind::Tier35 | ForgemarkKind::Tier50 => {
                    let (nm, mi) = match kind {
                        ForgemarkKind::Tier1 => (slot_scarlet_fm_name(meta.slot_id), 1u8),
                        ForgemarkKind::Tier50 => (fm50, 50u8),
                        _ => (fm35, 35u8),
                    };
                    let label = if cat == CAT_JEWEL && kind == ForgemarkKind::Tier35 {
                        format!("{nm} (veil dead {target_side_word} — NOT fractured until unveiled!)")
                    } else if kind == ForgemarkKind::Tier1 {
                        format!("{nm} (i<=64, veil dead {target_side_word} — NOT fractured until unveiled!)")
                    } else {
                        format!("{nm} (i{mi}+, veil dead {target_side_word} — NOT fractured until unveiled!)")
                    };
                    let concise = target_tok.map_or_else(
                        || nm.to_string(),
                        |tok| format!("{nm} ({})", describe_mod_token(tok, meta.slot_id)),
                    );
                    let summary = if kind == ForgemarkKind::Tier1 {
                        "Choose target mod to veil with Forgemark (ilvl<=64 base; stackable before 1 Reveal)".to_string()
                    } else {
                        format!("Choose target mod to veil with Forgemark (stackable before 1 Reveal; ilvl>={mi})")
                    };
                    OrbMoveDesc::new("NONE", label, concise, summary)
                }
            }
        }

        OrbOp::ForgemarkStacked2 {
            kind,
            target_idx1,
            target_idx2,
        } => {
            let t1 = (target_idx1 >= 0 && (target_idx1 as usize) < (st.len as usize))
                .then(|| st.mods[target_idx1 as usize]);
            let t2 = (target_idx2 >= 0 && (target_idx2 as usize) < (st.len as usize))
                .then(|| st.mods[target_idx2 as usize]);
            let side_plural = t1.map_or("Prefixes", |m| {
                if mod_side(m) == 0 {
                    "Prefixes"
                } else {
                    "Suffixes"
                }
            });
            let (nm, mi) = match kind {
                ForgemarkKind::Tier50 => (fm50, 50u8),
                _ => (fm35, 35u8),
            };
            let pair_str = match (t1, t2) {
                (Some(a), Some(b)) => format!(
                    "{} + {}",
                    describe_mod_token(a, meta.slot_id),
                    describe_mod_token(b, meta.slot_id)
                ),
                _ => format!("2 dead {side_plural}"),
            };
            let label = if cat == CAT_JEWEL && kind == ForgemarkKind::Tier35 {
                format!("2x {nm} ({pair_str} -> 1 Reveal & Fracture, 0% risk to kept mods)")
            } else {
                format!("2x {nm} (i{mi}+, {pair_str} -> 1 Reveal & Fracture, 0% risk to kept mods)")
            };
            let concise = match (t1, t2) {
                (Some(a), Some(b)) => format!(
                    "2x {nm} ({} + {})",
                    describe_mod_token(a, meta.slot_id),
                    describe_mod_token(b, meta.slot_id)
                ),
                _ => format!("2x {nm}"),
            };
            let summary = format!(
                "Stack 2x {nm} onto 2 distinct bad {side_plural} before 1 Reveal (ilvl>={mi}; fractures both at 0% risk to kept mods)"
            );
            OrbMoveDesc::new("NONE", label, concise, summary)
        }

        OrbOp::RevealForgemarks => OrbMoveDesc::new(
            "NONE",
            "Unveil ALL pending Forgemark/Bloodvial veils (locks them as Fractured!)",
            "Reveal Forgemark",
            "Reveal & lock ALL pending Forgemark/Bloodmark veils as Fractured (1 Reveal per item)",
        ),

        OrbOp::Desecrate {
            bone,
            side,
            lord_idx,
        } => {
            let (pres_nm, anc_nm, gn_nm) = slot_bone_names(meta.slot_id);
            let b_nm = match bone {
                BoneGrade::Preserved => pres_nm,
                BoneGrade::Ancient => anc_nm,
                BoneGrade::Gnawed => gn_nm,
            };
            let need_side_omen = if side == 0 {
                !(open_p > 0 && open_s == 0)
            } else {
                !(open_s > 0 && open_p == 0)
            };
            let sf = SideFilter::from_side(side);
            let side_omen_short = format!("{} Necromancy", sf.omen_prefix());
            let side_omen_full = format!("Omen of {side_omen_short}");
            let side_word = sf.word();

            if let Some(li) = lord_idx {
                let (lord_omen, lord_nm) = ABYSSAL_LORD_OMENS
                    .get(li)
                    .copied()
                    .unwrap_or(("Omen of the Sovereign", "Ulaman"));
                let (omen, side_prefix) = if need_side_omen {
                    (
                        format!("{lord_omen} + {side_omen_full}"),
                        format!("{side_omen_short} + "),
                    )
                } else {
                    (lord_omen.into(), String::new())
                };
                return OrbMoveDesc::new(
                    omen,
                    format!("{side_prefix}{lord_omen} + {bone_nm} ({lord_nm} {side_word} Desecration)"),
                    format!("{side_prefix}{lord_omen} + {bone_nm}"),
                    format!("Force {lord_nm} Abyssal Lord Desecrated {side_word} pool (Weapons, Quivers & Jewellery ONLY)"),
                );
            }
            let (omen, tag, concise) = if need_side_omen {
                (
                    side_omen_full,
                    format!("{side_omen_short} + "),
                    format!("{side_omen_short} + {b_nm}"),
                )
            } else {
                ("NONE".into(), "[NO Omen] ".into(), b_nm.into())
            };
            let (tier_lbl, tier_note) = match bone {
                BoneGrade::Preserved => ("", ""),
                BoneGrade::Ancient => ("i40+ ", ", ilvl>=40 Family Retention"),
                BoneGrade::Gnawed => ("i<=64 ", ", ilvl<=64"),
            };
            let (norm_fams, abyss_cnt) = pools.map_or((0, 0), |p| {
                let blk = if side == 0 { st.prefix_blocked_mask() } else { st.suffix_blocked_mask() };
                p.unveil_pool_counts(side, blk, meta.ilvl)
            });
            OrbMoveDesc::new(
                omen,
                format!("{tag}{b_nm} ({tier_lbl}Desecrate {side_word})"),
                concise,
                format!("Add veiled Desecrated {side_word} ({norm_fams} normal families + {abyss_cnt} Abyssal -> 3 distinct choices{tier_note})"),
            )
        }

        OrbOp::Unveil { echo } => {
            if echo {
                OrbMoveDesc::new(
                    "Omen of Abyssal Echoes",
                    format!(
                        "Activate Omen of Abyssal Echoes ({:.1}c) BEFORE Unveiling",
                        pr.price_chaos("Omen of Abyssal Echoes").unwrap_or(0.0)
                    ),
                    "Abyssal Echoes -> Unveil",
                    "Activate Omen of Abyssal Echoes BEFORE unveiling at Well (1 reroll of all 3 choices)",
                )
            } else {
                OrbMoveDesc::new(
                    "NONE",
                    "Unveil Desecration (NO Echoes)",
                    "Unveil Desecration",
                    "Unveil Desecrated modifier (pick best of 3)",
                )
            }
        }

        OrbOp::ResFlux { flux } => {
            let nm = flux.name();
            let c = pr.price_chaos(nm).unwrap_or(0.0);
            let label = if flux == ResFluxKind::Void {
                format!("{nm} ({c:.1}c — converts 1 explicit Ele Res -> Chaos Res at same tier)")
            } else {
                format!("{nm} ({c:.1}c — converts 1 other Ele Res -> {} at same tier)", flux.target_label())
            };
            let src_desc = if flux == ResFluxKind::Void {
                "explicit Elemental Resistance"
            } else {
                "explicit other Elemental Resistance"
            };
            OrbMoveDesc::new(
                "NONE",
                label,
                nm,
                format!("Replace 1 random unfractured {src_desc} with {} at the exact same tier", flux.target_label()),
            )
        }

        OrbOp::Fracture => {
            let frac_cnt = (0..(st.len as usize))
                .filter(|&i| (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0)
                .count()
                .max(1);
            OrbMoveDesc::new(
                "NONE",
                format!(
                    "Fracturing Orb ({:.1}c — locks 1 random mod of {frac_cnt} permanently)",
                    pr.price_chaos("Fracturing Orb").unwrap_or(0.0)
                ),
                "Fracturing Orb",
                format!("Fracture 1 random mod (1/{frac_cnt} chance per mod)"),
            )
        }

        OrbOp::EssenceDesecCycle {
            side,
            target_idx,
            bone_name,
            lord_idx,
            ..
        } => {
            let side_upper = if side == 0 { "PREFIX" } else { "SUFFIX" };
            let necro_short = if side == 0 {
                "Sinistral Necromancy"
            } else {
                "Dextral Necromancy"
            };
            let necro_abbr = if side == 0 { "S.Necro" } else { "D.Necro" };
            let lone_idx = target_idx.max(0) as usize;
            let lone_is_desec = lone_idx < (st.len as usize)
                && (mod_flags(st.mods[lone_idx]) & FLG_DESEC) != 0;
            let ess_name = cheapest_cycle_essence(st, meta, side, lone_idx, lone_is_desec, &caps, pr)
                .map(|(ce, _)| ce.name.as_str())
                .or_else(|| caps.cycle_essences[side as usize].first().map(|c| c.name.as_str()))
                .unwrap_or("Perfect Essence");
            let ess_abbr = abbreviate_cycle_essence(ess_name);
            let lord_tag = lord_idx
                .and_then(|li| ABYSSAL_LORD_OMENS.get(li))
                .map(|&(omen_nm, _)| format!(" + {omen_nm}"))
                .unwrap_or_default();
            let omen = if let Some(li) = lord_idx
                && let Some(&(lord_omen, _)) = ABYSSAL_LORD_OMENS.get(li)
            {
                format!("Omen of {necro_short} + {lord_omen}")
            } else {
                format!("Omen of {necro_short}")
            };
            let label = if lone_is_desec {
                format!("Essence Cycle [{side_upper}]: {ess_name} -> {necro_short}{lord_tag} + {bone_name}")
            } else {
                format!(
                    "Essence Cycle [{side_upper}]: {necro_short}{lord_tag} + {bone_name} (repeat w/ {ess_name})"
                )
            };
            let concise = format!("Cycle: {ess_abbr} + {necro_abbr}");
            OrbMoveDesc::new(
                omen,
                label,
                concise,
                "Scrub failed Desecrated mod with cheapest Perfect Essence/Alloy, then deterministically replace via Necromancy + Bone until hitting keep-list",
            )
        }
    }
}

// =========================================================================
// Pre-Resolved Prices & Inner-Ply Action Filter (Zero HashMap Lookups in Tree)
// =========================================================================

/// Flat pre-resolved currency / omen / essence / forgemark / bone / catalyst prices built ONCE
/// per `solve()` call so inner Expectimax nodes perform zero `HashMap<String, f64>` lookups.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedPrices {
    pub cpd: f64,
    pub transmute_g: Option<f64>,
    pub transmute_p: Option<f64>,
    pub augment_g: Option<f64>,
    pub augment_p: Option<f64>,
    pub regal_g: Option<f64>,
    pub regal_p: Option<f64>,
    pub alchemy: Option<f64>,
    pub annul: Option<f64>,
    pub sin_annul: Option<f64>,
    pub dex_annul: Option<f64>,
    pub omen_light: Option<f64>,
    pub abyssal_echoes: Option<f64>,
    pub sin_exalt: Option<f64>,
    pub dex_exalt: Option<f64>,
    pub greater_exalt_omen: Option<f64>,
    pub greater_exalt: Option<f64>,
    pub perfect_exalt: Option<f64>,
    pub catalyse_omen: Option<f64>,
    pub catalysts: [Option<f64>; 13],
    pub sin_cryst: Option<f64>,
    pub dex_cryst: Option<f64>,
    pub astrid: Option<f64>,
    pub fm1: Option<f64>,
    pub fm35: Option<f64>,
    pub fm50: Option<f64>,
    pub bloodvial: Option<f64>,
    pub sevira: Option<f64>,
    pub upgrade_fm: Option<f64>,
    pub sin_necro: Option<f64>,
    pub dex_necro: Option<f64>,
    pub bone_pres: Option<f64>,
    pub bone_anc: Option<f64>,
    pub bone_gnawed: Option<f64>,
    pub lord_omens: [Option<f64>; 3],
    pub void_flux: Option<f64>,
    pub blazing_flux: Option<f64>,
    pub chilling_flux: Option<f64>,
    pub crackling_flux: Option<f64>,
    pub chaos: Option<f64>,
    pub greater_chaos: Option<f64>,
    pub perfect_chaos: Option<f64>,
    pub whittling: Option<f64>,
    pub sin_erasure: Option<f64>,
    pub dex_erasure: Option<f64>,
    pub fracture: Option<f64>,
    /// Indexed 1:1 with `caps.essences`.
    pub essences: Vec<Option<f64>>,
    /// Indexed 1:1 with `caps.cycle_essences[side]`.
    pub cycle_essences: [Vec<Option<f64>>; 2],
}

impl ResolvedPrices {
    pub(crate) fn resolve(meta: &ItemMeta, pr: &SolverPrices, caps: &SlotCapabilities) -> Self {
        let cat = slot_category(meta.slot_id);
        let (fm35_nm, fm50_nm, bv_nm, _) = slot_forgemark_names_for_meta(meta);
        let fm1_nm = slot_scarlet_fm_name(meta.slot_id);
        let (_, upg_aliases) = slot_upgrade_fm_names(meta.slot_id);
        let (pres_nm, anc_nm, gn_nm) = slot_bone_names(meta.slot_id);

        let mut catalysts = [None; 13];
        if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET) {
            for (ci, &(_, cat_name)) in CATALYST_SPECS.iter().enumerate() {
                if ci < catalysts.len() {
                    catalysts[ci] = pr.price_chaos(cat_name);
                }
            }
        }
        let mut lord_omens = [None; 3];
        if matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY) {
            for (li, &(omen_nm, _)) in ABYSSAL_LORD_OMENS.iter().enumerate() {
                if li < lord_omens.len() {
                    lord_omens[li] = pr.price_chaos(omen_nm);
                }
            }
        }
        let essences: Vec<Option<f64>> = caps
            .essences
            .iter()
            .map(|e| pr.price_chaos(&e.name))
            .collect();
        let cycle_essences = [
            caps.cycle_essences[0]
                .iter()
                .map(|e| pr.price_chaos(&e.name))
                .collect(),
            caps.cycle_essences[1]
                .iter()
                .map(|e| pr.price_chaos(&e.name))
                .collect(),
        ];

        Self {
            cpd: pr.effective_cpd(),
            transmute_g: pr.price_chaos("Greater Orb of Transmutation"),
            transmute_p: pr.price_chaos("Perfect Orb of Transmutation"),
            augment_g: pr.price_chaos("Greater Orb of Augmentation"),
            augment_p: pr.price_chaos("Perfect Orb of Augmentation"),
            regal_g: pr.price_chaos("Greater Regal Orb"),
            regal_p: pr.price_chaos("Perfect Regal Orb"),
            alchemy: pr.price_chaos("Orb of Alchemy"),
            annul: pr.price_chaos("Orb of Annulment"),
            sin_annul: pr.price_chaos("Omen of Sinistral Annulment"),
            dex_annul: pr.price_chaos("Omen of Dextral Annulment"),
            omen_light: pr.price_chaos("Omen of Light"),
            abyssal_echoes: pr.price_chaos("Omen of Abyssal Echoes"),
            sin_exalt: pr.price_chaos("Omen of Sinistral Exaltation"),
            dex_exalt: pr.price_chaos("Omen of Dextral Exaltation"),
            greater_exalt_omen: pr.price_chaos("Omen of Greater Exaltation"),
            greater_exalt: pr.price_chaos("Greater Exalted Orb"),
            perfect_exalt: pr.price_chaos("Perfect Exalted Orb"),
            catalyse_omen: pr.price_chaos("Omen of Catalysing Exaltation"),
            catalysts,
            sin_cryst: pr.price_chaos("Omen of Sinistral Crystallisation"),
            dex_cryst: pr.price_chaos("Omen of Dextral Crystallisation"),
            astrid: pr.price_chaos("Astrid's Creativity"),
            fm1: if fm1_nm.is_empty() { None } else { pr.price_chaos(fm1_nm) },
            fm35: if fm35_nm.is_empty() { None } else { pr.price_chaos(fm35_nm) },
            fm50: if fm50_nm.is_empty() { None } else { pr.price_chaos(fm50_nm) },
            bloodvial: if bv_nm.is_empty() { None } else { pr.price_chaos(bv_nm) },
            sevira: if meta.slot_id == SLOT_AMULET {
                pr.price_chaos("Bloodvial of Sevira")
            } else {
                None
            },
            upgrade_fm: if meta.ilvl <= 35 && cat != CAT_JEWEL {
                pr.price_chaos_any(upg_aliases)
            } else {
                None
            },
            sin_necro: pr.price_chaos("Omen of Sinistral Necromancy"),
            dex_necro: pr.price_chaos("Omen of Dextral Necromancy"),
            bone_pres: if pres_nm.is_empty() { None } else { pr.price_chaos(pres_nm) },
            bone_anc: if anc_nm.is_empty() { None } else { pr.price_chaos(anc_nm) },
            bone_gnawed: if gn_nm.is_empty() { None } else { pr.price_chaos(gn_nm) },
            lord_omens,
            void_flux: pr.price_chaos("Void Flux"),
            blazing_flux: pr.price_chaos("Blazing Flux"),
            chilling_flux: pr.price_chaos("Chilling Flux"),
            crackling_flux: pr.price_chaos("Crackling Flux"),
            chaos: pr.price_chaos("Chaos Orb"),
            greater_chaos: pr.price_chaos("Greater Chaos Orb"),
            perfect_chaos: pr.price_chaos("Perfect Chaos Orb"),
            whittling: pr.price_chaos("Omen of Whittling"),
            sin_erasure: pr.price_chaos("Omen of Sinistral Erasure"),
            dex_erasure: pr.price_chaos("Omen of Dextral Erasure"),
            fracture: pr.price_chaos("Fracturing Orb"),
            essences,
            cycle_essences,
        }
    }
}

/// Action emission filter avoiding root-only / strictly pruned action generation at inner plies.
#[derive(Copy, Clone, Debug)]
pub(crate) struct ActionEmitFilter {
    pub inner_ply: bool,
    pub depth: u8,
    pub cur_eval: f64,
    pub allow_inner_hide_2x_side: Option<u8>,
    pub inner_rare_essence_mask: u128,
    pub inner_greater_essence_mask: u128,
}

impl ActionEmitFilter {
    #[inline]
    pub(crate) const fn root() -> Self {
        Self {
            inner_ply: false,
            depth: 0,
            cur_eval: 0.0,
            allow_inner_hide_2x_side: None,
            inner_rare_essence_mask: u128::MAX,
            inner_greater_essence_mask: u128::MAX,
        }
    }

    #[inline]
    pub(crate) const fn inner(
        depth: u8,
        cur_eval: f64,
        allow_inner_hide_2x_side: Option<u8>,
        inner_rare_essence_mask: u128,
        inner_greater_essence_mask: u128,
    ) -> Self {
        Self {
            inner_ply: true,
            depth,
            cur_eval,
            allow_inner_hide_2x_side,
            inner_rare_essence_mask,
            inner_greater_essence_mask,
        }
    }
}

// =========================================================================
// Unified Composable Legal-Action Generator
// =========================================================================

pub fn generate_legal_actions(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: Option<&ModPools>,
    out: &mut Vec<Action>,
) {
    let caps = resolve_caps(meta, pools);
    let rpr = ResolvedPrices::resolve(meta, pr, &caps);
    generate_legal_actions_resolved(st, meta, &rpr, pools, &caps, ActionEmitFilter::root(), out);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_legal_actions_resolved(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    filter: ActionEmitFilter,
    out: &mut Vec<Action>,
) {
    out.clear();
    out.push(Action::stop());
    if meta.corrupted || st.is_unique() {
        return;
    }

    let cpd = rpr.cpd;

    if st.is_normal() {
        emit_normal_actions(meta, rpr, filter, cpd, out);
    } else if st.is_magic() {
        emit_magic_actions(st, meta, rpr, caps, filter, cpd, out);
    } else {
        let flg = st.flags_union();
        let has_veiled = (flg & FLG_VEILED) != 0;
        let has_fm_veiled = (flg & FLG_FM_VEILED) != 0;
        let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
        let has_desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;

        if has_veiled {
            out.push(Action { kind: ACT_UNVEIL_NO_ECHO, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
            if let Some(echoes_c) = rpr.abyssal_echoes {
                out.push(Action { kind: ACT_UNVEIL_ECHO, grade_perfect: false, target_idx: -1, cost_d: echoes_c / cpd });
            }
            if !filter.inner_ply
                && !has_fm_veiled
                && let (Some(an_c), Some(ol_c)) = (rpr.annul, rpr.omen_light)
            {
                let (_, desec_cnt, _) = select_remove_indices(st, RemoveSelector::Desecrated);
                if desec_cnt > 0 {
                    out.push(Action {
                        kind: ACT_OMEN_LIGHT,
                        grade_perfect: false,
                        target_idx: -1,
                        cost_d: (ol_c + an_c) / cpd,
                    });
                }
            }
        } else if filter.inner_ply && has_fm_veiled {
            // Fix FLG_FM_VEILED horizon mirage directly at emission time: while holding an
            // unrevealed paid Forgemark/Bloodmark veil at an inner ply, ONLY emit RevealForgemarks
            // and non-destructive Forgemark/Bloodvial stacking (skip Exalt/Essence/Chaos/Annul/etc.).
            out.push(Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
            if !fractured {
                emit_forgemarks(st, meta, rpr, pools, caps, filter, cpd, out);
            }
        } else {
            if has_fm_veiled {
                out.push(Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 });
            }

            let (open_p, open_s) = st.open_ps_for(meta);
            let exalt_start = out.len();
            emit_exalt_side(st, meta, rpr, pools, 0, open_p, open_s, has_fm_veiled, filter, cpd, out);
            emit_exalt_side(st, meta, rpr, pools, 1, open_s, open_p, has_fm_veiled, filter, cpd, out);
            if filter.inner_ply && out.len() > exalt_start {
                let has_greater_exalt = out[exalt_start..].iter().any(|a| {
                    !a.grade_perfect
                        && matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S | ACT_EXALT_P2 | ACT_EXALT_S2)
                });
                if has_greater_exalt {
                    let cap_c = (filter.cur_eval * 0.25).max(1.2);
                    let mut w = exalt_start;
                    for r in exalt_start..out.len() {
                        let a = out[r];
                        let drop_perf = a.grade_perfect
                            && matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S | ACT_EXALT_P2 | ACT_EXALT_S2)
                            && a.cost_d > cap_c;
                        if !drop_perf {
                            out[w] = a;
                            w += 1;
                        }
                    }
                    out.truncate(w);
                }
            }
            emit_rare_essences(st, meta, rpr, caps, open_p, open_s, filter, cpd, out);
            if !has_fm_veiled {
                emit_socket_astrid(st, meta, rpr, caps, open_p, open_s, cpd, out);
            }
            if !fractured {
                emit_forgemarks(st, meta, rpr, pools, caps, filter, cpd, out);
            }
            if !has_desecrated {
                emit_desecration(st, meta, rpr, pools, caps, open_p, open_s, filter, cpd, out);
            }
            if !has_fm_veiled {
                emit_essence_desec_cycle(st, meta, rpr, pools, caps, cpd, out);
                if !(filter.inner_ply && filter.depth >= 3) {
                    emit_res_fluxes(st, meta, rpr, filter, cpd, out);
                }
            }
            if !(filter.inner_ply && st.len >= 3) {
                emit_chaos_and_omens(st, meta, rpr, fractured, has_fm_veiled, filter, cpd, out);
            }
            if !(filter.inner_ply && filter.depth >= 3) {
                emit_annul_and_omens(st, rpr, has_fm_veiled, filter, cpd, out);
            }
            if !filter.inner_ply {
                emit_fracture(st, meta, rpr, fractured, has_fm_veiled, cpd, out);
            }
        }
    }

    // Hard invariant: NO paid currency move may ever be emitted with missing/zero/non-finite cost.
    out.retain(|a| {
        matches!(a.kind, ACT_STOP | ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_FM)
            || (a.cost_d.is_finite() && a.cost_d > 0.0)
    });
}

fn emit_normal_actions(
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if meta.ilvl >= 44
        && let Some(c) = rpr.transmute_g
    {
        out.push(Action { kind: ACT_TRANSMUTE, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
    if meta.ilvl >= 70
        && let Some(c) = rpr.transmute_p
    {
        out.push(Action { kind: ACT_TRANSMUTE, grade_perfect: true, target_idx: -1, cost_d: c / cpd });
    }
    if !filter.inner_ply
        && let Some(c) = rpr.alchemy
    {
        out.push(Action { kind: ACT_ALCHEMY, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
}

fn emit_magic_actions(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    caps: &SlotCapabilities,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    // Verified live PoE2 1.0: Greater Essences (Magic -> Rare) stamp `FLG_CRAFTED` and consume the crafted cap.
    let crafted_cap = st.eff_crafted_mod_cap(meta);
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    if crafted_cnt < crafted_cap {
        for (idx, ge) in caps.essences.iter().enumerate() {
            if !ge.is_greater || idx > i8::MAX as usize {
                continue;
            }
            if filter.inner_ply
                && filter.inner_greater_essence_mask != u128::MAX
                && (idx >= 128 || (filter.inner_greater_essence_mask & (1u128 << idx)) == 0)
            {
                continue;
            }
            let Some(ge_c) = rpr.essences.get(idx).copied().flatten() else {
                continue;
            };
            let has_fam = (0..(st.len as usize)).any(|i| {
                mod_side(st.mods[i]) == ge.side && mod_fams_collide(mod_fam(st.mods[i]), ge.fam)
            });
            if !has_fam {
                out.push(Action { kind: ACT_G_ESSENCE, grade_perfect: false, target_idx: idx as i8, cost_d: ge_c / cpd });
            }
        }
    }
    let (p_cnt, s_cnt) = st.count_ps();
    if (p_cnt + s_cnt) < 2 && (p_cnt < 1 || s_cnt < 1) {
        if meta.ilvl >= 44
            && let Some(c) = rpr.augment_g
        {
            out.push(Action { kind: ACT_AUGMENT, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
        }
        if meta.ilvl >= 70
            && let Some(c) = rpr.augment_p
        {
            out.push(Action { kind: ACT_AUGMENT, grade_perfect: true, target_idx: -1, cost_d: c / cpd });
        }
    }
    if meta.ilvl >= 35
        && let Some(c) = rpr.regal_g
    {
        out.push(Action { kind: ACT_REGAL, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
    if meta.ilvl >= 50
        && let Some(c) = rpr.regal_p
    {
        out.push(Action { kind: ACT_REGAL, grade_perfect: true, target_idx: -1, cost_d: c / cpd });
    }
    if !filter.inner_ply
        && let Some(c) = rpr.alchemy
    {
        out.push(Action { kind: ACT_ALCHEMY, grade_perfect: false, target_idx: -1, cost_d: c / cpd });
    }
    if let Some(an_c) = rpr.annul {
        let (_, unfrac_any, _) =
            select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Any));
        if unfrac_any == 1 {
            if !(filter.inner_ply && filter.depth >= 3) {
                // 1-mod Magic item: plain Orb of Annulment 100% targets the sole mod without wasting an Omen!
                out.push(Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: an_c / cpd });
            }
        } else if !filter.inner_ply && unfrac_any >= 2 {
            for &(side_f, act_kind, om_opt) in &[
                (SideFilter::Prefix, ACT_ANNUL_P, rpr.sin_annul),
                (SideFilter::Suffix, ACT_ANNUL_S, rpr.dex_annul),
            ] {
                let (_, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
                if cnt > 0
                    && let Some(om_c) = om_opt
                {
                    out.push(Action { kind: act_kind, grade_perfect: false, target_idx: -1, cost_d: (om_c + an_c) / cpd });
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_exalt_side(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    side: u8,
    open_same: u8,
    open_other: u8,
    has_fm_veiled: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if open_same == 0 {
        return;
    }
    let (side_omen_opt, act1, act2, act_cat) = if side == 0 {
        (rpr.sin_exalt, ACT_EXALT_P, ACT_EXALT_P2, ACT_CATALYSE_P)
    } else {
        (rpr.dex_exalt, ACT_EXALT_S, ACT_EXALT_S2, ACT_CATALYSE_S)
    };
    let Some(side_c) = (if open_other > 0 { side_omen_opt } else { Some(0.0) }) else {
        return;
    };
    let g_ex_c = rpr.greater_exalt;
    let p_ex_c = rpr.perfect_exalt;

    if open_same >= 2
        && let Some(go) = rpr.greater_exalt_omen
    {
        if meta.ilvl >= 35
            && let Some(ge) = g_ex_c
        {
            out.push(Action { kind: act2, grade_perfect: false, target_idx: -1, cost_d: (side_c + go + ge) / cpd });
        }
        if meta.ilvl >= 50
            && let Some(pe) = p_ex_c
        {
            out.push(Action { kind: act2, grade_perfect: true, target_idx: -1, cost_d: (side_c + go + pe) / cpd });
        }
    }
    if !(filter.inner_ply && open_same >= 2) {
        if meta.ilvl >= 35
            && let Some(ge) = g_ex_c
        {
            out.push(Action { kind: act1, grade_perfect: false, target_idx: -1, cost_d: (side_c + ge) / cpd });
        }
        if meta.ilvl >= 50
            && let Some(pe) = p_ex_c
        {
            out.push(Action { kind: act1, grade_perfect: true, target_idx: -1, cost_d: (side_c + pe) / cpd });
        }
    }
    if !filter.inner_ply
        && meta.ilvl >= 35
        && matches!(meta.slot_id, SLOT_RING | SLOT_AMULET)
        && !has_fm_veiled
        && let (Some(co), Some(p)) = (rpr.catalyse_omen, pools)
    {
        let blk = if side == 0 { st.prefix_blocked_mask() } else { st.suffix_blocked_mask() };
        for (ci, &(bit, _)) in CATALYST_SPECS.iter().enumerate() {
            let Some(cat_unit) = rpr.catalysts.get(ci).copied().flatten() else {
                continue;
            };
            if let Some(ge) = g_ex_c
                && p.has_catalyst_target(side, 35, blk, bit)
            {
                out.push(Action {
                    kind: act_cat,
                    grade_perfect: false,
                    target_idx: ci as i8,
                    cost_d: (side_c + co + 20.0 * cat_unit + ge) / cpd,
                });
            }
            if meta.ilvl >= 50
                && let Some(pe) = p_ex_c
                && p.has_catalyst_target(side, 50, blk, bit)
            {
                out.push(Action {
                    kind: act_cat,
                    grade_perfect: true,
                    target_idx: ci as i8,
                    cost_d: (side_c + co + 20.0 * cat_unit + pe) / cpd,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_rare_essences(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    caps: &SlotCapabilities,
    open_p: u8,
    open_s: u8,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let crafted_cap = st.eff_crafted_mod_cap(meta);
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    if crafted_cnt >= crafted_cap || caps.essences.is_empty() {
        return;
    }
    let (_, unfrac_p, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Prefix));
    let (_, unfrac_s, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Suffix));
    let sin_c = rpr.sin_cryst;
    let dex_c = rpr.dex_cryst;

    for (idx, ess) in caps.essences.iter().enumerate() {
        if !ess.is_perfect || idx > i8::MAX as usize {
            continue;
        }
        if filter.inner_ply
            && filter.inner_rare_essence_mask != u128::MAX
            && (idx >= 128 || (filter.inner_rare_essence_mask & (1u128 << idx)) == 0)
        {
            continue;
        }
        let Some(ess_c) = rpr.essences.get(idx).copied().flatten() else {
            continue;
        };
        let already_has = (0..(st.len as usize)).any(|i| {
            mod_side(st.mods[i]) == ess.side && mod_fams_collide(mod_fam(st.mods[i]), ess.fam)
        });
        if already_has {
            continue;
        }
        let (unfrac_same, unfrac_other, open_same, same_cryst_opt, cross_cryst_opt, cross_act) =
            if ess.side == 0 {
                (unfrac_p, unfrac_s, open_p, sin_c, dex_c, ACT_ESSENCE_RARE_CROSS_S)
            } else {
                (unfrac_s, unfrac_p, open_s, dex_c, sin_c, ACT_ESSENCE_RARE_CROSS_P)
            };

        // 1. Same-side replacement (removes 1 random unfractured mod on `ess.side`)
        if unfrac_same > 0 {
            let need_omen = open_same > 0 && unfrac_other > 0;
            if need_omen {
                if let Some(omen_c) = same_cryst_opt {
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

        // 2. Cross-side Crystallisation (when `open_same > 0 && unfrac_other > 0`):
        if open_same > 0 && unfrac_other > 0 {
            let need_cross_omen = unfrac_same > 0;
            if need_cross_omen {
                if let Some(omen_c) = cross_cryst_opt {
                    out.push(Action {
                        kind: cross_act,
                        grade_perfect: true,
                        target_idx: idx as i8,
                        cost_d: (ess_c + omen_c) / cpd,
                    });
                }
            } else {
                out.push(Action {
                    kind: cross_act,
                    grade_perfect: false,
                    target_idx: idx as i8,
                    cost_d: ess_c / cpd,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_socket_astrid(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    caps: &SlotCapabilities,
    open_p: u8,
    open_s: u8,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if meta.corrupted
        || meta.sockets < 1
        || st.eff_astrids_rune_sockets(meta) > 0
        || st.eff_crafted_mod_cap(meta) != 1
        || caps.essences.is_empty()
    {
        return;
    }
    let crafted_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    if crafted_cnt != 1 {
        return;
    }
    let Some(astrid_c) = rpr.astrid else {
        return;
    };
    let (_, unfrac_p, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Prefix));
    let (_, unfrac_s, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Suffix));
    // Only emit when a legal, priced 2nd Perfect Essence / Alloy exists for this slot.
    let has_second_essence = caps.essences.iter().enumerate().any(|(idx, ess)| {
        if !ess.is_perfect || rpr.essences.get(idx).copied().flatten().is_none() {
            return false;
        }
        let already_has = (0..(st.len as usize)).any(|i| {
            mod_side(st.mods[i]) == ess.side && mod_fams_collide(mod_fam(st.mods[i]), ess.fam)
        });
        if already_has {
            return false;
        }
        let (unfrac_same, unfrac_other, open_same) = if ess.side == 0 {
            (unfrac_p, unfrac_s, open_p)
        } else {
            (unfrac_s, unfrac_p, open_s)
        };
        unfrac_same > 0 || (open_same > 0 && unfrac_other > 0)
    });
    if has_second_essence {
        out.push(Action {
            kind: ACT_SOCKET_ASTRID,
            grade_perfect: false,
            target_idx: -1,
            cost_d: astrid_c / cpd,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_forgemarks(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let cat = slot_category(meta.slot_id);
    let (fm35_nm, fm50_nm, bv_nm, _) = slot_forgemark_names_for_meta(meta);
    let has_i50 = cat != CAT_JEWEL && !fm50_nm.is_empty() && fm50_nm != fm35_nm;
    let bv_min_ilvl = if caps.bloodmark_min_ilvl > 0 {
        caps.bloodmark_min_ilvl
    } else {
        65
    };
    let has_bv_slot = caps.bloodmark_count > 0 && meta.ilvl >= bv_min_ilvl && !bv_nm.is_empty();
    let sevira_min_ilvl = if caps.sevira_bloodmark_min_ilvl > 0 { caps.sevira_bloodmark_min_ilvl } else { 65 };
    let has_amulet_sevira = meta.slot_id == SLOT_AMULET && caps.sevira_bloodmark_count > 0 && meta.ilvl >= sevira_min_ilvl;

    // Stack-allocated Forgemark candidate buffers (`st.len <= 6`, zero heap allocations per node!).
    // Tuple order: `(is_weak: u8, dead_prio_or_neg_tier: i16, val: u16, neg_tier: i16, idx: i8)`.
    type ForgemarkCand = (u8, i16, u16, i16, i8);
    const EMPTY_CAND: ForgemarkCand = (u8::MAX, i16::MAX, u16::MAX, i16::MAX, -1);
    let mut side_cands = [[EMPTY_CAND; 6]; 2];
    let mut side_cands_len = [0usize; 2];
    let mut t3_cands = [[EMPTY_CAND; 6]; 2];
    let mut t3_cands_len = [0usize; 2];
    let mut non_chase_all = [[EMPTY_CAND; 6]; 2];
    let mut non_chase_len = [0usize; 2];
    let mut bv_t2_fallback = [EMPTY_CAND; 6];
    let mut bv_t2_len = 0usize;
    let mut side_has_crafted_or_desec = [false; 2];
    let mut has_bv_veil = false;
    let mut has_any_fm_veil = false;

    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let mf = mod_flags(m);
        let mfam = mod_fam(m);
        let s = (mod_side(m) as usize).min(1);
        if (mf & (FLG_CRAFTED | FLG_DESEC)) != 0 {
            side_has_crafted_or_desec[s] = true;
        }
        if (mf & FLG_FM_VEILED) != 0 {
            has_any_fm_veil = true;
        }
        if mfam == FAM_ELDRA_VEIL || mfam == FAM_SEVIRA_VEIL {
            has_bv_veil = true;
        }
        if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) != 0 {
            continue;
        }
        if meta.is_good_mod(m) {
            let mt = mod_tier(m);
            if !is_chase_family(mfam) && !((mf & FLG_CRAFTED) != 0 && mod_ilvl(m) <= 1) {
                if mt >= 4 {
                    let cand = (1u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    if side_cands_len[s] < 6 {
                        side_cands[s][side_cands_len[s]] = cand;
                        side_cands_len[s] += 1;
                    }
                    if non_chase_len[s] < 6 {
                        non_chase_all[s][non_chase_len[s]] = cand;
                        non_chase_len[s] += 1;
                    }
                } else if mt == 3 {
                    let cand = (2u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    if t3_cands_len[s] < 6 {
                        t3_cands[s][t3_cands_len[s]] = cand;
                        t3_cands_len[s] += 1;
                    }
                    if non_chase_len[s] < 6 {
                        non_chase_all[s][non_chase_len[s]] = cand;
                        non_chase_len[s] += 1;
                    }
                } else if mt == 2 {
                    let cand = (3u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    if non_chase_len[s] < 6 {
                        non_chase_all[s][non_chase_len[s]] = cand;
                        non_chase_len[s] += 1;
                    }
                    if s == 1 && bv_t2_len < 6 {
                        bv_t2_fallback[bv_t2_len] = cand;
                        bv_t2_len += 1;
                    }
                } else if non_chase_len[s] < 6 {
                    non_chase_all[s][non_chase_len[s]] =
                        (4u8, -(mt as i16), mod_val(m), -(mt as i16), i as i8);
                    non_chase_len[s] += 1;
                }
            }
            continue;
        }
        let is_pure_dead = mfam == FAM_DEAD_P || mfam == FAM_DEAD_S;
        let strip_frac = !(FLG_FRAC as u64);
        let is_root_dead = is_pure_dead
            && meta
                .root_mod_fam_hashes
                .iter()
                .any(|&(rt, _)| rt != 0 && (rt & strip_frac) == (m & strip_frac));
        let cand = (
            0u8,
            mod_dead_priority(m, meta.slot_id) as i16,
            if is_pure_dead {
                u16::from(!is_root_dead)
            } else {
                mod_val(m)
            },
            if is_pure_dead { 0i16 } else { -(mod_tier(m) as i16) },
            i as i8,
        );
        if side_cands_len[s] < 6 {
            side_cands[s][side_cands_len[s]] = cand;
            side_cands_len[s] += 1;
        }
        if non_chase_len[s] < 6 {
            non_chase_all[s][non_chase_len[s]] = cand;
            non_chase_len[s] += 1;
        }
    }
    let mut dead_idx = [-1i8; 2];
    for s in 0..2 {
        side_cands[s][..side_cands_len[s]].sort_unstable();
        non_chase_all[s][..non_chase_len[s]].sort_unstable();
        if side_cands_len[s] > 0 {
            dead_idx[s] = side_cands[s][0].4;
        } else if t3_cands_len[s] > 0 {
            t3_cands[s][..t3_cands_len[s]].sort_unstable();
            dead_idx[s] = t3_cands[s][0].4;
        }
    }
    let bv_target_idx = if dead_idx[1] >= 0 {
        dead_idx[1]
    } else if bv_t2_len >= 2 {
        bv_t2_fallback[..bv_t2_len].sort_unstable();
        bv_t2_fallback[0].4
    } else {
        -1
    };

    let (max_p, max_s) = meta.max_ps();
    let side_acts = [
        (0usize, max_p as usize, ACT_HIDE_1, ACT_HIDE_35, ACT_HIDE_50, ACT_HIDE_2X_P),
        (1usize, max_s as usize, ACT_HIDE_S_1, ACT_HIDE_S_35, ACT_HIDE_S_50, ACT_HIDE_2X_S),
    ];
    for &(s, max_side, k1, k35, k50, k2x) in &side_acts {
        let cycle_setup_ok = !has_any_fm_veil
            && !caps.cycle_essences[s].is_empty()
            && !side_has_crafted_or_desec[1 - s]
            && max_side >= 2
            && non_chase_len[s] == max_side;
        // On 2-slot sides (e.g. Lament Amulet Prefix `2P`), 1 Forgemark already sets up the Cycle.
        let tidx = if dead_idx[s] >= 0 {
            dead_idx[s]
        } else if cycle_setup_ok && max_side == 2 {
            non_chase_all[s][0].4
        } else {
            -1
        };
        if tidx < 0 && !cycle_setup_ok {
            continue;
        }
        if tidx >= 0
            && meta.ilvl <= 64
            && let Some(c1) = rpr.fm1
        {
            out.push(Action { kind: k1, grade_perfect: false, target_idx: tidx, cost_d: c1 / cpd });
        }
        let allow_2x = !filter.inner_ply || filter.allow_inner_hide_2x_side == Some(s as u8);
        let dead_only_cnt = side_cands[s][..side_cands_len[s]]
            .iter()
            .filter(|c| c.0 == 0)
            .count();
        let mut pairs: [(i8, i8); 3] = [(-1, -1); 3];
        let mut pair_cnt = 0usize;
        if allow_2x {
            if !has_any_fm_veil && dead_only_cnt >= 2 {
                // When 2+ genuinely dead mods (`!is_good_mod`) already exist on this side,
                // ALWAYS target the 2 worst dead mods — NEVER veil a good mod (e.g. +38% Ele Res
                // or +29 Int) while leaving a dead mod behind, and keep dead-vs-good Exalt
                // branches strictly monotonic!
                let (a, b) = (side_cands[s][0].4, side_cands[s][1].4);
                pairs[0] = (a.min(b), a.max(b));
                pair_cnt = 1;
            } else if cycle_setup_ok && max_side >= 3 {
                let m0 = non_chase_all[s][0].4;
                let m1 = non_chase_all[s][1].4;
                let m2 = non_chase_all[s][2].4;
                for (a, b) in [(m0, m1), (m0, m2), (m1, m2)] {
                    let norm = (a.min(b), a.max(b));
                    if !pairs[..pair_cnt].contains(&norm) {
                        pairs[pair_cnt] = norm;
                        pair_cnt += 1;
                    }
                }
            } else if !has_any_fm_veil && side_cands_len[s] >= 2 {
                let (a, b) = (side_cands[s][0].4, side_cands[s][1].4);
                pairs[0] = (a.min(b), a.max(b));
                pair_cnt = 1;
            }
        }

        if (cat == CAT_JEWEL || meta.ilvl >= 35)
            && let Some(c35) = rpr.fm35
        {
            if tidx >= 0 {
                out.push(Action { kind: k35, grade_perfect: false, target_idx: tidx, cost_d: c35 / cpd });
            }
            for &(idx1, idx2) in &pairs[..pair_cnt] {
                out.push(Action {
                    kind: k2x,
                    grade_perfect: false,
                    target_idx: (idx1 << 3) | idx2,
                    cost_d: (2.0 * c35) / cpd,
                });
            }
        }
        if has_i50
            && meta.ilvl >= 50
            && let Some(c50) = rpr.fm50
        {
            if tidx >= 0 && !filter.inner_ply {
                out.push(Action { kind: k50, grade_perfect: false, target_idx: tidx, cost_d: c50 / cpd });
            }
            for &(idx1, idx2) in &pairs[..pair_cnt] {
                out.push(Action {
                    kind: k2x,
                    grade_perfect: true,
                    target_idx: (idx1 << 3) | idx2,
                    cost_d: (2.0 * c50) / cpd,
                });
            }
        }
    }

    if bv_target_idx >= 0 && !has_bv_veil {
        if has_bv_slot
            && let Some(cbv) = rpr.bloodvial
        {
            out.push(Action { kind: ACT_ELDRA, grade_perfect: false, target_idx: bv_target_idx, cost_d: cbv / cpd });
        }
        if has_amulet_sevira
            && let Some(csev) = rpr.sevira
        {
            out.push(Action { kind: ACT_ELDRA, grade_perfect: true, target_idx: bv_target_idx, cost_d: csev / cpd });
        }
    }

    // Upgrading Forgemarks (ilvl <= 35, mod_tier >= 2)
    if meta.ilvl <= 35
        && cat != CAT_JEWEL
        && let Some(uc) = rpr.upgrade_fm
    {
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if (mod_flags(m) & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0
                && meta.is_good_mod(m)
                && mod_tier(m) >= 2
                && pools.is_none_or(|p| p.next_tier_upgrade(mod_side(m), mod_fam(m), mod_tier(m), mod_val(m)).is_some())
            {
                out.push(Action { kind: ACT_UPGRADE_FM, grade_perfect: false, target_idx: i as i8, cost_d: uc / cpd });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_desecration(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    open_p: u8,
    open_s: u8,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let cat = slot_category(meta.slot_id);
    let (_, unfrac_p, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Prefix));
    let (_, unfrac_s, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Suffix));

    let allow = [
        (!caps.from_poe2db || caps.has_desecrated_p || pools.is_some_and(|p| !p.p0.is_empty()))
            && (open_p > 0 || unfrac_p > 0),
        (!caps.from_poe2db || caps.has_desecrated_s || pools.is_some_and(|p| !p.s0.is_empty()))
            && (open_s > 0 || unfrac_s > 0),
    ];
    let side_omen = [
        if open_p > 0 && open_s == 0 { Some(0.0) } else { rpr.sin_necro },
        if open_s > 0 && open_p == 0 { Some(0.0) } else { rpr.dex_necro },
    ];

    let mut has_rib_p = false;
    let mut has_rib_s = false;
    let anc_cost_cap = (filter.cur_eval * 0.25).max(1.2);

    // Preserved Bone
    if let Some(bone_c) = rpr.bone_pres {
        if allow[1]
            && let Some(om_c) = side_omen[1]
        {
            out.push(Action { kind: ACT_RIB_S, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
            has_rib_s = true;
        }
        if allow[0]
            && let Some(om_c) = side_omen[0]
        {
            out.push(Action { kind: ACT_RIB_P, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
            has_rib_p = true;
        }
    }
    // Ancient Bone (ilvl >= 40)
    if meta.ilvl >= 40
        && let Some(bone_c) = rpr.bone_anc
    {
        if allow[1]
            && let Some(om_c) = side_omen[1]
        {
            let cost_d = (bone_c + om_c) / cpd;
            if !(filter.inner_ply && has_rib_s && cost_d > anc_cost_cap) {
                out.push(Action { kind: ACT_ANCIENT_RIB_S, grade_perfect: false, target_idx: -1, cost_d });
            }
        }
        if allow[0]
            && let Some(om_c) = side_omen[0]
        {
            let cost_d = (bone_c + om_c) / cpd;
            if !(filter.inner_ply
                && has_rib_p
                && !(st.has_horror() && open_p >= 1)
                && cost_d > anc_cost_cap)
            {
                out.push(Action { kind: ACT_ANCIENT_RIB_P, grade_perfect: false, target_idx: -1, cost_d });
            }
        }
    }
    // Gnawed Bone (ilvl <= 64)
    if meta.ilvl <= 64
        && let Some(bone_c) = rpr.bone_gnawed
    {
        if allow[1]
            && !(filter.inner_ply && has_rib_s)
            && let Some(om_c) = side_omen[1]
        {
            out.push(Action { kind: ACT_GNAWED_RIB_S, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
        }
        if allow[0]
            && !(filter.inner_ply && has_rib_p)
            && let Some(om_c) = side_omen[0]
        {
            out.push(Action { kind: ACT_GNAWED_RIB_P, grade_perfect: false, target_idx: -1, cost_d: (bone_c + om_c) / cpd });
        }
    }

    // Abyssal Lord Omens: STRICTLY Weapons, Quivers & Jewellery ONLY (root-only)!
    if !filter.inner_ply
        && matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY)
        && let Some(bone_c) = rpr.bone_pres
    {
        for (li, &lord_opt) in rpr.lord_omens.iter().enumerate() {
            let Some(lord_c) = lord_opt else {
                continue;
            };
            for s in 0..2usize {
                let has_lord = pools.is_none_or(|p| {
                    if s == 0 { !p.desec_p_lords[li].is_empty() } else { !p.desec_s_lords[li].is_empty() }
                });
                if allow[s]
                    && has_lord
                    && let Some(om_c) = side_omen[s]
                {
                    out.push(Action {
                        kind: ACT_LORD_DESEC,
                        grade_perfect: s == 1,
                        target_idx: li as i8,
                        cost_d: (bone_c + om_c + lord_c) / cpd,
                    });
                }
            }
        }
    }
}

/// Check structural PoE2 1.0 preconditions for Double-Fracture Essence-Desecration Cycle
/// ("Free Omen of Light" Loop) on `side` (`0` = Prefix, `1` = Suffix).
///
/// Returns `Some((lone_unfrac_idx, lone_is_desec))` iff:
/// - Rare, uncorrupted, non-Jewel, no pending Veiled or Forgemark-Veiled mods,
/// - `side_count(side) == max_side(side)` (3/3, or 2/2 on Lament Amulet Prefix),
/// - `fractured_count(side) == max_side(side) - 1` (exactly 1 unfractured mod on `side`),
/// - Opposite side (and fractured mods on `side`) have 0 Crafted and 0 Desecrated mods.
#[inline]
pub fn find_essence_desec_cycle_target(
    st: &CraftState,
    meta: &ItemMeta,
    side: u8,
) -> Option<(usize, bool)> {
    if !st.is_rare() || meta.corrupted || slot_category(meta.slot_id) == CAT_JEWEL {
        return None;
    }
    if (st.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
        return None;
    }
    let (max_p, max_s) = meta.max_ps();
    let max_side = if side == 0 { max_p } else { max_s };
    if max_side < 2 {
        return None;
    }
    let mut side_cnt = 0u8;
    let mut frac_cnt = 0u8;
    let mut lone_idx: Option<usize> = None;
    let mut lone_is_desec = false;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let mf = mod_flags(m);
        if mod_side(m) == side {
            side_cnt += 1;
            if (mf & FLG_FRAC) != 0 {
                if (mf & (FLG_CRAFTED | FLG_DESEC)) != 0 {
                    return None;
                }
                frac_cnt += 1;
            } else {
                lone_idx = Some(i);
                lone_is_desec = (mf & FLG_DESEC) != 0;
            }
        } else if (mf & (FLG_CRAFTED | FLG_DESEC)) != 0 {
            return None;
        }
    }
    if side_cnt == max_side && frac_cnt == max_side - 1 {
        lone_idx.map(|idx| (idx, lone_is_desec))
    } else {
        None
    }
}

/// Fast zero-HashMap variant of [`cheapest_cycle_essence`] using pre-resolved prices.
pub(crate) fn cheapest_cycle_essence_resolved<'a>(
    st: &CraftState,
    meta: &ItemMeta,
    side: u8,
    lone_idx: usize,
    lone_is_desec: bool,
    caps: &'a SlotCapabilities,
    rpr: &ResolvedPrices,
) -> Option<(&'a CycleEssenceEntry, f64)> {
    let list = caps.cycle_essences.get(side as usize)?;
    let prices = rpr.cycle_essences.get(side as usize)?;
    if list.is_empty() {
        return None;
    }
    let strip_frac = !(FLG_FRAC as u64);
    let mut best: Option<(&'a CycleEssenceEntry, f64)> = None;
    for (ci, ce) in list.iter().enumerate() {
        let Some(price_c) = prices.get(ci).copied().flatten() else {
            continue;
        };
        if ce.name.eq_ignore_ascii_case("Essence of the Breach")
            || ce.name.eq_ignore_ascii_case("Essence of the Abyss")
        {
            continue;
        }
        let ce_hash = crate::state::fnv1a_lower_hash(&ce.family_str);
        let collides = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            if mod_side(m) != side || (i == lone_idx && !lone_is_desec) {
                return false;
            }
            if ce.fam_id != FAM_DEAD_P
                && ce.fam_id != FAM_DEAD_S
                && mod_fams_collide(mod_fam(m), ce.fam_id)
            {
                return true;
            }
            if ce_hash != 0 {
                let m_nf = m & strip_frac;
                return meta.root_mod_fam_hashes.iter().any(|&(rt, rh)| {
                    rh == ce_hash && rt != 0 && (rt & strip_frac) == m_nf
                });
            }
            false
        });
        if collides {
            continue;
        }
        let better = match best {
            None => true,
            Some((prev, prev_c)) => {
                price_c < prev_c - 1e-9
                    || ((price_c - prev_c).abs() <= 1e-9 && ce.name < prev.name)
            }
        };
        if better {
            best = Some((ce, price_c));
        }
    }
    best
}

/// Pick the cheapest priced, non-Breach, non-Abyss, non-colliding `perfect_essence` / `alloy`
/// scrubber on `side` for the Double-Fracture Essence-Desecration Cycle.
pub fn cheapest_cycle_essence<'a>(
    st: &CraftState,
    meta: &ItemMeta,
    side: u8,
    lone_idx: usize,
    lone_is_desec: bool,
    caps: &'a SlotCapabilities,
    pr: &SolverPrices,
) -> Option<(&'a CycleEssenceEntry, f64)> {
    let list = caps.cycle_essences.get(side as usize)?;
    if list.is_empty() {
        return None;
    }
    let strip_frac = !(FLG_FRAC as u64);
    let mut best: Option<(&'a CycleEssenceEntry, f64)> = None;
    for ce in list {
        if ce.name.eq_ignore_ascii_case("Essence of the Breach")
            || ce.name.eq_ignore_ascii_case("Essence of the Abyss")
        {
            continue;
        }
        let ce_hash = crate::state::fnv1a_lower_hash(&ce.family_str);
        let collides = (0..(st.len as usize)).any(|i| {
            let m = st.mods[i];
            if mod_side(m) != side || (i == lone_idx && !lone_is_desec) {
                return false;
            }
            if ce.fam_id != FAM_DEAD_P
                && ce.fam_id != FAM_DEAD_S
                && mod_fams_collide(mod_fam(m), ce.fam_id)
            {
                return true;
            }
            if ce_hash != 0 {
                let m_nf = m & strip_frac;
                return meta.root_mod_fam_hashes.iter().any(|&(rt, rh)| {
                    rh == ce_hash && rt != 0 && (rt & strip_frac) == m_nf
                });
            }
            false
        });
        if collides {
            continue;
        }
        let Some(price_c) = pr.price_chaos(&ce.name) else {
            continue;
        };
        let better = match best {
            None => true,
            Some((prev, prev_c)) => {
                price_c < prev_c - 1e-9
                    || ((price_c - prev_c).abs() <= 1e-9 && ce.name < prev.name)
            }
        };
        if better {
            best = Some((ce, price_c));
        }
    }
    best
}

fn emit_essence_desec_cycle(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    pools: Option<&ModPools>,
    caps: &SlotCapabilities,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let pres_c = rpr.bone_pres;
    let anc_c = if meta.ilvl >= 40 { rpr.bone_anc } else { None };
    let min_bone_c = match (pres_c, anc_c) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return,
    };

    for side in 0..2u8 {
        let Some((lone_idx, lone_is_desec)) = find_essence_desec_cycle_target(st, meta, side)
        else {
            continue;
        };
        let has_pool = !caps.from_poe2db
            || if side == 0 {
                caps.has_desecrated_p || pools.is_some_and(|p| !p.p0.is_empty())
            } else {
                caps.has_desecrated_s || pools.is_some_and(|p| !p.s0.is_empty())
            };
        if !has_pool {
            continue;
        }
        let Some((_, ess_c)) =
            cheapest_cycle_essence_resolved(st, meta, side, lone_idx, lone_is_desec, caps, rpr)
        else {
            continue;
        };
        let Some(necro_c) = (if side == 0 { rpr.sin_necro } else { rpr.dex_necro }) else {
            continue;
        };
        let first_c = if lone_is_desec {
            ess_c + necro_c + min_bone_c
        } else {
            necro_c + min_bone_c
        };
        out.push(Action {
            kind: if side == 0 {
                ACT_ESSENCE_DESEC_CYCLE_P
            } else {
                ACT_ESSENCE_DESEC_CYCLE_S
            },
            grade_perfect: false,
            target_idx: lone_idx as i8,
            cost_d: first_c / cpd,
        });
    }
}

fn emit_res_fluxes(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if slot_category(meta.slot_id) == CAT_JEWEL {
        return;
    }
    let mut n_ele_total = 0u8;
    let mut n_unfrac_ele = 0u8;
    let mut has_explicit_chaos = false;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        let mf = mod_flags(m);
        let f = mod_fam(m);
        // Any explicit Chaos Res (including Crafted/Desecrated Chaos Res) blocks Void Flux!
        if f == FAM_GOOD_CHAOS_RES || f == FAM_DESEC_S {
            has_explicit_chaos = true;
            continue;
        }
        // Crafted Ele Res cannot be converted by Resistance Fluxes.
        if (mf & FLG_CRAFTED) != 0 {
            continue;
        }
        if matches!(f, FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1) {
            n_ele_total += 1;
            if (mf & (FLG_FRAC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                n_unfrac_ele += 1;
            }
        }
    }
    if n_unfrac_ele == 0 {
        return;
    }
    if !has_explicit_chaos
        && let Some(vf_c) = rpr.void_flux
    {
        out.push(Action { kind: ACT_VOID_FLUX, grade_perfect: false, target_idx: -1, cost_d: vf_c / cpd });
    }
    if filter.inner_ply {
        return;
    }
    let (present_mask, unfrac_mask) = if meta.explicit_ele_mask != 0 {
        (meta.explicit_ele_mask & 0b111, (meta.explicit_ele_mask >> 4) & 0b111)
    } else {
        let pm = match n_ele_total { 0 => 0u8, 1 => 0b001, 2 => 0b011, _ => 0b111 };
        (pm, pm)
    };
    for &(bit, act_kind, fc_opt) in &[
        (1u8 << 0, ACT_BLAZING_FLUX, rpr.blazing_flux),
        (1u8 << 1, ACT_CHILLING_FLUX, rpr.chilling_flux),
        (1u8 << 2, ACT_CRACKLING_FLUX, rpr.crackling_flux),
    ] {
        if (present_mask & bit) == 0
            && (unfrac_mask & !bit) != 0
            && let Some(fc) = fc_opt
        {
            out.push(Action { kind: act_kind, grade_perfect: false, target_idx: -1, cost_d: fc / cpd });
        }
    }
}

/// Composable Chaos × Omen matrix:
/// - `Omen of Whittling` (+ Greater/Perfect Chaos)
/// - `Omen of Sinistral / Dextral Erasure` (+ Greater/Perfect Chaos)
/// - Stacked `Omen of Whittling + Sinistral / Dextral Erasure` (+ Greater/Perfect Chaos)
/// - Un-omened `Chaos Orb` (plus `Greater` / `Perfect` Chaos on renewal bases)
#[allow(clippy::too_many_arguments)]
fn emit_chaos_and_omens(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    fractured: bool,
    has_fm_veiled: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let cat = slot_category(meta.slot_id);
    let rc_opt = rpr.chaos;
    let gc_opt = if meta.ilvl >= 35 { rpr.greater_chaos } else { None };
    let pc_opt = if meta.ilvl >= 50 { rpr.perfect_chaos } else { None };
    let wh_opt = rpr.whittling;

    let push_chaos_grades = |out: &mut Vec<Action>, kind_g: u8, kind_p: u8, base_c: f64, idx_r: Option<i8>, idx_g: i8, idx_p: i8| {
        if let Some(ir) = idx_r
            && let Some(rc) = rc_opt
        {
            out.push(Action { kind: kind_g, grade_perfect: false, target_idx: ir, cost_d: (base_c + rc) / cpd });
        }
        if let Some(gc) = gc_opt {
            out.push(Action { kind: kind_g, grade_perfect: false, target_idx: idx_g, cost_d: (base_c + gc) / cpd });
        }
        if let Some(pc) = pc_opt {
            out.push(Action { kind: kind_p, grade_perfect: true, target_idx: idx_p, cost_d: (base_c + pc) / cpd });
        }
    };

    if !filter.inner_ply {
        let is_upgradeable_whittle = |idxs: &[usize; 6], cnt: usize| -> bool {
            let mut hits_crafted_keeper = false;
            let mut any_upgradeable = false;
            for &i in idxs.iter().take(cnt) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_CRAFTED) != 0 && mod_ilvl(m) <= 1 {
                    hits_crafted_keeper = true;
                }
                if !meta.is_good_mod(m) || (meta.ilvl >= 75 && mod_tier(m) >= 4) {
                    any_upgradeable = true;
                }
            }
            !hits_crafted_keeper && any_upgradeable
        };

        // 1. Plain Omen of Whittling (lowest-ilvl unfractured non-veiled mod across both sides)
        let (lo_idxs, lo_cnt, _lo_i) = select_remove_indices(st, RemoveSelector::LowestIlvl(SideFilter::Any));
        if !has_fm_veiled
            && lo_cnt > 0
            && let Some(wh_c) = wh_opt
            && is_upgradeable_whittle(&lo_idxs, lo_cnt)
        {
            push_chaos_grades(out, ACT_WHITTLE_G, ACT_WHITTLE_P, wh_c, Some(1), -1, -1);
        }

        // 2. Sinistral / Dextral Erasure AND stacked Whittling + Erasure
        if !has_fm_veiled && cat != CAT_JEWEL {
            for &(side_f, opp_f, er_opt, era_act, wh_era_act) in &[
                (SideFilter::Prefix, SideFilter::Suffix, rpr.sin_erasure, ACT_ERASURE_P, ACT_WHITTLE_ERASURE_P),
                (SideFilter::Suffix, SideFilter::Prefix, rpr.dex_erasure, ACT_ERASURE_S, ACT_WHITTLE_ERASURE_S),
            ] {
                let Some(er_c) = er_opt else {
                    continue;
                };
                let (s_idxs, s_cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
                let mut s_dead = 0u8;
                let mut s_good = 0u8;
                for &i in s_idxs.iter().take(s_cnt) {
                    let m = st.mods[i];
                    if (mod_flags(m) & FLG_FM_VEILED) != 0 {
                        continue;
                    }
                    if meta.is_good_mod(m) { s_good += 1; } else { s_dead += 1; }
                }
                if s_dead > 0 && s_good <= 2 {
                    push_chaos_grades(out, era_act, era_act, er_c, Some(1), -1, -1);
                }
                if let Some(wh_c) = wh_opt {
                    let (ls_idxs, ls_cnt, ls_i) = select_remove_indices(st, RemoveSelector::LowestIlvl(side_f));
                    let (_, _, lo_opp_i) = select_remove_indices(st, RemoveSelector::LowestIlvl(opp_f));
                    if ls_cnt > 0 && lo_opp_i <= ls_i && is_upgradeable_whittle(&ls_idxs, ls_cnt) {
                        push_chaos_grades(out, wh_era_act, wh_era_act, wh_c + er_c, Some(1), -1, -1);
                    }
                }
            }
        }
    }

    // 3. Un-omened Chaos Orb
    if !has_fm_veiled && st.len >= 1 {
        let (u_idxs, unfrac_cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Any));
        if unfrac_cnt >= 1 {
            let strong_unfrac_cnt = u_idxs
                .iter()
                .take(unfrac_cnt)
                .filter(|&&i| {
                    let m = st.mods[i];
                    let mt = mod_tier(m);
                    (mod_flags(m) & FLG_FM_VEILED) == 0
                        && meta.is_good_mod(m)
                        && mt > 0
                        && mt <= 2
                })
                .count();
            let has_strong_prefix_or_chase = u_idxs.iter().take(unfrac_cnt).any(|&i| {
                let m = st.mods[i];
                let mt = mod_tier(m);
                (mod_flags(m) & FLG_FM_VEILED) == 0
                    && meta.is_good_mod(m)
                    && mt > 0
                    && mt <= 2
                    && (mod_side(m) == 0 || is_chase_family(mod_fam(m)))
            });
            let has_strong_unfrac = has_strong_prefix_or_chase || strong_unfrac_cnt >= 2;
            let has_scrubbable_desec = u_idxs.iter().take(unfrac_cnt).any(|&i| {
                let m = st.mods[i];
                (mod_flags(m) & (FLG_DESEC | FLG_VEILED)) != 0
                    && (!meta.is_good_mod(m)
                        || (!is_chase_family(mod_fam(m)) && mod_tier(m) >= 2))
            });
            let strong_non_desec_cnt = u_idxs
                .iter()
                .take(unfrac_cnt)
                .filter(|&&i| {
                    let m = st.mods[i];
                    let mt = mod_tier(m);
                    (mod_flags(m) & (FLG_FM_VEILED | FLG_DESEC | FLG_VEILED)) == 0
                        && meta.is_good_mod(m)
                        && mt > 0
                        && mt <= 2
                })
                .count();
            let has_strong_non_desec_prefix_or_chase = u_idxs.iter().take(unfrac_cnt).any(|&i| {
                let m = st.mods[i];
                let mt = mod_tier(m);
                (mod_flags(m) & (FLG_FM_VEILED | FLG_DESEC | FLG_VEILED)) == 0
                    && meta.is_good_mod(m)
                    && mt > 0
                    && mt <= 2
                    && (mod_side(m) == 0 || is_chase_family(mod_fam(m)))
            });
            let allow_chaos = unfrac_cnt == 1
                || (has_scrubbable_desec
                    && ((!fractured && strong_unfrac_cnt <= 2)
                        || (fractured
                            && !has_strong_non_desec_prefix_or_chase
                            && strong_non_desec_cnt <= 1)))
                || !has_strong_unfrac;
            let mut emitted_reg = false;
            if allow_chaos && let Some(ch_c) = rc_opt {
                out.push(Action { kind: ACT_CHAOS_1C, grade_perfect: false, target_idx: -1, cost_d: ch_c / cpd });
                emitted_reg = true;
            }
            if !(filter.inner_ply && emitted_reg)
                && (unfrac_cnt == 1 || (fractured && !has_strong_unfrac && unfrac_cnt <= 2))
            {
                push_chaos_grades(out, ACT_CHAOS_1C, ACT_CHAOS_1C, 0.0, None, 1, 2);
            }
        }
    }
}

fn emit_annul_and_omens(
    st: &CraftState,
    rpr: &ResolvedPrices,
    has_fm_veiled: bool,
    filter: ActionEmitFilter,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    let Some(an_c) = rpr.annul else {
        return;
    };
    if !filter.inner_ply && !has_fm_veiled {
        let (_, desec_cnt, _) = select_remove_indices(st, RemoveSelector::Desecrated);
        if desec_cnt > 0
            && let Some(ol_c) = rpr.omen_light
        {
            out.push(Action { kind: ACT_OMEN_LIGHT, grade_perfect: false, target_idx: -1, cost_d: (ol_c + an_c) / cpd });
        }
    }
    let (_, unfrac_cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(SideFilter::Any));
    if unfrac_cnt >= 2 || (unfrac_cnt == 1 && st.len >= 2) {
        out.push(Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: an_c / cpd });
    }
    if !filter.inner_ply {
        for &(side_f, act_kind, om_opt) in &[
            (SideFilter::Prefix, ACT_ANNUL_P, rpr.sin_annul),
            (SideFilter::Suffix, ACT_ANNUL_S, rpr.dex_annul),
        ] {
            let (_, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
            if cnt > 0
                && let Some(om_c) = om_opt
            {
                out.push(Action { kind: act_kind, grade_perfect: false, target_idx: -1, cost_d: (om_c + an_c) / cpd });
            }
        }
    }
}

fn emit_fracture(
    st: &CraftState,
    meta: &ItemMeta,
    rpr: &ResolvedPrices,
    fractured: bool,
    has_fm_veiled: bool,
    cpd: f64,
    out: &mut Vec<Action>,
) {
    if fractured || has_fm_veiled || slot_category(meta.slot_id) == CAT_JEWEL {
        return;
    }
    let fracturable_cnt = (0..(st.len as usize))
        .filter(|&i| (mod_flags(st.mods[i]) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0)
        .count();
    if fracturable_cnt >= 4
        && let Some(fr_c) = rpr.fracture
    {
        out.push(Action { kind: ACT_FRACTURE, grade_perfect: false, target_idx: -1, cost_d: fr_c / cpd });
    }
}

/// Pure, slot-agnostic stationary-renewal check for `chaos_spam_bellman_ev`:
/// Returns `true` iff repeating an un-omened Chaos Orb on a miss lands back in an
/// equivalent re-clickable base state (never risking a strong T1/T2 unfractured keeper!).
pub fn is_repeatable_chaos_base(root: &CraftState, meta: &ItemMeta) -> bool {
    let rflg = root.flags_union();
    if (rflg & (FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) != 0 || root.len == 0 {
        return false;
    }
    let (u_idxs, unfrac_cnt, _) = select_remove_indices(root, RemoveSelector::AnyUnfrac(SideFilter::Any));
    if unfrac_cnt == 0 {
        return false;
    }
    let fractured = meta.fractured_item || (rflg & FLG_FRAC) != 0;
    // Case A: Fractured item with exactly 1 unfractured mod -> exact 1-state Markov renewal!
    if fractured && unfrac_cnt == 1 {
        return true;
    }
    // Case B: Any item (Fractured or Clean) with 0 strong prefix/chase unfractured mods and < 2
    // strong unfractured mods -> misses remain equivalent brick bases with the same anchor!
    // On fractured items, a non-chase T2+ Desecrated mod is itself scrubbable filler rather than a keeper.
    let is_unfrac_keeper = |m: u64| -> bool {
        let mt = mod_tier(m);
        if !meta.is_good_mod(m) || mt == 0 || mt > 2 {
            return false;
        }
        if fractured
            && (mod_flags(m) & FLG_DESEC) != 0
            && !is_chase_family(mod_fam(m))
            && mt >= 2
        {
            return false;
        }
        true
    };
    let strong_unfrac_cnt = u_idxs
        .iter()
        .take(unfrac_cnt)
        .filter(|&&i| is_unfrac_keeper(root.mods[i]))
        .count();
    let has_strong_prefix_or_chase = u_idxs.iter().take(unfrac_cnt).any(|&i| {
        let m = root.mods[i];
        is_unfrac_keeper(m) && (mod_side(m) == 0 || is_chase_family(mod_fam(m)))
    });
    !(has_strong_prefix_or_chase || strong_unfrac_cnt >= 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{parse_poe2_item, short_action_name, state_from_parsed};
    use crate::poe2db::Poe2Db;
    use crate::state::{
        FAM_CAST_SPEED, FAM_DEAD_P, FAM_DEAD_S, FAM_FLAT_ES, FAM_GOOD_SPIRIT, FAM_HORROR,
        FAM_PCT_ES, SLOT_AMULET, SLOT_BODY, SLOT_HELMET,
    };

    #[test]
    fn lament_amulet_minus_one_prefix_enforces_2p_cap_and_free_suffix_exalt() {
        let txt = "\
Item Class: Amulets
Rarity: Rare
Empyrean Braid
Lament Amulet
--------
Requires: Level 48
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
{ Prefix Modifier \"Marchioness'\" (Tier: 2) }
+43(43-46) to Spirit
{ Prefix Modifier \"Hopeful\" (Tier: 3) — Life }
3(3-4)% increased maximum Life
{ Fractured Suffix Modifier \"of Battle\" (Tier: 1) — Attack }
+3 to Level of all Melee Skills
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance
--------
Fractured Item";
        let pdb = Poe2Db::empty();
        let parsed = parse_poe2_item(txt, &pdb).expect("parse Lament Amulet");
        let (st, meta) = state_from_parsed(&parsed);
        assert_eq!(meta.max_ps(), (2, 3), "Lament Amulet must cap Prefixes at 2");
        assert_eq!(st.open_ps_for(&meta), (0, 1), "2P/2S Lament Amulet has 0 open P and 1 open S");

        let pr = SolverPrices::test_fixture();
        let mut acts = Vec::new();
        generate_legal_actions(&st, &meta, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_P2)),
            "2P Lament Amulet must NOT allow Prefix Exalt!"
        );
        let ex_s = acts
            .iter()
            .find(|a| a.kind == ACT_EXALT_S && !a.grade_perfect)
            .expect("2P/2S Lament Amulet allows Suffix Exalt");
        let desc = describe_orb_move(&st, ex_s, &meta, &pr, None);
        assert!(
            desc.omen.starts_with("NONE"),
            "2/2 Prefixes full on Lament Amulet requires NO Dextral Exaltation Omen, got: {}",
            desc.omen
        );
    }

    #[test]
    fn generic_repeatable_chaos_unlocks_fractured_amulet_and_body_without_slot_hacks() {
        let pr = SolverPrices::test_fixture();

        // Fractured +50 Spirit Amulet + 2 junk unfractured mods -> Chaos legal AND repeatable!
        let am_meta = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            fractured_item: true,
            ..ItemMeta::default()
        };
        let am_st = CraftState::empty()
            .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 50, FLG_FRAC))
            .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));
        assert!(is_repeatable_chaos_base(&am_st, &am_meta));
        let mut acts = Vec::new();
        generate_legal_actions(&am_st, &am_meta, &pr, None, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
            "Fractured +50 Spirit Amulet with 2 junk mods MUST emit Chaos Orb!"
        );

        // Fractured T1 Flat ES Body Armour + T1 %ES unfractured + junk -> NOT repeatable (protects T1 %ES!)
        let body_meta = ItemMeta {
            slot_id: SLOT_BODY,
            ilvl: 80,
            fractured_item: true,
            ..ItemMeta::default()
        };
        let body_st = CraftState::empty()
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 75, 91, FLG_FRAC))
            .with_added(pack_mod(0, FAM_PCT_ES, 1, 78, 107, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));
        assert!(
            !is_repeatable_chaos_base(&body_st, &body_meta),
            "Must NOT treat unfractured T1 %ES + junk as a repeatable Chaos brick!"
        );
    }

    #[test]
    fn fractured_spirit_amulet_emits_regular_greater_and_perfect_chaos_grades() {
        let pr = SolverPrices::test_fixture();
        let am_st = CraftState::empty()
            .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 50, FLG_FRAC))
            .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));

        // ilvl 82: Regular (-1), Greater (1, i35+), and Perfect (2, i50+) all emitted & decoded cleanly
        let am_i82 = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            fractured_item: true,
            ..ItemMeta::default()
        };
        let mut acts = Vec::new();
        generate_legal_actions(&am_st, &am_i82, &pr, None, &mut acts);
        let chaos_acts: Vec<&Action> = acts.iter().filter(|a| a.kind == ACT_CHAOS_1C).collect();
        let reg = chaos_acts
            .iter()
            .find(|a| a.target_idx == -1)
            .expect("Regular 1c Chaos emitted");
        let grt = chaos_acts
            .iter()
            .find(|a| a.target_idx == 1)
            .expect("Greater Chaos (target_idx=1) emitted on Fractured +50 Spirit Amulet");
        let prf = chaos_acts
            .iter()
            .find(|a| a.target_idx == 2)
            .expect("Perfect Chaos (target_idx=2) emitted on Fractured +50 Spirit Amulet");

        assert_eq!(
            decode_orb_op(grt, &am_i82),
            OrbOp::Chaos {
                grade: OrbGrade::Greater,
                remove: RemoveSelector::AnyUnfrac(SideFilter::Any),
            }
        );
        assert_eq!(
            decode_orb_op(prf, &am_i82),
            OrbOp::Chaos {
                grade: OrbGrade::Perfect,
                remove: RemoveSelector::AnyUnfrac(SideFilter::Any),
            }
        );
        let d_reg = describe_orb_move(&am_st, reg, &am_i82, &pr, None);
        let d_grt = describe_orb_move(&am_st, grt, &am_i82, &pr, None);
        let d_prf = describe_orb_move(&am_st, prf, &am_i82, &pr, None);
        assert_eq!(
            short_action_name("CHAOS_1C", &d_reg.label),
            ("Chaos Orb (1c)".into(), "REROLL".into())
        );
        assert_eq!(
            short_action_name("CHAOS_1C", &d_grt.label),
            ("Greater Chaos (i35+)".into(), "REROLL".into())
        );
        assert_eq!(
            short_action_name("CHAOS_1C", &d_prf.label),
            ("Perfect Chaos (i50+)".into(), "REROLL".into())
        );

        // ilvl 40 gates out Perfect (i50+) while preserving Regular + Greater (i35+)
        let am_i40 = ItemMeta { ilvl: 40, ..am_i82 };
        generate_legal_actions(&am_st, &am_i40, &pr, None, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == -1));
        assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == 1));
        assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == 2));

        // 3 unfractured junk mods on fractured base: Regular allowed, Greater/Perfect skipped
        let am_3junk = am_st.with_added(pack_mod(1, FAM_DEAD_S, 6, 15, 0, 0));
        generate_legal_actions(&am_3junk, &am_i82, &pr, None, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == -1));
        assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx >= 1));
    }

    #[test]
    fn generic_whittling_protects_any_ilvl1_crafted_mod_not_only_horror() {
        let pr = SolverPrices::test_fixture();
        let meta = ItemMeta {
            slot_id: SLOT_HELMET,
            ilvl: 82,
            ..ItemMeta::default()
        };
        let mut acts = Vec::new();

        // 1. Non-Horror crafted/essence mod at ilvl 1 (even tied with an ilvl 1 dead mod or low-tier)
        //    MUST block plain Omen of Whittling, while still allowing stacked Sinistral Erasure + Whittling
        //    to snipe the opposite Prefix side (ilvl 20 dead Prefix).
        let crafted_non_horror_i1 = CraftState::empty()
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0))
            .with_added(pack_mod(0, FAM_DEAD_P, 6, 20, 0, 0))
            .with_added(pack_mod(1, FAM_CAST_SPEED, 4, 1, 14, FLG_CRAFTED))
            .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0));
        generate_legal_actions(&crafted_non_horror_i1, &meta, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_WHITTLE_G | ACT_WHITTLE_P)),
            "Plain Whittling MUST protect ANY ilvl<=1 FLG_CRAFTED mod (not just FAM_HORROR)"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_WHITTLE_ERASURE_P),
            "Stacked Whittling + Sinistral Erasure MUST remain legal to snipe Prefix i20 past Suffix i1"
        );

        // 2. Classic ilvl 1 Essence of Horror (FAM_HORROR + FLG_CRAFTED) remains protected.
        let horror_i1 = CraftState::empty()
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0))
            .with_added(pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED))
            .with_added(pack_mod(1, FAM_DEAD_S, 6, 1, 0, 0));
        generate_legal_actions(&horror_i1, &meta, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_WHITTLE_G | ACT_WHITTLE_P)),
            "ilvl 1 Essence of Horror tied with ilvl 1 dead mod MUST block plain Whittling"
        );

        // 3. A crafted mod with ilvl > 1 (e.g. ilvl 40 dead/upgradeable mod) IS eligible for Whittling.
        let crafted_i40 = CraftState::empty()
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 5, 40, 0, FLG_CRAFTED))
            .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0));
        generate_legal_actions(&crafted_i40, &meta, &pr, None, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_WHITTLE_G),
            "Crafted mod with ilvl > 1 that is dead/upgradeable MUST still allow Whittling"
        );
    }

    #[test]
    fn essence_of_the_breach_fractures_item_blocks_forgemarks_and_charges_necrotic_catalysts() {
        use crate::poe2db::tags_to_catalyst_mask;
        use crate::solver::{CAT_TAG_MINION, EssenceEntry};
        use crate::state::{
            FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, compute_finishing_cost_for_state,
        };

        let pr = SolverPrices::test_fixture();
        let meta = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 80,
            actual_quality: 0,
            ..ItemMeta::default()
        };
        let mut pools = ModPools::default();
        pools.caps.initialized = true;
        pools.caps.essences.push(EssenceEntry {
            name: "Essence of the Breach".into(),
            side: 0,
            fam: FAM_CRAFTED_CHASE,
            tier: 1,
            ilvl: 1,
            val: 20,
            is_greater: false,
            is_perfect: true,
            is_alloy: false,
            mod_text: "+20% to Maximum Quality".into(),
        });

        // Clean Q0 2-Minion-mod Ring (P3/S3)
        let st_clean = CraftState::empty()
            .with_added(pack_mod(0, FAM_DEAD_P, 6, 40, 0, 0))
            .with_added(pack_mod(0, FAM_DEAD_P, 5, 50, 0, 0))
            .with_added(pack_mod(0, FAM_DEAD_P, 4, 60, 0, 0))
            .with_added(pack_mod(1, FAM_CRIT_CHANCE, 1, 70, 7, 0))
            .with_added(pack_mod(1, FAM_CRIT_MULTI, 1, 70, 5, 0))
            .with_added(pack_mod(1, FAM_GOOD_RES, 4, 40, 28, 0));

        // 1. Finishing cost BEFORE Essence of the Breach: 20x Necrotic Catalyst (Q0 -> Q20)
        let fc_before = compute_finishing_cost_for_state(&st_clean, &meta, &pr);
        assert_eq!(fc_before.quality_currency.as_deref(), Some("Necrotic Catalyst"));
        assert_eq!(fc_before.missing_quality, 20);
        assert!(fc_before.quality_cost_div > 0.0);

        // 2. Apply Essence of the Breach -> MUST stamp BOTH FLG_CRAFTED | FLG_FRAC!
        let breach_act = Action {
            kind: ACT_ESSENCE_RARE,
            grade_perfect: false,
            target_idx: 0,
            cost_d: 0.2,
        };
        let mut trans = Vec::new();
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        apply_orb_op(
            &st_clean,
            &breach_act,
            &meta,
            &pools,
            &mut pbuf,
            &mut pbuf2,
            &mut trans,
        );
        assert!(!trans.is_empty(), "Essence of the Breach must produce transitions");
        for &(_, post) in &trans {
            assert_ne!(
                post.flags_union() & FLG_FRAC,
                0,
                "Essence of the Breach MUST fracture the item (FLG_FRAC)"
            );
            assert!(
                (0..(post.len as usize)).any(|i| {
                    let m = post.mods[i];
                    mod_fam(m) == FAM_CRAFTED_CHASE
                        && (mod_flags(m) & (FLG_CRAFTED | FLG_FRAC)) == (FLG_CRAFTED | FLG_FRAC)
                }),
                "+20% Max Quality mod from Essence of the Breach must carry FLG_CRAFTED | FLG_FRAC"
            );

            // 3. After Essence of the Breach, NO Forgemark / Hide / Auric Gold / Bloodvial / Fracturing Orb is legal!
            let mut post_acts = Vec::new();
            generate_legal_actions(&post, &meta, &pr, Some(&pools), &mut post_acts);
            assert!(
                !post_acts.iter().any(|a| matches!(
                    a.kind,
                    ACT_HIDE_1
                        | ACT_HIDE_35
                        | ACT_HIDE_50
                        | ACT_HIDE_S_1
                        | ACT_HIDE_S_35
                        | ACT_HIDE_S_50
                        | ACT_HIDE_2X_P
                        | ACT_HIDE_2X_S
                        | ACT_ELDRA
                        | ACT_FRACTURE
                )),
                "Fractured post-Breach ring must NEVER emit Forgemarks, Hides, Bloodvials, or Fracturing Orb"
            );

            // 4. Finishing cost AFTER Essence of the Breach: 40x Necrotic Catalyst (Q0 -> Q40)!
            let fc_after = compute_finishing_cost_for_state(&post, &meta, &pr);
            assert_eq!(fc_after.quality_currency.as_deref(), Some("Necrotic Catalyst"));
            assert_eq!(fc_after.missing_quality, 40);
            assert!(
                (fc_after.quality_cost_div - 2.0 * fc_before.quality_cost_div).abs() < 1e-9,
                "Q0->Q40 finishing cost must be exactly 2x Q0->Q20 (40x vs 20x Necrotic Catalyst)"
            );
        }

        // 5. Necrotic Catalyst maps cleanly from `minion` tag for Catalysing Exalt on Amulets/Rings.
        assert_eq!(tags_to_catalyst_mask(&["minion".into()]), CAT_TAG_MINION);
    }

    #[test]
    fn amulet_breach_34q_finishing_cost_and_focus_eldra_deterministic_pool() {
        use crate::state::{
            FAM_CRAFTED_CHASE, FAM_ELDRA_S, FAM_MINION, FAM_SPELL_LVL, SLOT_FOCUS,
            compute_finishing_cost_for_state,
        };

        let mut pr = SolverPrices::test_fixture();
        pr.cpd = 23.35;
        pr.prices_chaos.insert("necrotic catalyst".into(), 0.90);
        pr.prices_chaos.insert("sibilant catalyst".into(), 4.00);
        pr.prices_chaos.insert("reaver catalyst".into(), 8.10);

        let meta_am = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            actual_quality: 0,
            ..Default::default()
        };

        // +3 Minion + Essence of the Breach -> 34x Necrotic Catalyst (~1.31d)
        let st_minion = CraftState::empty()
            .with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_CRAFTED | FLG_FRAC))
            .with_added(pack_mod(1, FAM_MINION, 1, 75, 3, 0));
        let fc_m = compute_finishing_cost_for_state(&st_minion, &meta_am, &pr);
        assert_eq!(fc_m.quality_currency.as_deref(), Some("Necrotic Catalyst"));
        assert_eq!(fc_m.missing_quality, 34);
        assert!((fc_m.quality_cost_div - (34.0 * 0.90 / 23.35)).abs() < 1e-6);

        // +3 Spell + Essence of the Breach -> 34x Sibilant Catalyst (~5.82d)
        let st_spell = CraftState::empty()
            .with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_CRAFTED | FLG_FRAC))
            .with_added(pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0));
        let fc_s = compute_finishing_cost_for_state(&st_spell, &meta_am, &pr);
        assert_eq!(fc_s.quality_currency.as_deref(), Some("Sibilant Catalyst"));
        assert_eq!(fc_s.missing_quality, 34);
        assert!((fc_s.quality_cost_div - (34.0 * 4.00 / 23.35)).abs() < 1e-6);

        // Already Q34 -> 0 missing quality
        let meta_am_q34 = ItemMeta {
            actual_quality: 34,
            ..meta_am
        };
        assert_eq!(
            compute_finishing_cost_for_state(&st_minion, &meta_am_q34, &pr).missing_quality,
            0
        );

        // PoE2 1.0.1 Focus Bloodvial of Eldra fallback: 3-mod pool resolves to 100% FAM_ELDRA_S
        let focus_caps = crate::solver::SlotCapabilities::fallback(SLOT_FOCUS, Some("Focus"));
        assert_eq!(focus_caps.bloodmark_count, 3);
        assert!(
            focus_caps
                .bloodmark_outcomes
                .iter()
                .all(|&(_, tok)| mod_fam(tok) == FAM_ELDRA_S),
            "Focus Bloodvial of Eldra 3-mod pool must map cleanly to FAM_ELDRA_S"
        );
    }
}

