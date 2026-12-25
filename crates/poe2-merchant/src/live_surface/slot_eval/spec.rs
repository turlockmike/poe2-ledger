//! Exhaustive [`SurfaceSlot`] enum and central [`SurfaceSlotSpec`] parameter table covering all
//! 25 supported Live Trade2 Slot Surface profiles with ZERO silent `_ =>` wildcard fallbacks.

#![forbid(unsafe_code)]

use crate::live_surface::types::SLOT_TWO_HAND_SWORD;
use poe2_craft_solver::state::{
    SLOT_AMULET, SLOT_BELT, SLOT_BODY, SLOT_BOOTS, SLOT_BOW, SLOT_CROSSBOW, SLOT_FOCUS,
    SLOT_GLOVES, SLOT_HELMET, SLOT_JEWEL, SLOT_QUARTERSTAFF, SLOT_QUIVER, SLOT_RING, SLOT_SCEPTRE,
    SLOT_SHIELD, SLOT_WAND,
};

/// Exhaustive enumeration of all 25 supported Live Trade2 Slot Surface profiles.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub(crate) enum SurfaceSlot {
    BootsInt,
    BootsDexInt,
    GlovesInt,
    GlovesStr,
    GlovesStrDex,
    GlovesStrInt,
    GlovesDexInt,
    HelmetInt,
    Focus,
    TowerShield,
    CrestShield,
    BodyArmourInt,
    Amulet,
    TwoHandSword,
    Crossbow,
    Sceptre,
    Ring,
    Belt,
    Wand,
    Quarterstaff,
    Bow,
    Quiver,
    SapphireJewel,
    RubyJewel,
    EmeraldJewel,
}

/// All 25 supported [`SurfaceSlot`] variants in canonical order.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const ALL_SURFACE_SLOTS: [SurfaceSlot; 25] = [
    SurfaceSlot::BootsInt,
    SurfaceSlot::BootsDexInt,
    SurfaceSlot::GlovesInt,
    SurfaceSlot::GlovesStr,
    SurfaceSlot::GlovesStrDex,
    SurfaceSlot::GlovesStrInt,
    SurfaceSlot::GlovesDexInt,
    SurfaceSlot::HelmetInt,
    SurfaceSlot::Focus,
    SurfaceSlot::TowerShield,
    SurfaceSlot::CrestShield,
    SurfaceSlot::BodyArmourInt,
    SurfaceSlot::Amulet,
    SurfaceSlot::TwoHandSword,
    SurfaceSlot::Crossbow,
    SurfaceSlot::Sceptre,
    SurfaceSlot::Ring,
    SurfaceSlot::Belt,
    SurfaceSlot::Wand,
    SurfaceSlot::Quarterstaff,
    SurfaceSlot::Bow,
    SurfaceSlot::Quiver,
    SurfaceSlot::SapphireJewel,
    SurfaceSlot::RubyJewel,
    SurfaceSlot::EmeraldJewel,
];

/// Central per-slot calibration parameters for stratum bucketing, slope fitting, local kernel
/// evaluation, and empirical multi-feature valuation.
#[derive(Copy, Clone, Debug)]
pub(crate) struct SurfaceSlotSpec {
    /// Survivorship-bias-calibrated fair sell-through quantile.
    pub(crate) fair_quantile: f64,
    /// Unified primary-axis anchor (ES / AR / DPS / Spirit; `0.0` for non-anchored score slots).
    pub(crate) floor_anchor: f64,
    /// Left-tail OOD floor ratio (`proj_es < min_es_anchor * ood_floor_ratio` -> `None` when
    /// `floor_anchor >= 100.0`).
    pub(crate) ood_floor_ratio: f64,
    /// `(min_slope, max_slope, default_slope, min_d_es)` for empirical primary-axis slope fitting.
    pub(crate) es_slope_bounds: (f64, f64, f64, f64),
    /// Primary-axis kernel bandwidth (`es_bw` / `dps_bw` / `spirit_bw`).
    pub(crate) primary_bw: f64,
    /// Secondary-axis (`eff_res`) kernel bandwidth (`res_bw`).
    pub(crate) secondary_bw: f64,
    /// Weight multiplier on `d_res^2` in kernel distance.
    pub(crate) res_w_scale: f64,
    /// `(half_frac, half_min, wide_frac, wide_min)` defining local primary-axis search window:
    /// `half_band = (query_es * half_frac).max(half_min)`,
    /// `wide_band = (query_es * wide_frac).max(wide_min)`.
    pub(crate) band_ratios: (f64, f64, f64, f64),
    /// Whether this slot fits and applies an empirical `stratum_res_slope`.
    pub(crate) res_slope_enabled: bool,
    /// Whether this slot activates the data-driven empirical multi-feature model inside
    /// `eval_in_stratum_mf` (`Ring` and `Belt` use their own specialized contiguous multi-axis
    /// evaluators).
    pub(crate) uses_multi_feature: bool,
}

