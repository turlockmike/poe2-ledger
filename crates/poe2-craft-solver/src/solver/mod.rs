//! Universal 20-Slot / 54-Class PoE2 1.0 Legal Actions, Prices, and Capabilities.
//!
//! Module map:
//! - `mod.rs`: Action kind constants (`ACT_*`), `Action`, legality wrappers, and `pub use` re-exports.
//! - [`prices`]: `SolverPrices` live currency map and canonical price key normalization.
//! - [`capabilities`]: `SlotCapabilities`, `ModPools`, and catalyst/essence tables.
//! - [`report`]: Output report structs, action labels, and `compute_legal_moves`.

mod capabilities;
mod prices;
mod report;

pub use capabilities::{
    CAT_TAG_ATTACK, CAT_TAG_ATTR, CAT_TAG_CASTER, CAT_TAG_CHAOS, CAT_TAG_COLD, CAT_TAG_DEFENCES,
    CAT_TAG_FIRE, CAT_TAG_LIFE, CAT_TAG_LIGHTNING, CAT_TAG_MANA, CAT_TAG_MINION, CAT_TAG_PHYS,
    CAT_TAG_SPEED, CATALYST_SPECS, CycleEssenceEntry, EssenceEntry,
    ModPools, PoolEntry, SlotCapabilities,
};
pub use prices::{SolverPrices, normalize_price_key};
pub use report::{
    ActionOutcome, IllegalMoveReason, LegalMoveInfo, LegalMovesReport, RawRankedLine,
    UnveilPickTarget, action_label, action_label_with_pools, compute_legal_moves,
    concise_action_label, concise_action_label_with_prices, describe_mod_token,
    describe_mod_token_for_meta,
};

use crate::state::*;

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
