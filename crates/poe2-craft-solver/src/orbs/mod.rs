//! Composable PoE2 1.0 Orb × Omen Rules Engine.
//!
//! Module map:
//! - `mod.rs`: Orthogonal primitives (`SideFilter`, `OrbGrade`, `RemoveSelector`, `OrbOp`),
//!   action decoder (`decode_orb_op`), slot currency tables, and move descriptor (`describe_orb_move`).
//! - [`apply`]: State transition engine (`apply_orb_op`, `select_remove_indices`, pool rolls, alchemy, reveal).
//! - [`legal`]: Pre-resolved price cache (`ResolvedPrices`), legality gates, and `generate_legal_actions`.
//! - `tests`: Unit tests for orb mechanics, legality, and transitions.

mod apply;
mod legal;
#[cfg(test)]
mod tests;

pub use apply::{apply_orb_op, select_remove_indices};
pub use legal::{
    cheapest_cycle_essence, find_essence_desec_cycle_target, generate_legal_actions,
    is_repeatable_chaos_base,
};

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
    add_trans, coalesce_trans, describe_mod_token_for_meta, prune_states_top_k, resolve_caps,
};
use crate::state::{
    CAT_JEWEL, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, CraftState, FAM_DEAD_P, FAM_DEAD_S,
    FAM_DESEC_RES_T1, FAM_DESEC_S, FAM_DESEC_VEIL, FAM_DESEC_VEIL_ANC_P, FAM_DESEC_VEIL_ANC_S,
    FAM_DESEC_VEIL_P, FAM_ELDRA_DECOMP, FAM_ELDRA_VEIL, FAM_GOOD_CHAOS_RES, FAM_GOOD_RES,
    FAM_GOOD_RES_T1, FAM_HIDE1_VEIL, FAM_HIDE35_VEIL, FAM_HIDE50_VEIL, FAM_LORD_AMANAMU_VEIL,
    FAM_LORD_KURGAL_VEIL, FAM_LORD_ULAMAN_VEIL, FAM_SEVIRA_VEIL, FLG_CRAFTED, FLG_DESEC,
    FLG_FM_VEILED, FLG_FRAC, FLG_VEILED, ItemMeta, SLOT_AMULET, SLOT_BELT, SLOT_RING,
    SLOT_SCEPTRE, SLOT_STAFF, SLOT_WAND, is_chase_family, mod_dead_priority, mod_fam,
    mod_fams_collide, mod_flags, mod_ilvl, mod_side, mod_tier, mod_val, pack_mod, slot_category,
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
            let (pres_nm, anc_nm, _) = slot_bone_names(meta.slot_id);
            let use_ancient = act.grade_perfect && !anc_nm.is_empty();
            OrbOp::EssenceDesecCycle {
                side,
                target_idx: act.target_idx,
                bone_name: if use_ancient { anc_nm } else { pres_nm },
                min_ilvl: if use_ancient { 40 } else { 0 },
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
    // Verified PoE2 1.0.1 Mods.datc64 (Domain=30): Crossbow (3), Quarterstaff (6), Spear (4),
    // Talisman (7), Trap (2), and Sceptre (2) ALL have legal Bloodvial of Komaki pools;
    // only Axes, Claws, and Flails have 0 Domain=30 bloodmarks (plus Quiver/Jewel).
    if matches!(
        meta.canonical_slot_key(),
        Some("One-Hand Axe" | "Two-Hand Axe" | "Claw" | "Flail")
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
        CAT_JEWEL => (
            "Raw Bloodstone",
            "Raw Bloodstone",
            "Bloodstone of Sevira",
            "Preserved Cranium",
        ),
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
    let (fm35, fm50, bv_nm, bone_nm) = slot_forgemark_names_for_meta(meta);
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
            "Remove 1 mod & roll replacement (Regular Chaos, ilvl>=0)",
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
            if let Some((cat_name, missing_q, target_desc)) =
                crate::state::jewellery_catalyst_finish_step(st, meta)
            {
                return OrbMoveDesc::new(
                    "NONE",
                    format!(
                        "STOP & CATALYSE: Apply {missing_q}x {cat_name} (-> {target_desc}), then list"
                    ),
                    "Catalyse & List",
                    format!(
                        "Apply {missing_q}x {cat_name} to reach {target_desc}, then list (catalyst cost deducted)"
                    ),
                );
            }
            let label = if meta.corrupted {
                "STOP & SELL AS-IS (Corrupted — list directly)"
            } else if st.is_unique() || meta.is_unique_item {
                "STOP & SELL AS-IS (Unique — list directly)"
            } else if meta.has_jewel_socket_rune {
                "STOP & SELL AS-IS (Jewel Socket augment — no Iron Rune sockets)"
            } else if matches!(cat, CAT_JEWELLERY | CAT_QUIVER | CAT_JEWEL)
                || matches!(meta.slot_id, SLOT_WAND | SLOT_STAFF | SLOT_SCEPTRE)
            {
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
            "Orb of Alchemy (Normal -> 4-mod Rare)",
            "Orb of Alchemy",
            "Normal -> Rare (4 random mods from Prefix/Suffix pools)",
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
                        |tok| format!("{nm} ({})", describe_mod_token_for_meta(tok, meta)),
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
                        |tok| format!("{nm} ({})", describe_mod_token_for_meta(tok, meta)),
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
                    describe_mod_token_for_meta(a, meta),
                    describe_mod_token_for_meta(b, meta)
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
                    describe_mod_token_for_meta(a, meta),
                    describe_mod_token_for_meta(b, meta)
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
                let blk = if side == 0 {
                    st.prefix_blocked_mask_for(meta.slot_id)
                } else {
                    st.suffix_blocked_mask()
                };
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