impl SurfaceSlot {
    /// Resolve a `(slot_key, slot_id)` pair into a typed [`SurfaceSlot`] with zero heap
    /// allocations. Checks exact / alias `slot_key` first (required to distinguish Gloves
    /// archetypes and Jewel colors sharing a `slot_id`), then falls back to `slot_id` when
    /// `slot_key` is empty or generic.
    #[inline]
    pub(crate) fn from_key(slot_key: &str, slot_id: u8) -> Option<Self> {
        let k = slot_key.trim();
        if !k.is_empty() {
            if k.eq_ignore_ascii_case("Boots (DEX/INT)") {
                return Some(Self::BootsDexInt);
            }
            if k.eq_ignore_ascii_case("Boots (INT)") || k.eq_ignore_ascii_case("Boots") {
                return Some(Self::BootsInt);
            }
            if k.eq_ignore_ascii_case("Gloves (STR/DEX)") {
                return Some(Self::GlovesStrDex);
            }
            if k.eq_ignore_ascii_case("Gloves (STR)") {
                return Some(Self::GlovesStr);
            }
            if k.eq_ignore_ascii_case("Gloves (STR/INT)") {
                return Some(Self::GlovesStrInt);
            }
            if k.eq_ignore_ascii_case("Gloves (DEX/INT)") {
                return Some(Self::GlovesDexInt);
            }
            if k.eq_ignore_ascii_case("Gloves (INT)") || k.eq_ignore_ascii_case("Gloves") {
                return Some(Self::GlovesInt);
            }
            if k.eq_ignore_ascii_case("Helmet (INT)") || k.eq_ignore_ascii_case("Helmet") {
                return Some(Self::HelmetInt);
            }
            if k.eq_ignore_ascii_case("Focus") {
                return Some(Self::Focus);
            }
            if k.eq_ignore_ascii_case("Tower Shield") || k.eq_ignore_ascii_case("tower_shield") {
                return Some(Self::TowerShield);
            }
            if k.eq_ignore_ascii_case("Crest Shield") || k.eq_ignore_ascii_case("crest_shield") {
                return Some(Self::CrestShield);
            }
            if k.eq_ignore_ascii_case("Body Armour (INT)")
                || k.eq_ignore_ascii_case("Body Armour")
                || k.eq_ignore_ascii_case("Body")
            {
                return Some(Self::BodyArmourInt);
            }
            if k.eq_ignore_ascii_case("Amulet") || k.eq_ignore_ascii_case("Amulets") {
                return Some(Self::Amulet);
            }
            if k.eq_ignore_ascii_case("Two-Hand Sword")
                || k.eq_ignore_ascii_case("two_hand_sword")
                || k.eq_ignore_ascii_case("2H Sword")
                || k.eq_ignore_ascii_case("Sword")
            {
                return Some(Self::TwoHandSword);
            }
            if k.eq_ignore_ascii_case("Crossbow") || k.eq_ignore_ascii_case("Crossbows") {
                return Some(Self::Crossbow);
            }
            if k.eq_ignore_ascii_case("Sceptre") || k.eq_ignore_ascii_case("Sceptres") {
                return Some(Self::Sceptre);
            }
            if k.eq_ignore_ascii_case("Ring") || k.eq_ignore_ascii_case("Rings") {
                return Some(Self::Ring);
            }
            if k.eq_ignore_ascii_case("Belt") || k.eq_ignore_ascii_case("Belts") {
                return Some(Self::Belt);
            }
            if k.eq_ignore_ascii_case("Wand") || k.eq_ignore_ascii_case("Wands") {
                return Some(Self::Wand);
            }
            if k.eq_ignore_ascii_case("Quarterstaff") || k.eq_ignore_ascii_case("Quarterstaves") {
                return Some(Self::Quarterstaff);
            }
            if k.eq_ignore_ascii_case("Bow") || k.eq_ignore_ascii_case("Bows") {
                return Some(Self::Bow);
            }
            if k.eq_ignore_ascii_case("Quiver") || k.eq_ignore_ascii_case("Quivers") {
                return Some(Self::Quiver);
            }
            if k.eq_ignore_ascii_case("Sapphire Jewel") || k.eq_ignore_ascii_case("Sapphire") {
                return Some(Self::SapphireJewel);
            }
            if k.eq_ignore_ascii_case("Ruby Jewel") || k.eq_ignore_ascii_case("Ruby") {
                return Some(Self::RubyJewel);
            }
            if k.eq_ignore_ascii_case("Emerald Jewel") || k.eq_ignore_ascii_case("Emerald") {
                return Some(Self::EmeraldJewel);
            }
        }
        match slot_id {
            SLOT_BOOTS => Some(Self::BootsInt),
            SLOT_GLOVES => Some(Self::GlovesInt),
            SLOT_HELMET => Some(Self::HelmetInt),
            SLOT_FOCUS => Some(Self::Focus),
            SLOT_SHIELD => Some(Self::TowerShield),
            SLOT_BODY => Some(Self::BodyArmourInt),
            SLOT_AMULET => Some(Self::Amulet),
            SLOT_TWO_HAND_SWORD => Some(Self::TwoHandSword),
            SLOT_CROSSBOW => Some(Self::Crossbow),
            SLOT_SCEPTRE => Some(Self::Sceptre),
            SLOT_RING => Some(Self::Ring),
            SLOT_BELT => Some(Self::Belt),
            SLOT_WAND => Some(Self::Wand),
            SLOT_QUARTERSTAFF => Some(Self::Quarterstaff),
            SLOT_BOW => Some(Self::Bow),
            SLOT_QUIVER => Some(Self::Quiver),
            SLOT_JEWEL => Some(Self::SapphireJewel),
            _ => None,
        }
    }

