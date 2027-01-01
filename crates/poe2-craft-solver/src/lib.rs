//! Standalone, zero-UI, zero-OS PoE2 1.0 item parser, `poe2db` modifier rules,
//! deterministic legal-moves engine, defence projection, and Well of Souls OCR helpers
//! (`poe2-craft-solver`).

#![forbid(unsafe_code)]
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

pub mod base_items;
pub mod draw;
pub mod estimates;
pub mod orbs;
pub mod parser;
pub mod poe2db;
pub mod solver;
pub mod state;
pub mod unveil;

pub use base_items::{
    BaseItemSpec, BaseItemsDb, TOP_TIER_BASE_RATIO, base_items_db, base_tier_ratio_for_meta,
    extract_canonical_base, extract_canonical_base_for_class, init_base_items_from_file,
    is_top_tier_base, is_top_tier_base_name, item_class_for_meta, lookup_base, strip_base_prefixes,
};
pub use draw::{Draw, DrawMod, DrawModRef, WELL_CHOICES, shares_group, with_rerolls};
pub use estimates::Estimate;
pub use parser::{
    ParsedItem, ParsedMod, RankedMove, VisualModSlot, VisualSlots, build_item_warnings,
    build_item_warnings_with_val, build_visual_plan, buyout_note_to_div, canonical_tablet_kind,
    compute_belt_flask_score, compute_mod_minion_score, extract_uses_remaining,
    format_buyout_compact, format_target_slot_1based, infer_plain_mod_side,
    is_mark_of_the_abyssal_lord, parse_buyout_note, parse_poe2_item, resolve_slot_key,
    scale_mod_text_by_quality_pct, slot_id_matches_target, state_from_parsed,
};
pub use poe2db::{
    BloodmarkMod, BreachMod, CORE_POE2DB_SLOTS, DbHealthIssue, DbHealthSeverity, DesecratedMod,
    EssenceMod, ModFamily, ModTier, Poe2Db, PooledTier, SlotModDb, extract_mod_rolled_value,
    normalize_mod_template, parse_tier_first_range,
};
pub use solver::{
    Action, ActionOutcome, CAT_TAG_ATTACK, CAT_TAG_ATTR, CAT_TAG_CASTER, CAT_TAG_CHAOS,
    CAT_TAG_COLD, CAT_TAG_DEFENCES, CAT_TAG_FIRE, CAT_TAG_LIFE, CAT_TAG_LIGHTNING, CAT_TAG_MANA,
    CAT_TAG_MINION, CAT_TAG_PHYS, CAT_TAG_SPEED, CATALYST_SPECS,
    EssenceEntry, IllegalMoveReason, LegalMoveInfo, LegalMovesReport, ModPools, PoolEntry,
    RawRankedLine, SlotCapabilities, SolverPrices, UnveilPickTarget, compute_legal_moves,
    normalize_price_key,
};
pub use state::{
    CAT_ARMOUR, CAT_JEWEL, CAT_JEWELLERY, CAT_QUIVER, CAT_TABLET, CAT_WEAPON, CraftState,
    FLG_ABYSSAL_MARK, FinishingCost, GREATER_IRON_RUNE_HORROR_PCT, GREATER_IRON_RUNE_PCT,
    ItemMeta, ModToken, N_BASE_FEATURES, PERFECT_IRON_RUNE_HORROR_PCT, PERFECT_IRON_RUNE_PCT,
    RARITY_MAGIC, RARITY_NORMAL, RARITY_RARE, RARITY_UNIQUE, SCEPTRE_TIER_META,
    SCEPTRE_TIER_OFFMETA, SCEPTRE_TIER_RATTLING, SLOT_TABLET, compute_finishing_cost,
    family_name_to_id, iron_rune_pct_per_socket, is_attack_weapon_slot, is_mod_flags_fracturable,
    is_tablet_slot_key, mod_dead_priority, mod_is_good_for_slot, normal_max_sockets,
    projected_defences, projected_es, quality_currency_for_slot, sceptre_base_tier_from_name,
    slot_category, slot_id_to_short, slot_key_to_id, slot_key_to_short, slot_max_ps,
    slot_short_to_id,
};
pub use unveil::{
    OcrTextLine, RevealModalKind, StrippedVeilInfo, detect_reveal_modal_kind, has_unrevealed_veil,
    normalize_ocr_mod_display, parse_well_of_souls_ocr, parse_well_of_souls_ocr_positioned,
    strip_veiled_placeholder, strip_veiled_placeholder_detailed,
};

/// Format a Divine threshold compactly (`1.0d`, `1.5d`, `0.25d`).
pub fn fmt_min_div_threshold(min_div: f64) -> String {
    if !min_div.is_finite() || min_div <= 0.0 {
        return "0.0d".to_string();
    }
    if ((min_div * 10.0) - (min_div * 10.0).round()).abs() < 1e-6 {
        format!("{min_div:.1}d")
    } else {
        format!("{min_div:.2}d")
    }
}

/// Format a signed net crafting EV in Divines (`+0.15d`, `+1.80d`, `+12.5d`).
pub fn fmt_craft_net_div(net_div: f64) -> String {
    if !net_div.is_finite() {
        return "+0.00d".to_string();
    }
    if net_div.abs() >= 10.0 {
        format!("{net_div:+.1}d")
    } else {
        format!("{net_div:+.2}d")
    }
}

#[cfg(test)]
#[path = "../tests/golden/mod.rs"]
mod golden;
#[cfg(test)]
mod golden_tests;