    /// Canonical `poe2-craft-solver` slot ID (`SLOT_*`). Exhaustive match — zero wildcards!
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn slot_id(self) -> u8 {
        match self {
            Self::BootsInt | Self::BootsDexInt => SLOT_BOOTS,
            Self::GlovesInt
            | Self::GlovesStr
            | Self::GlovesStrDex
            | Self::GlovesStrInt
            | Self::GlovesDexInt => SLOT_GLOVES,
            Self::HelmetInt => SLOT_HELMET,
            Self::Focus => SLOT_FOCUS,
            Self::TowerShield | Self::CrestShield => SLOT_SHIELD,
            Self::BodyArmourInt => SLOT_BODY,
            Self::Amulet => SLOT_AMULET,
            Self::TwoHandSword => SLOT_TWO_HAND_SWORD,
            Self::Crossbow => SLOT_CROSSBOW,
            Self::Sceptre => SLOT_SCEPTRE,
            Self::Ring => SLOT_RING,
            Self::Belt => SLOT_BELT,
            Self::Wand => SLOT_WAND,
            Self::Quarterstaff => SLOT_QUARTERSTAFF,
            Self::Bow => SLOT_BOW,
            Self::Quiver => SLOT_QUIVER,
            Self::SapphireJewel | Self::RubyJewel | Self::EmeraldJewel => SLOT_JEWEL,
        }
    }

    /// Canonical surface slot key string. Exhaustive match — zero wildcards!
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn canonical_key(self) -> &'static str {
        match self {
            Self::BootsInt => "Boots (INT)",
            Self::BootsDexInt => "Boots (DEX/INT)",
            Self::GlovesInt => "Gloves (INT)",
            Self::GlovesStr => "Gloves (STR)",
            Self::GlovesStrDex => "Gloves (STR/DEX)",
            Self::GlovesStrInt => "Gloves (STR/INT)",
            Self::GlovesDexInt => "Gloves (DEX/INT)",
            Self::HelmetInt => "Helmet (INT)",
            Self::Focus => "Focus",
            Self::TowerShield => "Tower Shield",
            Self::CrestShield => "Crest Shield",
            Self::BodyArmourInt => "Body Armour (INT)",
            Self::Amulet => "Amulet",
            Self::TwoHandSword => "Two-Hand Sword",
            Self::Crossbow => "Crossbow",
            Self::Sceptre => "Sceptre",
            Self::Ring => "Ring",
            Self::Belt => "Belt",
            Self::Wand => "Wand",
            Self::Quarterstaff => "Quarterstaff",
            Self::Bow => "Bow",
            Self::Quiver => "Quiver",
            Self::SapphireJewel => "Sapphire Jewel",
            Self::RubyJewel => "Ruby Jewel",
            Self::EmeraldJewel => "Emerald Jewel",
        }
    }

    #[inline]
    pub(crate) const fn is_str_gloves(self) -> bool {
        matches!(self, Self::GlovesStr | Self::GlovesStrDex)
    }

    #[inline]
    pub(crate) const fn is_hybrid_gloves(self) -> bool {
        matches!(self, Self::GlovesStrInt | Self::GlovesDexInt)
    }

    /// Exhaustive central specification table for all 21 supported [`SurfaceSlot`] profiles.
    /// ZERO `_ =>` wildcards: adding a new slot is a compile-time error until calibrated here.
    #[inline]
    pub(crate) const fn spec(self) -> SurfaceSlotSpec {
        match self {
            Self::BootsInt => SurfaceSlotSpec {
                fair_quantile: 0.38,
                floor_anchor: 155.0,
                ood_floor_ratio: 0.72,
                es_slope_bounds: (0.002, 0.015, 0.006, 20.0),
                primary_bw: 28.0,
                secondary_bw: 48.0,
                res_w_scale: 0.45,
                band_ratios: (0.14, 32.0, 0.25, 65.0),
                res_slope_enabled: false,
                uses_multi_feature: true,
            },
            Self::BootsDexInt => SurfaceSlotSpec {
                fair_quantile: 0.38,
                floor_anchor: 60.0,
                ood_floor_ratio: 0.72,
                es_slope_bounds: (0.002, 0.018, 0.007, 15.0),
                primary_bw: 22.0,
                secondary_bw: 45.0,
                res_w_scale: 0.45,
                band_ratios: (0.14, 22.0, 0.25, 48.0),
                res_slope_enabled: false,
                uses_multi_feature: true,
            },
            Self::GlovesInt => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 80.0,
                ood_floor_ratio: 0.72,
                es_slope_bounds: (0.002, 0.015, 0.006, 20.0),
                primary_bw: 34.0,
                secondary_bw: 44.0,
                res_w_scale: 0.50,
                band_ratios: (0.14, 32.0, 0.25, 65.0),
                res_slope_enabled: false,
                uses_multi_feature: true,
            },
            Self::GlovesStr | Self::GlovesStrDex => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 135.0,
                ood_floor_ratio: 0.72,
                es_slope_bounds: (0.002, 0.015, 0.006, 20.0),
                primary_bw: 65.0,
                secondary_bw: 34.0,
                res_w_scale: 1.05,
                band_ratios: (0.15, 55.0, 0.30, 110.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::GlovesStrInt | Self::GlovesDexInt => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 50.0,
                ood_floor_ratio: 0.72,
                es_slope_bounds: (0.002, 0.015, 0.006, 20.0),
                primary_bw: 22.0,
                secondary_bw: 44.0,
                res_w_scale: 0.50,
                band_ratios: (0.14, 24.0, 0.25, 50.0),
                res_slope_enabled: false,
                uses_multi_feature: true,
            },
            Self::HelmetInt => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 240.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.020, 0.006, 20.0),
                primary_bw: 26.0,
                secondary_bw: 28.0,
                res_w_scale: 0.95,
                band_ratios: (0.08, 32.0, 0.16, 65.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Focus => SurfaceSlotSpec {
                fair_quantile: 0.46,
                floor_anchor: 170.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.018, 0.006, 20.0),
                primary_bw: 22.0,
                secondary_bw: 18.0,
                res_w_scale: 1.45,
                band_ratios: (0.09, 26.0, 0.18, 52.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::TowerShield => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 400.0,
                ood_floor_ratio: 0.65,
                es_slope_bounds: (0.0004, 0.0040, 0.0014, 120.0),
                primary_bw: 140.0,
                secondary_bw: 38.0,
                res_w_scale: 0.95,
                band_ratios: (0.14, 140.0, 0.28, 280.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::CrestShield => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 350.0,
                ood_floor_ratio: 0.65,
                es_slope_bounds: (0.0005, 0.0045, 0.0016, 100.0),
                primary_bw: 120.0,
                secondary_bw: 38.0,
                res_w_scale: 0.95,
                band_ratios: (0.14, 120.0, 0.28, 240.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::BodyArmourInt => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 625.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.024, 0.006, 20.0),
                primary_bw: 32.0,
                secondary_bw: 32.0,
                res_w_scale: 0.90,
                band_ratios: (0.06, 50.0, 0.14, 120.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Amulet => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 0.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.008, 0.065, 0.028, 12.0),
                primary_bw: 10.0,
                secondary_bw: 34.0,
                res_w_scale: 0.75,
                band_ratios: (0.0, 14.0, 0.0, 28.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::TwoHandSword => SurfaceSlotSpec {
                fair_quantile: 0.38,
                floor_anchor: 450.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.018, 0.007, 40.0),
                primary_bw: 55.0,
                secondary_bw: 45.0,
                res_w_scale: 0.55,
                band_ratios: (0.10, 55.0, 0.22, 120.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Crossbow => SurfaceSlotSpec {
                fair_quantile: 0.38,
                floor_anchor: 350.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.020, 0.008, 40.0),
                primary_bw: 55.0,
                secondary_bw: 45.0,
                res_w_scale: 0.55,
                band_ratios: (0.10, 55.0, 0.22, 120.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Sceptre => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 100.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.008, 0.055, 0.022, 12.0),
                primary_bw: 12.0,
                secondary_bw: 26.0,
                res_w_scale: 0.85,
                band_ratios: (0.0, 14.0, 0.0, 26.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Ring => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 0.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.016, 0.006, 20.0),
                primary_bw: 36.0,
                secondary_bw: 42.0,
                res_w_scale: 0.75,
                band_ratios: (0.14, 32.0, 0.25, 65.0),
                res_slope_enabled: false,
                uses_multi_feature: false,
            },
            Self::Belt => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 0.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.016, 0.006, 20.0),
                primary_bw: 45.0,
                secondary_bw: 35.0,
                res_w_scale: 0.80,
                band_ratios: (0.14, 35.0, 0.28, 70.0),
                res_slope_enabled: false,
                uses_multi_feature: false,
            },
            Self::Wand => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 0.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.003, 0.022, 0.008, 18.0),
                primary_bw: 26.0,
                secondary_bw: 30.0,
                res_w_scale: 0.70,
                band_ratios: (0.14, 24.0, 0.28, 52.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Quarterstaff => SurfaceSlotSpec {
                fair_quantile: 0.38,
                floor_anchor: 400.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.018, 0.007, 40.0),
                primary_bw: 55.0,
                secondary_bw: 45.0,
                res_w_scale: 0.55,
                band_ratios: (0.10, 55.0, 0.22, 120.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Bow => SurfaceSlotSpec {
                fair_quantile: 0.38,
                floor_anchor: 350.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.020, 0.008, 40.0),
                primary_bw: 50.0,
                secondary_bw: 42.0,
                res_w_scale: 0.55,
                band_ratios: (0.10, 50.0, 0.22, 110.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::Quiver => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 0.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.003, 0.024, 0.009, 18.0),
                primary_bw: 22.0,
                secondary_bw: 24.0,
                res_w_scale: 0.85,
                band_ratios: (0.12, 20.0, 0.24, 45.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
            Self::SapphireJewel | Self::RubyJewel | Self::EmeraldJewel => SurfaceSlotSpec {
                fair_quantile: 0.42,
                floor_anchor: 0.0,
                ood_floor_ratio: 0.85,
                es_slope_bounds: (0.002, 0.018, 0.007, 15.0),
                primary_bw: 24.0,
                secondary_bw: 24.0,
                res_w_scale: 0.75,
                band_ratios: (0.14, 24.0, 0.28, 52.0),
                res_slope_enabled: true,
                uses_multi_feature: true,
            },
        }
    }

    /// Diagnostic nearest-neighbor `(primary_bw, res_bw, res_w)` for `matching_comps`.
    #[inline]
    pub(crate) const fn debug_comp_bw(self) -> (f64, f64, f64) {
        match self {
            Self::Focus => (26.0, 24.0, 0.90),
            Self::TowerShield => (140.0, 38.0, 0.85),
            Self::CrestShield => (120.0, 38.0, 0.85),
            Self::HelmetInt => (28.0, 30.0, 0.65),
            Self::BodyArmourInt => (32.0, 32.0, 0.65),
            Self::Amulet => (10.0, 34.0, 0.60),
            Self::Sceptre => (12.0, 26.0, 0.80),
            Self::TwoHandSword | Self::Crossbow | Self::Quarterstaff | Self::Bow => {
                (55.0, 45.0, 0.50)
            }
            Self::GlovesStr | Self::GlovesStrDex => (65.0, 34.0, 0.80),
            Self::GlovesStrInt | Self::GlovesDexInt | Self::BootsDexInt => (22.0, 40.0, 0.40),
            Self::GlovesInt | Self::BootsInt => (25.0, 45.0, 0.35),
            Self::Ring => (36.0, 42.0, 0.60),
            Self::Belt => (45.0, 35.0, 0.60),
            Self::Wand => (26.0, 30.0, 0.65),
            Self::Quiver => (22.0, 24.0, 0.75),
            Self::SapphireJewel | Self::RubyJewel | Self::EmeraldJewel => (24.0, 24.0, 0.65),
        }
    }
}
