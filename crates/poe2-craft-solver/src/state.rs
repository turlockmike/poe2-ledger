//! Universal 20-slot u64-packed `ModToken`, Copy `CraftState`, `ItemMeta`, and defence projection.

use serde::{Deserialize, Serialize};

/// Number of canonical base feature slots stored on [`ItemMeta::extra_bonus`].
pub const N_BASE_FEATURES: usize = 31;

// Canonical family IDs (0..44 semantic + 45..63 distinct original dead-prefix IDs)
pub const FAM_MS: u8 = 0; // MovementVelocity
pub const FAM_FLAT_ES: u8 = 1; // BaseLocalDefences (ES)
pub const FAM_PCT_ES: u8 = 2; // DefencesPercent (ES)
pub const FAM_HYB_STUN: u8 = 3; // DefencesPercentAndStunThreshold
pub const FAM_HYB_LIFE: u8 = 4; // BaseLocalDefencesAndLife
pub const FAM_HYB_MANA: u8 = 5; // BaseLocalDefencesAndMana
pub const FAM_MINION: u8 = 6; // MinionSkills
pub const FAM_DEAD_P: u8 = 7; // Dead_P
pub const FAM_HORROR: u8 = 8; // Horror (60% Augment Effect)
pub const FAM_ELDRA_S: u8 = 9; // Eldra_S / Rithva / Komaki premium Bloodmark
pub const FAM_ELDRA_DECOMP: u8 = 10; // Eldra_Decomp
pub const FAM_DESEC_CB: u8 = 11; // Desec_CB / Spirit ResEff / T1 Lord Desecrated
pub const FAM_DESEC_RES_T1: u8 = 12; // Desec_Res_T1
pub const FAM_DESEC_S: u8 = 13; // Desec_S (val > 0: Dual Ele+Chaos Res; val == 0: non-Chaos Mid Desec)
pub const FAM_GOOD_RES_T1: u8 = 14; // Good_Res_T1
pub const FAM_GOOD_RES: u8 = 15; // Good_Res
pub const FAM_GOOD_INT: u8 = 16; // Good_Int / AllAttr
pub const FAM_DEAD_S: u8 = 17; // Dead_S
pub const FAM_DESEC_VEIL: u8 = 18; // Desec_Veil (Suffix)
pub const FAM_DESEC_VEIL_P: u8 = 19; // Desec_Veil_P (Prefix)
pub const FAM_ELDRA_VEIL: u8 = 20; // Eldra/Rithva/Komaki Bloodmark Veil
pub const FAM_HIDE35_VEIL: u8 = 21; // i35+ Forgemark Veil (Hide/Auric/Sanguine)
pub const FAM_HIDE50_VEIL: u8 = 22; // i50+ Forgemark Veil (Undying/Eternal/Sovereign)
pub const FAM_CHAOS_CONT: u8 = 23; // ChaosLoopCont
// Universal multi-slot semantic families (24..44)
pub const FAM_FLAT_EV: u8 = 24;
pub const FAM_PCT_EV: u8 = 25;
pub const FAM_FLAT_AR: u8 = 26;
pub const FAM_PCT_AR: u8 = 27;
pub const FAM_GOOD_LIFE: u8 = 28;
pub const FAM_GOOD_MANA: u8 = 29;
pub const FAM_GOOD_SPIRIT: u8 = 30;
pub const FAM_CHARM_SLOTS: u8 = 31;
pub const FAM_SPELL_LVL: u8 = 32;
pub const FAM_PROJ_LVL: u8 = 33;
pub const FAM_MELEE_LVL: u8 = 34;
pub const FAM_SPELL_DMG: u8 = 35;
pub const FAM_PHYS_PCT: u8 = 36;
pub const FAM_FLAT_ATK: u8 = 37;
pub const FAM_BOW_PROJ_DMG: u8 = 38;
pub const FAM_ATK_SPEED: u8 = 39;
pub const FAM_CAST_SPEED: u8 = 40;
pub const FAM_CRIT_CHANCE: u8 = 41;
pub const FAM_CRIT_MULTI: u8 = 42;
pub const FAM_GOOD_CHAOS_RES: u8 = 43;
pub const FAM_GOOD_RARITY: u8 = 44;
pub const FAM_FLAT_ELE: u8 = 45;
pub const FAM_PCT_AR_ES: u8 = 46;
pub const FAM_PCT_EV_ES: u8 = 47;
pub const FAM_PCT_AR_EV: u8 = 48;
pub const FAM_PCT_AR_EV_ES: u8 = 49;
pub const FAM_ES_RECHARGE: u8 = 50;
pub const FAM_HIDE1_VEIL: u8 = 51; // i1+ Forgemark Veil (Scarlet/Vermilion/Crimson/Bloodstone)
pub const FAM_DESEC_VEIL_ANC_S: u8 = 52; // Ancient Desecration Suffix Veil (min_ilvl 40)
pub const FAM_DESEC_VEIL_ANC_P: u8 = 53; // Ancient Desecration Prefix Veil (min_ilvl 40)
pub const FAM_SEVIRA_VEIL: u8 = 54; // Bloodvial of Sevira Veil (Amulet/Belt)
pub const FAM_LORD_ULAMAN_VEIL: u8 = 55; // Omen of the Sovereign (Ulaman) Desecration Veil
pub const FAM_LORD_AMANAMU_VEIL: u8 = 56; // Omen of the Liege (Amanamu) Desecration Veil
pub const FAM_LORD_KURGAL_VEIL: u8 = 57; // Omen of the Blackblooded (Kurgal) Desecration Veil
pub const FAM_HYB_ES_FLAT: u8 = 58; // BaseLocalDefencesAndDefencePercent (+Flat ES & +% increased ES on Body Armour)
pub const FAM_ALL_RES: u8 = 59; // +X% to all Elemental Resistances (distinct from single Ele Res; ineligible for Void Flux)
pub const FAM_CRAFTED_CHASE: u8 = 60; // Non-Horror chase crafted mods (Minions' Strikes have Melee Splash, +20% max Quality, Staff +1 crafted)

pub const FLG_FRAC: u8 = 1 << 0;
pub const FLG_CRAFTED: u8 = 1 << 1;
pub const FLG_DESEC: u8 = 1 << 2;
pub const FLG_VEILED: u8 = 1 << 3;
pub const FLG_FM_VEILED: u8 = 1 << 4;
/// `Mark of the Abyssal Lord` (`Essence of the Abyss`): stamps `{ Crafted }` and CANNOT be
/// fractured by `Fracturing Orb` in PoE2 1.0 (packed in bit 33 of `u64` to preserve bits `0..=32`).
pub const FLG_ABYSSAL_MARK: u8 = 1 << 5;

/// Minion modifier sub-kinds stored parallel to `ItemMeta::root_mod_minion_scores`.
pub const MINION_KIND_NONE: u8 = 0;
pub const MINION_KIND_CRIT_CHANCE: u8 = 1;
pub const MINION_KIND_CRIT_DAMAGE: u8 = 2;
pub const MINION_KIND_DMG: u8 = 3;
pub const MINION_KIND_SPEED: u8 = 4;
pub const MINION_KIND_LIFE: u8 = 5;
pub const MINION_KIND_ALL_RES: u8 = 6;
pub const MINION_KIND_OTHER: u8 = 7;

// Canonical item rarity IDs
pub const RARITY_NORMAL: u8 = 0;
pub const RARITY_MAGIC: u8 = 1;
pub const RARITY_RARE: u8 = 2;
pub const RARITY_UNIQUE: u8 = 3;

const fn default_rarity_rare() -> u8 {
    RARITY_RARE
}

// Canonical 20 GBDT slot IDs matching eval_model.SLOT_SHORT_TO_ID
pub const SLOT_BOOTS: u8 = 0;
pub const SLOT_GLOVES: u8 = 1;
pub const SLOT_HELMET: u8 = 2;
pub const SLOT_FOCUS: u8 = 3;
pub const SLOT_BODY: u8 = 4;
pub const SLOT_RING: u8 = 5;
pub const SLOT_BELT: u8 = 6;
pub const SLOT_AMULET: u8 = 7;
pub const SLOT_QUIVER: u8 = 8;
pub const SLOT_WAND: u8 = 9;
pub const SLOT_SCEPTRE: u8 = 10;
pub const SLOT_STAFF: u8 = 11;
pub const SLOT_BOW: u8 = 12;
pub const SLOT_CROSSBOW: u8 = 13;
pub const SLOT_SWORD: u8 = 14;
pub const SLOT_SPEAR: u8 = 15;
pub const SLOT_QUARTERSTAFF: u8 = 16;
pub const SLOT_MACE: u8 = 17;
pub const SLOT_SHIELD: u8 = 18;
pub const SLOT_JEWEL: u8 = 19;
pub const SLOT_TABLET: u8 = 20;

/// Sceptre implicit-skill base tier (PoE2 1.0):
/// - `2`: `Rattling Sceptre` (`Skeletal Warrior` implicit — BiS top tier)
/// - `1`: `Omen` / `Stoic` / `Clasped` Sceptre (meta aura implicits)
/// - `0`: Off-meta Sceptre bases (`Shrine`, `Wrath`, `Chronal`, etc.)
pub const SCEPTRE_TIER_OFFMETA: u8 = 0;
pub const SCEPTRE_TIER_META: u8 = 1;
pub const SCEPTRE_TIER_RATTLING: u8 = 2;

/// Classify a Sceptre base-type name (stripping `"Exceptional "` / `"Superior "` prefixes)
/// into its PoE2 1.0 implicit-skill market tier (`2` = Rattling, `1` = Omen/Stoic/Clasped, `0` = Off-Meta).
#[inline]
pub fn sceptre_base_tier_from_name(base_type: &str) -> u8 {
    let clean = crate::base_items::strip_base_prefixes(base_type);
    let low = clean.trim().to_ascii_lowercase();
    if low.contains("rattling") {
        SCEPTRE_TIER_RATTLING
    } else if low.contains("omen") || low.contains("stoic") || low.contains("clasped") {
        SCEPTRE_TIER_META
    } else {
        SCEPTRE_TIER_OFFMETA
    }
}

// Slot categories controlling legal PoE2 1.0 Forgemarks / Bloodvials / Desecration / Mod Caps
pub const CAT_ARMOUR: u8 = 0;
pub const CAT_JEWELLERY: u8 = 1;
pub const CAT_WEAPON: u8 = 2;
pub const CAT_QUIVER: u8 = 3;
pub const CAT_JEWEL: u8 = 4;
pub const CAT_TABLET: u8 = 5;

#[inline]
pub const fn slot_category(slot_id: u8) -> u8 {
    match slot_id {
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_FOCUS | SLOT_BODY | SLOT_SHIELD => CAT_ARMOUR,
        SLOT_RING | SLOT_BELT | SLOT_AMULET => CAT_JEWELLERY,
        SLOT_QUIVER => CAT_QUIVER,
        SLOT_JEWEL => CAT_JEWEL,
        SLOT_TABLET => CAT_TABLET,
        _ => CAT_WEAPON,
    }
}

#[inline]
pub const fn slot_max_ps(slot_id: u8) -> (u8, u8) {
    if matches!(slot_id, SLOT_JEWEL | SLOT_TABLET) {
        (2, 2)
    } else {
        (3, 3)
    }
}

/// True iff `slot_key` is one of the 8 PoE2 1.0 Precursor / Atlas Tablet slot keys.
#[inline]
pub fn is_tablet_slot_key(slot_key: &str) -> bool {
    let low = slot_key.trim().to_ascii_lowercase();
    low.ends_with(" tablet") || low == "tablet" || low == "tablets"
}

#[inline]
pub const fn is_attack_weapon_slot(slot_id: u8) -> bool {
    matches!(
        slot_id,
        SLOT_BOW | SLOT_CROSSBOW | SLOT_SWORD | SLOT_SPEAR | SLOT_QUARTERSTAFF | SLOT_MACE
    )
}

/// PoE2 1.0 normal maximum rune sockets craftable with `Artificer's Orb`:
/// - `2` on Body Armour & 2-Handed Weapons (`Bow`, `Crossbow`, `Quarterstaff`, `Staff`,
///   `Talisman`, `Two-Hand Sword`, `Two-Hand Mace`, `Two-Hand Axe`)
/// - `1` on Helmets, Gloves, Boots, Focus, Shields (`Tower Shield`, `Crest Shield`, `Targe`,
///   `Buckler`), and 1-Handed Weapons (`Wand`, `Sceptre`, `One-Hand Sword/Mace/Axe`, `Spear`,
///   `Dagger`, `Claw`, `Flail`, `Trap`)
/// - `0` on Jewellery (`Ring`, `Amulet`, `Belt`), `Quiver`, and `Jewel`
///
/// Only sockets strictly above this count (`3S` Body Armour / 2H Weapon, `2S` Helmet / Gloves /
/// Boots / Focus / Shield / 1H Weapon) are exceptional (`+1` socket) bases.
pub fn normal_max_sockets(slot_key: &str) -> u8 {
    let low = slot_key.trim().to_ascii_lowercase();
    if low.starts_with("body armour")
        || low == "body"
        || matches!(
            low.as_str(),
            "bow"
                | "crossbow"
                | "quarterstaff"
                | "staff"
                | "talisman"
                | "two-hand sword"
                | "two-hand mace"
                | "two-hand axe"
        )
    {
        2
    } else if low.starts_with("helmet")
        || low.starts_with("gloves")
        || low.starts_with("boots")
        || low == "focus"
        || low.contains("shield")
        || low == "buckler"
        || low == "targe"
        || matches!(
            low.as_str(),
            "wand"
                | "sceptre"
                | "one-hand sword"
                | "one-hand mace"
                | "one-hand axe"
                | "spear"
                | "dagger"
                | "claw"
                | "flail"
                | "trap"
                | "traps"
        )
    {
        1
    } else {
        0
    }
}

/// Map any of the 54 `poe2db_1_0.json` slot keys to one of the 20 canonical short slot names.
pub fn slot_key_to_short(slot_key: &str) -> &'static str {
    match slot_key {
        "Boots (INT)" | "Boots (DEX)" | "Boots (STR)" | "Boots (DEX/INT)" | "Boots (STR/INT)"
        | "Boots (STR/DEX)" => "boots",
        "Gloves (INT)" | "Gloves (DEX)" | "Gloves (STR)" | "Gloves (DEX/INT)"
        | "Gloves (STR/INT)" | "Gloves (STR/DEX)" => "gloves",
        "Helmet (INT)" | "Helmet (DEX)" | "Helmet (STR)" | "Helmet (DEX/INT)"
        | "Helmet (STR/INT)" | "Helmet (STR/DEX)" => "helmet",
        "Body Armour (INT)" | "Body Armour (DEX)" | "Body Armour (STR)"
        | "Body Armour (DEX/INT)" | "Body Armour (STR/INT)" | "Body Armour (STR/DEX)"
        | "Body Armour (STR/DEX/INT)" => "body",
        "Focus" => "focus",
        "Tower Shield" | "Targe" | "Crest Shield" | "Buckler" => "shield",
        "Belt" => "belt",
        "Ring" => "ring",
        "Amulet" => "amulet",
        "Quiver" => "quiver",
        "Wand" => "wand",
        "Sceptre" => "sceptre",
        "Staff" => "staff",
        "Bow" => "bow",
        "Crossbow" => "crossbow",
        "One-Hand Sword" | "Two-Hand Sword" | "One-Hand Axe" | "Two-Hand Axe" | "Dagger"
        | "Claw" => "sword",
        "Trap" | "Traps" => "wand",
        "Spear" => "spear",
        "Quarterstaff" | "Talisman" => "quarterstaff",
        "One-Hand Mace" | "Two-Hand Mace" | "Flail" => "mace",
        "Sapphire Jewel" | "Ruby Jewel" | "Emerald Jewel" | "Time-Lost Sapphire"
        | "Time-Lost Ruby" | "Time-Lost Emerald" | "Time-Lost Diamond" => "jewel",
        "Abyss Tablet"
        | "Breach Tablet"
        | "Delirium Tablet"
        | "Expedition Tablet"
        | "Irradiated Tablet"
        | "Overseer Tablet"
        | "Ritual Tablet"
        | "Temple Tablet" => "tablet",
        other => {
            let low = other.to_ascii_lowercase();
            if low.contains("boot") {
                "boots"
            } else if low.contains("glove") {
                "gloves"
            } else if low.contains("helm") || low.contains("tiara") {
                "helmet"
            } else if low.contains("body") {
                "body"
            } else if low.contains("focus") || low.contains("foci") {
                "focus"
            } else if low.contains("shield") || low.contains("buckler") || low.contains("targe") {
                "shield"
            } else if low.contains("belt") {
                "belt"
            } else if low.contains("ring") {
                "ring"
            } else if low.contains("amulet") {
                "amulet"
            } else if low.contains("quiver") {
                "quiver"
            } else if low.contains("crossbow") {
                "crossbow"
            } else if low.contains("bow") {
                "bow"
            } else if low.contains("quarterstaff") || low.contains("talisman") {
                "quarterstaff"
            } else if low.contains("staff") || low.contains("staves") {
                "staff"
            } else if low.contains("sceptre") {
                "sceptre"
            } else if low.contains("wand") || low.contains("trap") {
                "wand"
            } else if low.contains("spear") {
                "spear"
            } else if low.contains("mace") || low.contains("flail") {
                "mace"
            } else if low.contains("sword")
                || low.contains("axe")
                || low.contains("dagger")
                || low.contains("claw")
            {
                "sword"
            } else if low.contains("jewel") || low.contains("time-lost") {
                "jewel"
            } else if low.contains("tablet") {
                "tablet"
            } else {
                "boots"
            }
        }
    }
}

pub fn slot_short_to_id(short: &str) -> u8 {
    match short {
        "boots" => SLOT_BOOTS,
        "gloves" => SLOT_GLOVES,
        "helmet" => SLOT_HELMET,
        "focus" => SLOT_FOCUS,
        "body" => SLOT_BODY,
        "ring" => SLOT_RING,
        "belt" => SLOT_BELT,
        "amulet" => SLOT_AMULET,
        "quiver" => SLOT_QUIVER,
        "wand" => SLOT_WAND,
        "sceptre" => SLOT_SCEPTRE,
        "staff" => SLOT_STAFF,
        "bow" => SLOT_BOW,
        "crossbow" => SLOT_CROSSBOW,
        "sword" => SLOT_SWORD,
        "spear" => SLOT_SPEAR,
        "quarterstaff" => SLOT_QUARTERSTAFF,
        "mace" => SLOT_MACE,
        "shield" => SLOT_SHIELD,
        "jewel" => SLOT_JEWEL,
        "tablet" => SLOT_TABLET,
        _ => SLOT_BOOTS,
    }
}

pub fn slot_key_to_id(slot_key: &str) -> u8 {
    slot_short_to_id(slot_key_to_short(slot_key))
}

pub fn slot_id_to_short(slot_id: u8) -> &'static str {
    match slot_id {
        SLOT_BOOTS => "boots",
        SLOT_GLOVES => "gloves",
        SLOT_HELMET => "helmet",
        SLOT_FOCUS => "focus",
        SLOT_BODY => "body",
        SLOT_RING => "ring",
        SLOT_BELT => "belt",
        SLOT_AMULET => "amulet",
        SLOT_QUIVER => "quiver",
        SLOT_WAND => "wand",
        SLOT_SCEPTRE => "sceptre",
        SLOT_STAFF => "staff",
        SLOT_BOW => "bow",
        SLOT_CROSSBOW => "crossbow",
        SLOT_SWORD => "sword",
        SLOT_SPEAR => "spear",
        SLOT_QUARTERSTAFF => "quarterstaff",
        SLOT_MACE => "mace",
        SLOT_SHIELD => "shield",
        SLOT_JEWEL => "jewel",
        SLOT_TABLET => "tablet",
        _ => "boots",
    }
}

/// Canonical 62 PoE2 1.0 `poe2db_1_0.json` slot keys (54 equipment/jewel + 8 Atlas Tablets;
/// 1-based index stored in `ItemMeta::slot_key_idx`).
pub const CANONICAL_SLOT_KEYS: &[&str] = &[
    "Abyss Tablet",
    "Amulet",
    "Belt",
    "Body Armour (DEX)",
    "Body Armour (DEX/INT)",
    "Body Armour (INT)",
    "Body Armour (STR)",
    "Body Armour (STR/DEX)",
    "Body Armour (STR/DEX/INT)",
    "Body Armour (STR/INT)",
    "Boots (DEX)",
    "Boots (DEX/INT)",
    "Boots (INT)",
    "Boots (STR)",
    "Boots (STR/DEX)",
    "Boots (STR/INT)",
    "Bow",
    "Breach Tablet",
    "Buckler",
    "Claw",
    "Crest Shield",
    "Crossbow",
    "Dagger",
    "Delirium Tablet",
    "Emerald Jewel",
    "Expedition Tablet",
    "Flail",
    "Focus",
    "Gloves (DEX)",
    "Gloves (DEX/INT)",
    "Gloves (INT)",
    "Gloves (STR)",
    "Gloves (STR/DEX)",
    "Gloves (STR/INT)",
    "Helmet (DEX)",
    "Helmet (DEX/INT)",
    "Helmet (INT)",
    "Helmet (STR)",
    "Helmet (STR/DEX)",
    "Helmet (STR/INT)",
    "Irradiated Tablet",
    "One-Hand Axe",
    "One-Hand Mace",
    "One-Hand Sword",
    "Overseer Tablet",
    "Quarterstaff",
    "Quiver",
    "Ring",
    "Ritual Tablet",
    "Ruby Jewel",
    "Sapphire Jewel",
    "Sceptre",
    "Spear",
    "Staff",
    "Talisman",
    "Targe",
    "Temple Tablet",
    "Tower Shield",
    "Trap",
    "Two-Hand Axe",
    "Two-Hand Mace",
    "Two-Hand Sword",
    "Wand",
];

/// Map a canonical `poe2db_1_0.json` slot key to a 1-based index in [`CANONICAL_SLOT_KEYS`] (`0` if unknown).
pub fn slot_key_to_canonical_idx(slot_key: &str) -> u8 {
    CANONICAL_SLOT_KEYS
        .iter()
        .position(|&k| k.eq_ignore_ascii_case(slot_key.trim()))
        .map_or(0, |i| (i + 1) as u8)
}

/// Map a 1-based [`CANONICAL_SLOT_KEYS`] index back to its canonical `&'static str`.
#[inline]
pub fn canonical_idx_to_slot_key(idx: u8) -> Option<&'static str> {
    if idx == 0 {
        None
    } else {
        CANONICAL_SLOT_KEYS.get((idx - 1) as usize).copied()
    }
}

/// Canonical string family name -> u8 ID (matching `rust_bridge.py::FAM_TO_ID`).
pub fn family_name_to_id(family: &str) -> Option<u8> {
    Some(match family {
        "MovementVelocity" => FAM_MS,
        "BaseLocalDefences" => FAM_FLAT_ES,
        "DefencesPercent" => FAM_PCT_ES,
        "DefencesPercentAndStunThreshold" => FAM_HYB_STUN,
        "BaseLocalDefencesAndLife" => FAM_HYB_LIFE,
        "BaseLocalDefencesAndMana" => FAM_HYB_MANA,
        "BaseLocalDefencesAndDefencePercent" => FAM_HYB_ES_FLAT,
        "MinionSkills" => FAM_MINION,
        "Dead_P" => FAM_DEAD_P,
        "Horror" | "EssenceOfHorror" => FAM_HORROR,
        "Eldra_S" => FAM_ELDRA_S,
        "Eldra_Decomp" => FAM_ELDRA_DECOMP,
        "Desec_CB" => FAM_DESEC_CB,
        "Desec_Res_T1" => FAM_DESEC_RES_T1,
        "Desec_S" => FAM_DESEC_S,
        "Good_Res_T1" => FAM_GOOD_RES_T1,
        "Good_Res" => FAM_GOOD_RES,
        "Good_Int" => FAM_GOOD_INT,
        "Dead_S" => FAM_DEAD_S,
        "Desec_Veil" => FAM_DESEC_VEIL,
        "Desec_Veil_P" => FAM_DESEC_VEIL_P,
        "Desec_Veil_Anc_S" => FAM_DESEC_VEIL_ANC_S,
        "Desec_Veil_Anc_P" => FAM_DESEC_VEIL_ANC_P,
        "Lord_Ulaman_Veil" => FAM_LORD_ULAMAN_VEIL,
        "Lord_Amanamu_Veil" => FAM_LORD_AMANAMU_VEIL,
        "Lord_Kurgal_Veil" => FAM_LORD_KURGAL_VEIL,
        "Eldra_Veil" => FAM_ELDRA_VEIL,
        "Sevira_Veil" => FAM_SEVIRA_VEIL,
        "Hide1_Veil" => FAM_HIDE1_VEIL,
        "Hide35_Veil" => FAM_HIDE35_VEIL,
        "Hide50_Veil" => FAM_HIDE50_VEIL,
        "ChaosLoopCont" => FAM_CHAOS_CONT,
        "AllEleRes" => FAM_ALL_RES,
        "FlatEV" => FAM_FLAT_EV,
        "PctEV" => FAM_PCT_EV,
        "FlatAR" => FAM_FLAT_AR,
        "PctAR" => FAM_PCT_AR,
        "Good_Life" => FAM_GOOD_LIFE,
        "Good_Mana" => FAM_GOOD_MANA,
        "Good_Spirit" => FAM_GOOD_SPIRIT,
        "CharmSlots" => FAM_CHARM_SLOTS,
        "SpellSkills" => FAM_SPELL_LVL,
        "ProjSkills" => FAM_PROJ_LVL,
        "MeleeSkills" => FAM_MELEE_LVL,
        "SpellDmg" => FAM_SPELL_DMG,
        "PhysPct" => FAM_PHYS_PCT,
        "FlatAtkDmg" => FAM_FLAT_ATK,
        "FlatEleDmg" => FAM_FLAT_ELE,
        "BowProjDmg" => FAM_BOW_PROJ_DMG,
        "AttackSpeed" => FAM_ATK_SPEED,
        "CastSpeed" => FAM_CAST_SPEED,
        "CritChance" => FAM_CRIT_CHANCE,
        "CritMulti" => FAM_CRIT_MULTI,
        "Good_ChaosRes" => FAM_GOOD_CHAOS_RES,
        "Good_Rarity" => FAM_GOOD_RARITY,
        "PctARES" => FAM_PCT_AR_ES,
        "PctEVES" => FAM_PCT_EV_ES,
        "PctAREV" => FAM_PCT_AR_EV,
        "PctAREVES" => FAM_PCT_AR_EV_ES,
        "ESRecharge" => FAM_ES_RECHARGE,
        "CraftedChase" => FAM_CRAFTED_CHASE,
        _ => return None,
    })
}

#[inline]
pub const fn pack_mod(side: u8, fam: u8, tier: u8, ilvl: u8, val: u16, flags: u8) -> u64 {
    (((flags as u64 >> 5) & 1) << 33)
        | ((side as u64 & 1) << 32)
        | ((fam as u64 & 0x3F) << 26)
        | ((tier as u64 & 0x0F) << 22)
        | ((ilvl as u64 & 0x7F) << 15)
        | ((val as u64 & 0x3FF) << 5)
        | (flags as u64 & 0x1F)
}

#[inline]
pub const fn mod_side(m: u64) -> u8 {
    ((m >> 32) & 1) as u8
}
#[inline]
pub const fn mod_fam(m: u64) -> u8 {
    ((m >> 26) & 0x3F) as u8
}
#[inline]
pub const fn mod_tier(m: u64) -> u8 {
    ((m >> 22) & 0x0F) as u8
}
#[inline]
pub const fn mod_ilvl(m: u64) -> u8 {
    ((m >> 15) & 0x7F) as u8
}
#[inline]
pub const fn mod_val(m: u64) -> u16 {
    ((m >> 5) & 0x3FF) as u16
}
#[inline]
pub const fn mod_flags(m: u64) -> u8 {
    ((m & 0x1F) as u8) | ((((m >> 33) & 1) as u8) << 5)
}

/// True when a modifier token's flags allow `Fracturing Orb` to count and fracture it
/// (excludes Fractured, Desecrated, Veiled, Forgemark/Bloodmark veiled, and `Mark of the Abyssal Lord`).
#[inline]
pub const fn is_mod_flags_fracturable(flags: u8) -> bool {
    (flags & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED | FLG_ABYSSAL_MARK)) == 0
}

#[inline]
pub const fn hybrid_es_flat_from_pct(pct: u16) -> i32 {
    if pct == 0 {
        0
    } else {
        // Exact PoE2 1.0 Body Armour (INT) BaseLocalDefencesAndDefencePercent midpoint mapping:
        // T1 41%->+28, T2 36%->+24, T3 30%->+20, T4 24%->+16, T5 17%->+11, T6 10%->+7
        (((pct as u32) * 67 + 50) / 100) as i32
    }
}

#[inline]
pub const fn mod_is_es_prefix(m: u64) -> bool {
    if mod_side(m) != 0 {
        return false;
    }
    let f = mod_fam(m);
    (f >= FAM_FLAT_ES && f <= FAM_HYB_MANA) || f == FAM_HYB_ES_FLAT
}

#[inline]
const fn is_pct_def_fam(f: u8) -> bool {
    matches!(
        f,
        FAM_PCT_ES
            | FAM_PCT_EV
            | FAM_PCT_AR
            | FAM_PCT_AR_ES
            | FAM_PCT_EV_ES
            | FAM_PCT_AR_EV
            | FAM_PCT_AR_EV_ES
    )
}

/// True if two semantic modifier families belong to the same mutually-exclusive `poe2db` mod group
/// (e.g. `DefencesPercent`: `%ES` / `%EV` / `%AR` / `%AR+EV+ES` from `Essence of Enhancement`).
#[inline]
pub const fn mod_fams_collide(a: u8, b: u8) -> bool {
    a == b || (is_pct_def_fam(a) && is_pct_def_fam(b))
}

#[inline]
pub const fn mod_is_good(m: u64) -> bool {
    let f = mod_fam(m);
    let t = mod_tier(m);
    if mod_side(m) == 0 {
        if f == FAM_HORROR || f == FAM_CRAFTED_CHASE || f == FAM_ELDRA_S || f == FAM_DESEC_CB {
            return true;
        }
        if f == FAM_MS && ((t > 0 && t <= 3) || mod_val(m) >= 25) {
            return true;
        }
        if ((f >= FAM_FLAT_ES && f <= FAM_HYB_MANA) || f == FAM_HYB_ES_FLAT) && (t > 0 && t <= 4) {
            return true;
        }
        if f == FAM_MINION || f == FAM_SPELL_LVL || f == FAM_PROJ_LVL || f == FAM_MELEE_LVL {
            return t > 0 && t <= 3;
        }
        if f >= FAM_FLAT_EV && f <= FAM_PCT_AR_EV_ES {
            return t > 0 && t <= 4;
        }
        return false;
    }
    if f == FAM_MINION {
        return t > 0 && t <= 3;
    }
    if f == FAM_ALL_RES {
        return (t > 0 && t <= 4) || mod_val(m) >= 36;
    }
    if f >= FAM_HORROR && f <= FAM_GOOD_INT {
        return true;
    }
    if f >= FAM_GOOD_LIFE && f <= FAM_GOOD_RARITY {
        return t > 0 && t <= 4;
    }
    if f == FAM_ES_RECHARGE {
        return (t > 0 && t <= 3) || mod_val(m) >= 18;
    }
    if f == FAM_CRAFTED_CHASE {
        return true;
    }
    false
}

/// High-value chase modifier families that should never be treated as "weak" Forgemark targets
/// even when their numeric tier is `>= 4`.
#[inline]
pub const fn is_chase_family(fam: u8) -> bool {
    matches!(
        fam,
        FAM_HORROR
            | FAM_CRAFTED_CHASE
            | FAM_MINION
            | FAM_MS
            | FAM_SPELL_LVL
            | FAM_PROJ_LVL
            | FAM_MELEE_LVL
            | FAM_ELDRA_S
            | FAM_CHARM_SLOTS
    )
}

/// Slot-aware goodness check for crafting target selection and visual slot status.
/// `+maximum Mana` / Mana Regen always feed `x[4]` for GBDT parity, while only counting as a
/// "keep" crafting mod on mana-relevant slots (`Ring`, `Amulet`, `Focus`, `Helmet`, `Wand`, `Staff`, `Sceptre`).
#[inline]
pub const fn mod_is_good_for_slot(m: u64, slot_id: u8) -> bool {
    let f = mod_fam(m);
    if f == FAM_GOOD_MANA {
        let mana_slot = matches!(
            slot_id,
            SLOT_RING
                | SLOT_AMULET
                | SLOT_FOCUS
                | SLOT_HELMET
                | SLOT_WAND
                | SLOT_STAFF
                | SLOT_SCEPTRE
        );
        let mt = mod_tier(m);
        return mana_slot && mt > 0 && mt <= 3;
    }
    if slot_id == SLOT_SHIELD {
        let mt = mod_tier(m);
        if f == FAM_BOW_PROJ_DMG {
            return (mt > 0 && mt <= 3) || mod_val(m) >= 15;
        }
        if f == FAM_SPELL_DMG {
            return (mt > 0 && mt <= 4) || mod_val(m) >= 20;
        }
        if f == FAM_PHYS_PCT {
            return (mt > 0 && mt <= 4) || mod_val(m) >= 4;
        }
    }
    if f == FAM_SPELL_DMG
        && matches!(
            slot_id,
            SLOT_FOCUS | SLOT_WAND | SLOT_STAFF | SLOT_SCEPTRE
        )
    {
        let mt = mod_tier(m);
        return mt > 0 && mt <= 4;
    }
    mod_is_good(m)
}

/// Dead-mod targeting priority (lower = strictly more dead = target first with Forgemark/Bloodvial).
/// Ensures true dead mods (`Life Regen`, `Stun Threshold`, `Reduced Chill/Shock Duration`, etc.)
/// are ALWAYS targeted before Mana/Life or any Elemental Resistance.
#[inline]
pub const fn mod_dead_priority(m: u64, slot_id: u8) -> u8 {
    if mod_is_good_for_slot(m, slot_id) {
        return 10;
    }
    let f = mod_fam(m);
    if f == FAM_DEAD_P || f == FAM_DEAD_S {
        0
    } else if f == FAM_GOOD_MANA {
        1
    } else if f == FAM_GOOD_LIFE {
        2
    } else if matches!(
        f,
        FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_GOOD_CHAOS_RES | FAM_ALL_RES
    ) {
        5
    } else {
        3
    }
}

/// Unpacked representation of a solver modifier token.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Serialize, Deserialize)]
pub struct ModToken {
    pub side: u8,
    pub fam: u8,
    pub tier: u8,
    pub ilvl: u8,
    pub val: u16,
    pub flags: u8,
}

impl ModToken {
    #[inline]
    pub const fn new(side: u8, fam: u8, tier: u8, ilvl: u8, val: u16, flags: u8) -> Self {
        Self {
            side,
            fam,
            tier,
            ilvl,
            val,
            flags,
        }
    }

    #[inline]
    pub const fn pack(self) -> u64 {
        pack_mod(
            self.side, self.fam, self.tier, self.ilvl, self.val, self.flags,
        )
    }

    #[inline]
    pub const fn unpack(raw: u64) -> Self {
        Self {
            side: mod_side(raw),
            fam: mod_fam(raw),
            tier: mod_tier(raw),
            ilvl: mod_ilvl(raw),
            val: mod_val(raw),
            flags: mod_flags(raw),
        }
    }

    #[inline]
    pub const fn is_good(self) -> bool {
        mod_is_good(self.pack())
    }

    #[inline]
    pub const fn is_good_for_slot(self, slot_id: u8) -> bool {
        mod_is_good_for_slot(self.pack(), slot_id)
    }

    #[inline]
    pub const fn is_es_prefix(self) -> bool {
        mod_is_es_prefix(self.pack())
    }

    #[inline]
    pub const fn is_fractured(self) -> bool {
        (self.flags & FLG_FRAC) != 0
    }

    #[inline]
    pub const fn is_crafted(self) -> bool {
        (self.flags & FLG_CRAFTED) != 0
    }

    #[inline]
    pub const fn is_desecrated(self) -> bool {
        (self.flags & FLG_DESEC) != 0
    }

    #[inline]
    pub const fn is_veiled(self) -> bool {
        (self.flags & FLG_VEILED) != 0
    }

    #[inline]
    pub const fn is_fm_veiled(self) -> bool {
        (self.flags & FLG_FM_VEILED) != 0
    }

    #[inline]
    pub const fn is_abyssal_mark(self) -> bool {
        (self.flags & FLG_ABYSSAL_MARK) != 0
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Serialize, Deserialize)]
pub struct CraftState {
    pub mods: [u64; 6],
    pub len: u8,
    pub is_magic: bool,
    #[serde(default = "default_rarity_rare")]
    pub rarity: u8,
    /// True if `Astrid's Creativity` was dynamically socketed during a transition
    /// (consumes 1 rune socket permanently in exchange for raising crafted mod cap `1 -> 2`).
    #[serde(default)]
    pub astrid_socketed: bool,
}

impl CraftState {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            mods: [0; 6],
            len: 0,
            is_magic: false,
            rarity: RARITY_RARE,
            astrid_socketed: false,
        }
    }

    #[inline]
    pub const fn empty_preserving_meta(&self) -> Self {
        Self {
            mods: [0; 6],
            len: 0,
            is_magic: self.is_magic,
            rarity: self.rarity,
            astrid_socketed: self.astrid_socketed,
        }
    }

    #[inline]
    pub const fn with_astrid_socketed(mut self) -> Self {
        self.astrid_socketed = true;
        self
    }

    #[inline]
    pub const fn eff_astrids_rune_sockets(&self, meta: &ItemMeta) -> u8 {
        meta.astrids_rune_sockets
            .saturating_add(self.astrid_socketed as u8)
    }

    #[inline]
    pub const fn eff_crafted_mod_cap(&self, meta: &ItemMeta) -> u8 {
        let base = if meta.crafted_mod_cap > 0 {
            meta.crafted_mod_cap
        } else {
            1
        };
        let cap = base.saturating_add(self.astrid_socketed as u8);
        if cap > 2 { 2 } else { cap }
    }

    #[inline]
    pub const fn is_normal(&self) -> bool {
        !self.is_magic && self.rarity == RARITY_NORMAL
    }

    #[inline]
    pub const fn is_magic(&self) -> bool {
        self.is_magic || self.rarity == RARITY_MAGIC
    }

    #[inline]
    pub const fn is_rare(&self) -> bool {
        !self.is_magic && self.rarity == RARITY_RARE
    }

    #[inline]
    pub const fn is_unique(&self) -> bool {
        !self.is_magic && self.rarity == RARITY_UNIQUE
    }

    #[inline]
    pub const fn with_rarity(mut self, rarity: u8) -> Self {
        self.rarity = rarity;
        self.is_magic = rarity == RARITY_MAGIC;
        self
    }

    #[inline]
    pub fn from_slice(src: &[u64]) -> Self {
        let mut s = Self::empty();
        let n = src.len().min(6);
        s.len = n as u8;
        s.mods[..n].copy_from_slice(&src[..n]);
        s.sort_in_place();
        s
    }

    #[inline]
    pub fn sort_in_place(&mut self) {
        let n = self.len as usize;
        let mut i = 1;
        while i < n {
            let key = self.mods[i];
            let mut j = i;
            while j > 0 && self.mods[j - 1] > key {
                self.mods[j] = self.mods[j - 1];
                j -= 1;
            }
            self.mods[j] = key;
            i += 1;
        }
    }

    #[inline]
    pub fn with_added(&self, tok: u64) -> Self {
        let mut ns = *self;
        let n = ns.len as usize;
        if n >= 6 {
            return ns;
        }
        let mut j = n;
        while j > 0 && ns.mods[j - 1] > tok {
            ns.mods[j] = ns.mods[j - 1];
            j -= 1;
        }
        ns.mods[j] = tok;
        ns.len = (n + 1) as u8;
        ns
    }

    #[inline]
    pub fn with_removed(&self, idx: usize) -> Self {
        let mut ns = self.empty_preserving_meta();
        let n = self.len as usize;
        let mut w = 0;
        let mut i = 0;
        while i < n {
            if i != idx {
                ns.mods[w] = self.mods[i];
                w += 1;
            }
            i += 1;
        }
        ns.len = w as u8;
        ns
    }

    #[inline]
    pub fn count_ps(&self) -> (u8, u8) {
        let mut p = 0u8;
        let mut s = 0u8;
        for i in 0..(self.len as usize) {
            if mod_side(self.mods[i]) == 0 {
                p += 1;
            } else {
                s += 1;
            }
        }
        (p, s)
    }

    #[inline]
    pub fn open_ps(&self, slot_id: u8) -> (u8, u8) {
        let (p, s) = self.count_ps();
        let (mp, ms) = slot_max_ps(slot_id);
        (mp.saturating_sub(p), ms.saturating_sub(s))
    }

    /// Effective `(max_prefixes, max_suffixes)` for this `CraftState`, respecting rarity caps
    /// (`Unique` = `0/0`, `Magic` = `1/1`, `Normal`/`Rare` = `meta.max_ps()`).
    #[inline]
    pub const fn max_ps_for(&self, meta: &ItemMeta) -> (u8, u8) {
        if self.is_unique() {
            (0, 0)
        } else if self.is_magic() {
            let (mp, ms) = meta.max_ps();
            (if mp > 1 { 1 } else { mp }, if ms > 1 { 1 } else { ms })
        } else {
            meta.max_ps()
        }
    }

    /// Open `(prefixes, suffixes)` honoring rarity caps and implicit modifier cap overrides (e.g. Lament Amulet `-1 Prefix`).
    #[inline]
    pub fn open_ps_for(&self, meta: &ItemMeta) -> (u8, u8) {
        let (p, s) = self.count_ps();
        let (mp, ms) = self.max_ps_for(meta);
        (mp.saturating_sub(p), ms.saturating_sub(s))
    }

    #[inline]
    pub fn flags_union(&self) -> u8 {
        let mut f = 0u8;
        for i in 0..(self.len as usize) {
            f |= mod_flags(self.mods[i]);
        }
        f
    }

    #[inline]
    pub fn has_horror(&self) -> bool {
        for i in 0..(self.len as usize) {
            if mod_fam(self.mods[i]) == FAM_HORROR {
                return true;
            }
        }
        false
    }

    /// True if the item carries a non-Horror chase crafted modifier (`Minions' Strikes have Melee
    /// Splash`, `+20% to maximum Quality`, or Staff `+1 additional Crafted Modifier`).
    #[inline]
    pub fn has_crafted_chase(&self) -> bool {
        for i in 0..(self.len as usize) {
            if mod_fam(self.mods[i]) == FAM_CRAFTED_CHASE {
                return true;
            }
        }
        false
    }

    #[inline]
    pub fn is_chaos_cont(&self) -> bool {
        self.len == 1 && mod_fam(self.mods[0]) == FAM_CHAOS_CONT
    }

    #[inline]
    pub fn prefix_blocked_mask(&self) -> u64 {
        self.prefix_blocked_mask_for(u8::MAX)
    }

    /// Slot-aware prefix blocked-family bitmask.
    /// Attack weapons have two distinct `% Phys` prefix families (`LocalPhysicalDamagePercent` &
    /// `LocalIncreasedPhysicalDamagePercentAndAccuracyRating`), and Sceptres have two distinct
    /// Spirit prefix families (`LocalIncreasedSpiritPercent` & `LocalIncreasedSpiritAndMana`):
    /// exclude those coarse families here so holding one does not block its hybrid twin.
    #[inline]
    pub fn prefix_blocked_mask_for(&self, slot_id: u8) -> u64 {
        let mut mask = 0u64;
        let is_atk_wep = is_attack_weapon_slot(slot_id);
        for i in 0..(self.len as usize) {
            let m = self.mods[i];
            if mod_side(m) == 0 {
                let fam = mod_fam(m);
                // Do NOT block Dead_P or multi-element additive buckets
                if fam != FAM_DEAD_P
                    && fam != FAM_FLAT_ATK
                    && fam != FAM_FLAT_ELE
                    && fam != FAM_SPELL_DMG
                    && fam != FAM_BOW_PROJ_DMG
                    && !(is_atk_wep && fam == FAM_PHYS_PCT)
                    && !(slot_id == SLOT_SCEPTRE && fam == FAM_GOOD_SPIRIT)
                {
                    mask |= 1u64 << fam;
                }
            }
        }
        mask
    }

    #[inline]
    pub fn suffix_blocked_mask(&self) -> u64 {
        let mut mask = 0u64;
        for i in 0..(self.len as usize) {
            let m = self.mods[i];
            if mod_side(m) == 1 {
                let fam = mod_fam(m);
                if matches!(
                    fam,
                    FAM_HORROR
                        | FAM_CRAFTED_CHASE
                        | FAM_MINION
                        | FAM_CHARM_SLOTS
                        | FAM_SPELL_LVL
                        | FAM_PROJ_LVL
                        | FAM_MELEE_LVL
                        | FAM_ATK_SPEED
                        | FAM_CAST_SPEED
                        | FAM_CRIT_CHANCE
                        | FAM_CRIT_MULTI
                        | FAM_GOOD_CHAOS_RES
                        | FAM_GOOD_RARITY
                        | FAM_ES_RECHARGE
                        | FAM_ALL_RES
                ) {
                    mask |= 1u64 << fam;
                }
            }
        }
        mask
    }
}

/// Deterministic 64-bit case-insensitive FNV-1a hash of a `poe2db` modifier family name
/// (`0` for empty strings). Lets the `Copy` `ItemMeta` remember which families an item holds.
#[inline]
pub fn fnv1a_lower_hash(s: &str) -> u64 {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in trimmed.as_bytes() {
        h ^= b.to_ascii_lowercase() as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    if h == 0 { 1 } else { h }
}

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize)]
pub struct ItemMeta {
    pub slot_id: u8,
    pub base_es: i32,
    pub base_ev: i32,
    pub base_ar: i32,
    pub ilvl: u8,
    pub sockets: u8,
    pub quality: u8,
    pub charm_slots: u8,
    pub corrupted: bool,
    pub is_breach_ring: bool,
    pub is_mnemonic_ring: bool,
    /// Q0 unaugmented base average physical damage for attack weapons (`0.0` for non-attack items).
    #[serde(default)]
    pub base_phys_avg_dmg: f64,
    /// Q0 baseline average elemental/chaos damage for attack weapons (e.g. implicit/rune ele).
    #[serde(default)]
    pub base_ele_avg_dmg: f64,
    /// Q0 unaugmented base attacks per second for attack weapons (`0.0` for non-attack items).
    #[serde(default)]
    pub base_aps: f64,
    /// Socketed rune `% increased Physical Damage` on attack weapons (0 for non-attack items).
    #[serde(default)]
    pub weapon_rune_phys_inc: i32,
    /// Observed (unprojected) Energy Shield (or Total DPS for attack weapons).
    #[serde(default)]
    pub actual_es: f64,
    /// Observed (unprojected) Evasion Rating (or Phys DPS for attack weapons).
    #[serde(default)]
    pub actual_ev: f64,
    /// Observed (unprojected) Armour (or Ele DPS for attack weapons).
    #[serde(default)]
    pub actual_ar: f64,
    /// Observed (unprojected) socket count from the item header.
    #[serde(default)]
    pub actual_sockets: u8,
    /// Observed (unprojected) quality percentage from the item header (0..=100).
    #[serde(default)]
    pub actual_quality: u8,
    /// Additional `f64` feature contributions from implicits, non-Bonded runes, Staff/Wand/Sceptre
    /// fractional adjustments, hybrid secondary lines, and >6 overflow explicit modifiers.
    #[serde(default)]
    pub extra_bonus: [f64; N_BASE_FEATURES],
    /// Secondary flat Energy Shield from merged 2-line hybrid flat-defence prefixes (e.g. `+X EV + +Y ES`).
    #[serde(default)]
    pub extra_flat_es: i32,
    /// Secondary flat Evasion Rating from merged 2-line hybrid flat-defence prefixes (e.g. `+X AR + +Y EV`).
    #[serde(default)]
    pub extra_flat_ev: i32,
    /// Secondary flat Armour from merged 2-line hybrid flat-defence prefixes.
    #[serde(default)]
    pub extra_flat_ar: i32,
    /// Secondary `% increased Energy Shield` from merged 2/3-line hybrid defence prefixes.
    #[serde(default)]
    pub extra_inc_es: i32,
    /// Secondary `% increased Evasion Rating` from merged 2/3-line hybrid defence prefixes.
    #[serde(default)]
    pub extra_inc_ev: i32,
    /// Secondary `% increased Armour` from merged 2/3-line hybrid defence prefixes.
    #[serde(default)]
    pub extra_inc_ar: i32,
    /// Number of rune sockets permanently consumed by `Astrid's Creativity` (1 fewer Iron Rune slot).
    #[serde(default)]
    pub astrids_rune_sockets: u8,
    /// 1-based index into [`CANONICAL_SLOT_KEYS`] (`0` = unset) so fallback capability checks
    /// distinguish Axes / Claws / Flails / 2H vs 1H weapons cleanly.
    #[serde(default)]
    pub slot_key_idx: u8,
    /// Number of rune sockets currently filled on the item (any non-bonded rune).
    #[serde(default)]
    pub filled_rune_sockets: u8,
    /// Number of rune sockets currently filled specifically with Iron Runes (used for exact
    /// missing Iron Rune finishing cost; non-Iron runes do NOT satisfy Iron Rune projection).
    #[serde(default)]
    pub filled_iron_rune_sockets: u8,
    /// True when the item carries the `Fractured Item` footer (even if a plain `Ctrl+C` paste
    /// omitted per-mod `(fractured)` tags).
    #[serde(default)]
    pub fractured_item: bool,
    /// Maximum simultaneous Crafted/Essence/Alloy modifiers allowed (`1` by default, `2` when
    /// `Astrid's Creativity` or an "additional crafted modifier" mod is present; `0` means `1`).
    #[serde(default)]
    pub crafted_mod_cap: u8,
    /// Bitmask of explicit non-crafted elemental resistances present on the parsed root item:
    /// bits `0..=2` = Fire/Cold/Lightning present; bits `4..=6` = Fire/Cold/Lightning unfractured.
    #[serde(default)]
    pub explicit_ele_mask: u8,
    /// Observed socketed rune `% increased Energy Shield` from the item header (e.g. `60` for `3× Perfect Iron`).
    /// Preserved by `projected_defences` so already-socketed Perfect Iron runes never downgrade to `54%`.
    #[serde(default)]
    pub actual_rune_es_inc: i32,
    /// Optional explicit Prefix cap override (`0` = use `slot_max_ps`; e.g. `2` for Lament Amulet `-1 Prefix Modifier allowed`).
    #[serde(default)]
    pub max_p_override: u8,
    /// Optional explicit Suffix cap override (`0` = use `slot_max_ps`; e.g. `2` for `-1 Suffix Modifier allowed`).
    #[serde(default)]
    pub max_s_override: u8,
    /// PoE2 1.0 Sceptre implicit-skill base tier (`2` = Rattling, `1` = Omen/Stoic/Clasped, `0` = Off-Meta / non-Sceptre).
    #[serde(default)]
    pub sceptre_base_tier: u8,
    /// Root explicit modifier `(packed_mod_u64, fnv1a_lower_hash(poe2db_family))` pairs (up to 6).
    /// Enables exact `poe2db` family-level pool blocking (e.g. `ReducedAilmentDuration`,
    /// `LifeRegeneration`, `FireResistance`) without enlarging `CraftState` or memo keys.
    #[serde(default)]
    pub root_mod_fam_hashes: [(u64, u64); 6],
    /// Hash of every mod group the item holds. A mod of family `A|B` holds both `A` and `B`.
    #[serde(default)]
    pub held_group_hashes: [u64; 12],
    /// Root explicit modifier `(packed_mod_u64, unscaled_minion_score)` pairs (up to 6) for
    /// Belts/Rings/Amulets (Minion Life, Minion AoE, Offering Duration, Minion Crit Chance/Multi,
    /// Minion All Ele Res, Minion Damage, Melee Splash).
    #[serde(default)]
    pub root_mod_minion_scores: [(u64, f32); 6],
    /// Parallel to `root_mod_minion_scores[0..6]`: `(MINION_KIND_*, raw_unscaled_val)` preserving
    /// exact unrounded root Minion stats (`minion_dmg`, `minion_speed`, `minion_crit_chance`,
    /// `minion_crit_damage`, `minion_life`) on Rings/Belts/Amulets.
    #[serde(default)]
    pub root_mod_minion_stats: [(u8, f32); 6],
    /// True when the root item carries `Minions' Strikes have Melee Splash` (distinct from Essence of Horror).
    #[serde(default)]
    pub has_melee_splash: bool,
    /// Belt Flask/Charm utility score (Flask Life/Mana recovery, Flask charges gained/used, Charm duration).
    #[serde(default)]
    pub flask_util_score: f32,
    /// True when the item carries a Jewel-Socket augment rune (`Destroys all Augment Sockets ... to create a Jewel Socket`)
    /// or `Sockets: ... J`, leaving 0 usable Augment/Iron Rune sockets.
    #[serde(default)]
    pub has_jewel_socket_rune: bool,
    /// True when the root item was parsed as `Rarity: Normal` (uncrafted white base).
    #[serde(default)]
    pub is_normal_base: bool,
    /// True when the root item was parsed as `Rarity: Unique` (non-craftable even when uncorrupted).
    #[serde(default)]
    pub is_unique_item: bool,
}

impl ItemMeta {
    /// Whether a mod the item was read with is in `group`.
    pub fn holds_group(&self, group: &str) -> bool {
        let hash = fnv1a_lower_hash(group);
        hash != 0 && self.held_group_hashes.contains(&hash)
    }

    /// Effective `(max_prefixes, max_suffixes)` for this item, honoring implicit cap modifiers.
    #[inline]
    pub const fn max_ps(&self) -> (u8, u8) {
        let (dp, ds) = slot_max_ps(self.slot_id);
        let mp = if self.max_p_override > 0 {
            self.max_p_override
        } else {
            dp
        };
        let ms = if self.max_s_override > 0 {
            self.max_s_override
        } else {
            ds
        };
        (mp, ms)
    }

    /// Canonical `poe2db_1_0.json` slot key if recorded on this `ItemMeta`.
    #[inline]
    pub fn canonical_slot_key(&self) -> Option<&'static str> {
        canonical_idx_to_slot_key(self.slot_key_idx)
    }

    /// True if `tok` is a good crafting modifier for this item, including root Minion modifiers
    /// (Minion Max Life, Minion AoE, Offering Duration, Minion All Ele Res, Minion Crit, Melee Splash)
    /// tracked in `root_mod_minion_scores`.
    #[inline]
    pub fn is_good_mod(&self, tok: u64) -> bool {
        if mod_is_good_for_slot(tok, self.slot_id) {
            return true;
        }
        let s = mod_side(tok);
        let f = mod_fam(tok);
        let v = mod_val(tok);
        let t = mod_tier(tok);
        self.root_mod_minion_scores.iter().any(|&(rt, sc)| {
            sc > 0.0
                && rt != 0
                && (rt == tok
                    || (mod_side(rt) == s
                        && mod_fam(rt) == f
                        && mod_val(rt) == v
                        && mod_tier(rt) == t))
        })
    }
}

/// Greater Iron Rune local `% increased` bonus per socket (armour defences or weapon phys, non-Horror).
pub const GREATER_IRON_RUNE_PCT: i32 = 18;
/// Perfect Iron Rune local `% increased` bonus per socket (armour defences or weapon phys, non-Horror).
pub const PERFECT_IRON_RUNE_PCT: i32 = 20;
/// Greater Iron Rune local `% increased` bonus per socket with `Essence of Horror` (`+60%` socketed augment effect).
pub const GREATER_IRON_RUNE_HORROR_PCT: i32 = 28;
/// Perfect Iron Rune local `% increased` bonus per socket with `Essence of Horror` (`+60%` socketed augment effect).
pub const PERFECT_IRON_RUNE_HORROR_PCT: i32 = 32;

/// Local `% increased` bonus per Iron Rune socket for `(corrupted, has_horror, perfect_runes)`.
#[inline]
pub const fn iron_rune_pct_per_socket(corrupted: bool, has_horror: bool, perfect_runes: bool) -> i32 {
    if corrupted {
        0
    } else if has_horror {
        if perfect_runes {
            PERFECT_IRON_RUNE_HORROR_PCT
        } else {
            GREATER_IRON_RUNE_HORROR_PCT
        }
    } else if perfect_runes {
        PERFECT_IRON_RUNE_PCT
    } else {
        GREATER_IRON_RUNE_PCT
    }
}

/// Live-priced quality currency name for a slot when Q20% is projected on uncorrupted items.
/// Note: Focus/Caster weapons do NOT deduct `Arcanist's Etcher` (Trade2 auto-projects Q20 ES on
/// Focus/Armour, and Wands/Staves/Sceptres do not project Q20 into ES/DPS).
#[inline]
pub const fn quality_currency_for_slot(slot_id: u8) -> Option<&'static str> {
    match slot_id {
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_BODY | SLOT_SHIELD => {
            Some("Armourer's Scrap")
        }
        SLOT_BOW | SLOT_CROSSBOW | SLOT_SWORD | SLOT_SPEAR | SLOT_QUARTERSTAFF | SLOT_MACE => {
            Some("Blacksmith's Whetstone")
        }
        _ => None,
    }
}

/// Breakdown of live-priced Q20% + Greater Iron Rune + socket finishing costs for an item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FinishingCost {
    pub quality_currency: Option<String>,
    pub missing_quality: u8,
    pub quality_cost_div: f64,
    pub missing_iron_runes: u8,
    pub rune_cost_div: f64,
    pub missing_sockets: u8,
    pub socket_cost_div: f64,
    pub total_div: f64,
}

/// Identify any required Catalyst quality-finishing step on uncorrupted Jewellery before listing:
/// - Amulet with `Essence of the Breach` (`[FC] +20% to Maximum Quality`, `st.has_crafted_chase()`)
///   carrying a Catalyst-scalable `+3` Skill modifier and `actual_quality < 34`: returns
///   `(catalyst_name, missing_q, target_desc)` for the exact Q34% `+3 -> +4` breakpoint
///   (`Necrotic` Minion [`minion`], `Sibilant` Spell [`caster`], `Reaver` Melee [`attack`]).
///   Note: verified in PoE2 1.0.1 `Mods.datc64`, `+3 Projectile Skills` & `+3 Trap Skills` carry
///   empty `ImplicitTags` (`[]`) and CANNOT be scaled to `+4` by any Catalyst.
/// - Ring with `>= 2` Minion modifiers below its target quality (`20%`, `40%` Breach / Breach Essence,
///   or `60%` Breach Ring + Breach Essence): returns `("Necrotic Catalyst", missing_q, target_desc)`.
/// - Non-Minion Ring with `Essence of the Breach` (`st.has_crafted_chase()`) below `40%` (or `60%`
///   on Breach Ring): returns the matching Attack/Caster/Life/Defence Catalyst step.
pub fn jewellery_catalyst_finish_step(
    st: &CraftState,
    meta: &ItemMeta,
) -> Option<(&'static str, u8, &'static str)> {
    if meta.corrupted || st.is_unique() || meta.is_unique_item {
        return None;
    }
    if meta.slot_id == SLOT_AMULET && st.has_crafted_chase() {
        let mut found: Option<(&'static str, &'static str)> = None;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let f = mod_fam(m);
            let v = mod_val(m);
            if v >= 3 {
                match f {
                    FAM_MINION => {
                        found = Some(("Necrotic Catalyst", "+4 Minion"));
                        break;
                    }
                    FAM_SPELL_LVL => {
                        found = Some(("Sibilant Catalyst", "+4 Spell"));
                    }
                    FAM_MELEE_LVL if found.is_none() => {
                        found = Some(("Reaver Catalyst", "+4 Melee"));
                    }
                    _ => {}
                }
            }
        }
        if let Some((cat_name, target_desc)) = found {
            let missing_q = 34u8.saturating_sub(meta.actual_quality);
            if missing_q > 0 {
                return Some((cat_name, missing_q, target_desc));
            }
        }
        return None;
    }
    if meta.slot_id == SLOT_RING {
        let mut minion_mods = 0u8;
        let mut has_attack = false;
        let mut has_caster = false;
        let mut has_life = false;
        let mut has_def = false;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let s = mod_side(m);
            let f = mod_fam(m);
            let v = mod_val(m);
            let is_root_minion = (0..(meta.root_mod_minion_scores.len())).any(|ri| {
                let (rm, _) = meta.root_mod_minion_scores[ri];
                let (rk, _) = meta.root_mod_minion_stats[ri];
                rm != 0
                    && rk != MINION_KIND_NONE
                    && rk != MINION_KIND_OTHER
                    && mod_side(rm) == s
                    && mod_fam(rm) == f
                    && mod_val(rm) == v
            });
            if is_root_minion
                || matches!(f, FAM_CRIT_CHANCE | FAM_CRIT_MULTI)
                || (f == FAM_BOW_PROJ_DMG && (mod_flags(m) & FLG_DESEC) == 0 && v > 0)
            {
                minion_mods = minion_mods.saturating_add(1);
            }
            match f {
                FAM_FLAT_ATK | FAM_FLAT_ELE | FAM_ATK_SPEED | FAM_PHYS_PCT => has_attack = true,
                FAM_CAST_SPEED | FAM_SPELL_DMG => has_caster = true,
                FAM_GOOD_LIFE => has_life = true,
                FAM_FLAT_ES | FAM_PCT_ES => has_def = true,
                _ => {}
            }
        }
        let has_breach_ess = st.has_crafted_chase();
        if minion_mods >= 2 {
            let (target_q, target_desc) = if meta.is_breach_ring && has_breach_ess {
                (60u8, "Q60% Minion")
            } else if meta.is_breach_ring || has_breach_ess {
                (40u8, "Q40% Minion")
            } else {
                (20u8, "Q20% Minion")
            };
            let missing_q = target_q.saturating_sub(meta.actual_quality);
            if missing_q > 0 {
                return Some(("Necrotic Catalyst", missing_q, target_desc));
            }
        } else if has_breach_ess {
            let (target_q, target_desc) = if meta.is_breach_ring {
                (60u8, "Q60%")
            } else {
                (40u8, "Q40%")
            };
            let missing_q = target_q.saturating_sub(meta.actual_quality);
            if missing_q > 0 {
                let cat_name = if has_attack {
                    "Reaver Catalyst"
                } else if has_caster {
                    "Sibilant Catalyst"
                } else if has_life {
                    "Flesh Catalyst"
                } else if has_def {
                    "Carapace Catalyst"
                } else {
                    "Catalysts"
                };
                return Some((cat_name, missing_q, target_desc));
            }
        }
    }
    None
}

/// Compute exact live-priced finishing cost (in Divine Orbs) for a specific rollout [`CraftState`]
/// (accounting for static AND dynamically socketed `Astrid's Creativity`, non-Iron runes, and
/// Trade2 Q20 auto-projection on Focus/Armour). Uses ONLY live `SolverPrices`.
pub fn compute_finishing_cost_for_state(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &crate::solver::SolverPrices,
) -> FinishingCost {
    if meta.corrupted || st.is_unique() || meta.is_unique_item {
        return FinishingCost::default();
    }
    let mut fc = FinishingCost::default();
    let cpd = pr.effective_cpd();
    let is_uncrafted_0s_normal =
        (st.is_normal() || (st.len == 0 && meta.is_normal_base)) && meta.actual_sockets == 0;

    // 1. Missing Quality (Q0..19 -> Q20) for Armour / Martial Weapons (never Arcanist's Etcher on Focus!)
    if let Some(q_curr) = quality_currency_for_slot(meta.slot_id)
        && meta.actual_quality < 20
    {
        let missing_q = 20u8.saturating_sub(meta.actual_quality);
        fc.quality_currency = Some(q_curr.to_string());
        fc.missing_quality = missing_q;
        if let Some(unit_c) = pr.price_chaos(q_curr) {
            fc.quality_cost_div = (missing_q as f64) * unit_c / cpd;
        }
    } else if let Some((cat_name, missing_q, target_desc)) =
        jewellery_catalyst_finish_step(st, meta)
    {
        // 1b/1c. Deduct live Catalyst cost on Minion Rings (`Q20`/`Q40`/`Q60` Necrotic) and
        //        Breach Amulets (`Q34` `+3 -> +4` Necrotic/Sibilant/Reaver) whose valuation
        //        projects onto the catalyzed breakpoint!
        let deduct_catalyst = meta.slot_id == SLOT_AMULET || target_desc.contains("Minion");
        if deduct_catalyst && let Some(unit_c) = pr.price_chaos(cat_name) {
            fc.quality_currency = Some(cat_name.to_string());
            fc.missing_quality = missing_q;
            fc.quality_cost_div = (missing_q as f64) * unit_c / cpd;
        }
    }

    // 2. Missing Greater Iron Runes (subtracting static + dynamically socketed Astrid's Creativity,
    //    and counting only actual Iron Runes as already filled — non-Iron runes still need replacing!).
    //    Skip completely when a Jewel-Socket augment destroyed all Augment Sockets (`has_jewel_socket_rune`)
    //    or on an uncrafted 0-socket Normal white base.
    let projects_iron_runes = !meta.has_jewel_socket_rune
        && !is_uncrafted_0s_normal
        && ((meta.base_es > 0 || meta.base_ev > 0 || meta.base_ar > 0)
            || is_attack_weapon_slot(meta.slot_id));
    if projects_iron_runes && meta.sockets > 0 {
        let eff_astrids = st.eff_astrids_rune_sockets(meta);
        let usable_iron_sockets = meta.sockets.saturating_sub(eff_astrids);
        let filled_iron = if meta.filled_iron_rune_sockets > 0 {
            meta.filled_iron_rune_sockets
        } else if meta.actual_rune_es_inc > 0 || meta.weapon_rune_phys_inc > 0 {
            meta.filled_rune_sockets
                .saturating_sub(meta.astrids_rune_sockets)
        } else {
            0
        }
        .min(usable_iron_sockets);
        let missing_runes = usable_iron_sockets.saturating_sub(filled_iron);
        fc.missing_iron_runes = missing_runes;
        if missing_runes > 0
            && let Some(rune_c) = pr.price_chaos("Greater Iron Rune")
        {
            fc.rune_cost_div = (missing_runes as f64) * rune_c / cpd;
        }
        let missing_socks = meta.sockets.saturating_sub(meta.actual_sockets);
        fc.missing_sockets = missing_socks;
        if missing_socks > 0
            && let Some(art_c) = pr.price_chaos("Artificer's Orb")
        {
            fc.socket_cost_div = (missing_socks as f64) * art_c / cpd;
        }
    }

    fc.total_div = fc.quality_cost_div + fc.rune_cost_div + fc.socket_cost_div;
    fc
}

/// Compute exact live-priced finishing cost (in Divine Orbs) to bring an uncorrupted item from
/// its current quality/sockets/runes to the Q20% + Greater Iron Rune state assumed by
/// [`projected_defences`]. Uses ONLY live `SolverPrices` (zero hardcoded fallback prices).
pub fn compute_finishing_cost(meta: &ItemMeta, pr: &crate::solver::SolverPrices) -> FinishingCost {
    compute_finishing_cost_for_state(&CraftState::empty(), meta, pr)
}

#[inline]
pub fn projected_defences(st: &CraftState, meta: &ItemMeta, perfect_runes: bool) -> (i32, i32, i32) {
    let locked = meta.corrupted || st.is_unique() || meta.is_unique_item;
    // Corrupted/Unique items cannot receive Quality, sockets, or new Iron Runes — use exact observed stats!
    if locked && (meta.actual_es > 0.0 || meta.actual_ev > 0.0 || meta.actual_ar > 0.0) {
        return (
            meta.actual_es.round() as i32,
            meta.actual_ev.round() as i32,
            meta.actual_ar.round() as i32,
        );
    }
    let q_eff = if locked {
        meta.quality
    } else {
        meta.quality.max(20)
    };
    let q_mult = 1.0 + (q_eff as f64) * 0.01;
    let n = st.len as usize;

    if is_attack_weapon_slot(meta.slot_id) {
        if meta.base_aps > 0.0 && (meta.base_phys_avg_dmg > 0.0 || meta.base_ele_avg_dmg > 0.0) {
            let mut phys_pct = 0i32;
            let mut flat_phys = 0i32;
            let mut flat_ele = 0i32;
            let mut atk_speed = 0i32;
            let mut horror_pct = 0i32;
            for i in 0..n {
                let m = st.mods[i];
                let f = mod_fam(m);
                let v = mod_val(m) as i32;
                match f {
                    FAM_PHYS_PCT => phys_pct += v,
                    FAM_FLAT_ATK => flat_phys += v,
                    FAM_FLAT_ELE => flat_ele += v,
                    FAM_ATK_SPEED => atk_speed += v,
                    FAM_HORROR => {
                        let hv = if v > 0 { v } else { 25 };
                        if hv > horror_pct {
                            horror_pct = hv;
                        }
                    }
                    _ => {}
                }
            }
            let base_per_rune = iron_rune_pct_per_socket(meta.corrupted, false, perfect_runes);
            let per_rune = if horror_pct > 0 && base_per_rune > 0 {
                (base_per_rune * (100 + horror_pct)) / 100
            } else {
                base_per_rune
            };
            let project_iron_runes = !locked
                && !meta.has_jewel_socket_rune
                && (meta.weapon_rune_phys_inc > 0
                    || meta.actual_quality < 20
                    || meta.filled_rune_sockets < meta.sockets);
            let eff_iron_sockets = if meta.has_jewel_socket_rune {
                0
            } else {
                (meta.sockets.saturating_sub(st.eff_astrids_rune_sockets(meta))) as i32
            };
            let rune_phys_inc = if project_iron_runes {
                if st.astrid_socketed {
                    eff_iron_sockets * per_rune
                } else {
                    (eff_iron_sockets * per_rune).max(meta.weapon_rune_phys_inc)
                }
            } else if st.astrid_socketed && !meta.corrupted {
                (meta.weapon_rune_phys_inc - per_rune).max(0)
            } else {
                meta.weapon_rune_phys_inc
            };
            let phys_avg = (meta.base_phys_avg_dmg + flat_phys as f64)
                * (1.0 + ((phys_pct + rune_phys_inc) as f64) * 0.01)
                * q_mult;
            let ele_avg = meta.base_ele_avg_dmg + flat_ele as f64;
            let eff_aps = meta.base_aps * (1.0 + (atk_speed as f64) * 0.01);
            let phys_dps = phys_avg * eff_aps;
            let ele_dps = ele_avg * eff_aps;
            let total_dps = phys_dps + ele_dps;
            return (
                total_dps.round() as i32,
                phys_dps.round() as i32,
                ele_dps.round() as i32,
            );
        }
        if meta.base_es > 0 {
            return (meta.base_es, meta.base_ev, meta.base_ar);
        }
    }

    let mut flat_es = meta.extra_flat_es;
    let mut inc_es = meta.extra_inc_es;
    let mut flat_ev = meta.extra_flat_ev;
    let mut inc_ev = meta.extra_inc_ev;
    let mut flat_ar = meta.extra_flat_ar;
    let mut inc_ar = meta.extra_inc_ar;
    let mut has_horror = false;
    for i in 0..n {
        let m = st.mods[i];
        let f = mod_fam(m);
        let v = mod_val(m) as i32;
        if mod_side(m) == 0 || meta.slot_id == SLOT_JEWEL {
            match f {
                FAM_FLAT_ES => flat_es += v,
                FAM_PCT_ES => inc_es += v,
                FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA => {
                    if meta.base_es == 0 && meta.base_ev == 0 && meta.base_ar == 0 {
                        inc_es += v;
                    } else {
                        if meta.base_es > 0 {
                            inc_es += v;
                        }
                        if meta.base_ev > 0 {
                            inc_ev += v;
                        }
                        if meta.base_ar > 0 {
                            inc_ar += v;
                        }
                    }
                }
                FAM_HYB_ES_FLAT => {
                    if meta.base_es == 0 && meta.base_ev == 0 && meta.base_ar == 0 {
                        inc_es += v;
                        flat_es += hybrid_es_flat_from_pct(v as u16);
                    } else {
                        if meta.base_es > 0 {
                            inc_es += v;
                            let est_es = if meta.base_ev > 0 || meta.base_ar > 0 {
                                (((v as u32) * 35 + 50) / 100) as i32
                            } else {
                                hybrid_es_flat_from_pct(v as u16)
                            };
                            flat_es += est_es;
                        }
                        if meta.base_ev > 0 {
                            inc_ev += v;
                            let est_ev = if meta.base_es > 0 || meta.base_ar > 0 {
                                (((v as u32) * 110 + 50) / 100) as i32
                            } else {
                                (((v as u32) * 195 + 50) / 100) as i32
                            };
                            flat_ev += est_ev;
                        }
                        if meta.base_ar > 0 {
                            inc_ar += v;
                            let est_ar = if meta.base_es > 0 || meta.base_ev > 0 {
                                (((v as u32) * 115 + 50) / 100) as i32
                            } else {
                                (((v as u32) * 210 + 50) / 100) as i32
                            };
                            flat_ar += est_ar;
                        }
                    }
                }
                FAM_FLAT_EV => flat_ev += v,
                FAM_PCT_EV => inc_ev += v,
                FAM_FLAT_AR => flat_ar += v,
                FAM_PCT_AR => inc_ar += v,
                FAM_PCT_AR_ES => {
                    inc_ar += v;
                    inc_es += v;
                }
                FAM_PCT_EV_ES => {
                    inc_ev += v;
                    inc_es += v;
                }
                FAM_PCT_AR_EV => {
                    inc_ar += v;
                    inc_ev += v;
                }
                FAM_PCT_AR_EV_ES => {
                    inc_ar += v;
                    inc_ev += v;
                    inc_es += v;
                }
                _ => {}
            }
        }
        if mod_side(m) == 1 && f == FAM_HORROR {
            has_horror = true;
        }
    }
    let per_rune = iron_rune_pct_per_socket(locked, has_horror, perfect_runes);
    let eff_iron_sockets = if meta.has_jewel_socket_rune {
        0
    } else {
        (meta.sockets.saturating_sub(st.eff_astrids_rune_sockets(meta))) as i32
    };
    let rune_inc = if locked || meta.has_jewel_socket_rune {
        0
    } else if st.astrid_socketed {
        eff_iron_sockets * per_rune
    } else {
        (eff_iron_sockets * per_rune).max(meta.actual_rune_es_inc)
    };

    let es = if meta.base_es > 0 {
        (((meta.base_es + flat_es) as f64) * (1.0 + ((inc_es + rune_inc) as f64) * 0.01) * q_mult)
            .round() as i32
    } else {
        flat_es + inc_es
    };
    let ev = if meta.base_ev > 0 {
        (((meta.base_ev + flat_ev) as f64) * (1.0 + ((inc_ev + rune_inc) as f64) * 0.01) * q_mult)
            .round() as i32
    } else {
        flat_ev + inc_ev
    };
    let ar = if meta.base_ar > 0 {
        (((meta.base_ar + flat_ar) as f64) * (1.0 + ((inc_ar + rune_inc) as f64) * 0.01) * q_mult)
            .round() as i32
    } else {
        flat_ar + inc_ar
    };
    (es, ev, ar)
}

#[inline]
pub fn projected_es(st: &CraftState, meta: &ItemMeta, perfect_runes: bool) -> i32 {
    projected_defences(st, meta, perfect_runes).0
}


/// General PoE2 1.0 crafting-base floor (in Divines) for uncorrupted, unfractured crafting bases:
/// - `Normal` & `Magic` bases: prefers `live_base_floor` from a warm Trade2 surface when present,
///   backed by structural `(slot_id, base_tier, ilvl, sockets, quality)` and Magic 1-mod chase floors.
/// - `Rare` bases: retains verified `live_base_floor` (`> 0.0`) whenever uncorrupted, unfractured,
///   uncrafted, and without a pending Forgemark veil (so sparse strata / GBDT fallbacks never drop
///   below the clean base salvage floor; `[Desec]` Chaos scrub cost is applied by the solver).
pub fn crafting_base_floor_d(st: &CraftState, meta: &ItemMeta, live_base_floor: f64) -> f64 {
    if st.is_chaos_cont()
        || meta.corrupted
        || meta.fractured_item
        || st.is_unique()
        || st.eff_astrids_rune_sockets(meta) > 0
        || (st.flags_union() & (FLG_FRAC | FLG_CRAFTED | FLG_FM_VEILED)) != 0
    {
        return 0.0;
    }
    if !(st.is_normal() || st.is_magic()) {
        return if live_base_floor.is_finite() && live_base_floor > 0.0 {
            (live_base_floor * 100.0).round() * 0.01
        } else {
            0.0
        };
    }

    let socks = meta.sockets.max(meta.actual_sockets);
    let q = meta.actual_quality.max(meta.quality);
    let ilvl = meta.ilvl;

    // When a live Trade2 base floor is provided (`> 0.0`), use it verbatim as the base-tier floor —
    // NEVER override a live Trade2 white-base floor with `.max(hardcoded base_tier_floor)`!
    let mut floor = if live_base_floor.is_finite() && live_base_floor > 0.0 {
        live_base_floor
    } else {
        let base_tier_floor: f64 = match meta.slot_id {
        SLOT_BODY => {
            if crate::base_items::is_top_tier_base(meta) && socks >= 3 {
                if q >= 28 && ilvl >= 79 {
                    8.0
                } else if q >= 25 && ilvl >= 79 {
                    5.0
                } else if ilvl >= 81 {
                    1.20
                } else if ilvl >= 79 {
                    0.60
                } else {
                    0.25
                }
            } else if socks >= 3 && q >= 24 && ilvl >= 79 {
                0.60
            } else if socks >= 2 && ilvl >= 82 && (meta.base_es >= 140 || meta.base_ev >= 350 || meta.base_ar >= 450) {
                0.15
            } else {
                0.0
            }
        }
        SLOT_BOOTS => {
            if socks >= 2 && ilvl >= 82 {
                if meta.base_es >= 68 {
                    0.35
                } else {
                    0.18
                }
            } else if socks >= 2 && ilvl >= 80 && meta.base_es >= 68 {
                0.15
            } else {
                0.0
            }
        }
        SLOT_GLOVES => {
            if socks >= 2 && ilvl >= 80 && (meta.base_es >= 48 || meta.base_ar >= 180 || meta.base_ev >= 140) {
                0.25
            } else if socks >= 2 && ilvl >= 80 {
                0.12
            } else {
                0.0
            }
        }
        SLOT_HELMET => {
            if socks >= 2 && ilvl >= 80 && meta.base_es >= 85 {
                0.30
            } else if socks >= 2 && ilvl >= 80 {
                0.15
            } else {
                0.0
            }
        }
        SLOT_FOCUS => {
            if socks >= 2 && ilvl >= 81 && meta.base_es >= 75 {
                0.40
            } else if ilvl >= 81 && meta.base_es >= 75 {
                0.15
            } else {
                0.0
            }
        }
        SLOT_AMULET => {
            if ilvl >= 82 && meta.extra_bonus[5] >= 10.0 {
                0.20
            } else if ilvl >= 75 && meta.extra_bonus[5] >= 10.0 {
                0.10
            } else if ilvl >= 82 {
                0.08
            } else {
                0.0
            }
        }
        SLOT_RING => {
            if meta.is_breach_ring && ilvl >= 82 {
                0.25
            } else if meta.is_breach_ring && ilvl >= 75 {
                0.12
            } else if meta.is_mnemonic_ring && ilvl >= 80 {
                0.25
            } else if ilvl >= 82 {
                0.06
            } else {
                0.0
            }
        }
        SLOT_BELT => {
            if meta.charm_slots >= 3 && ilvl >= 80 {
                0.50
            } else if ilvl >= 82 {
                0.08
            } else {
                0.0
            }
        }
        SLOT_CROSSBOW | SLOT_BOW | SLOT_SWORD | SLOT_QUARTERSTAFF | SLOT_SPEAR | SLOT_MACE => {
            if socks >= 3 && ilvl >= 81 {
                1.00
            } else if socks >= 2 && ilvl >= 81 {
                0.25
            } else if socks >= 2 && ilvl >= 78 {
                0.12
            } else if ilvl >= 82 {
                0.08
            } else {
                0.0
            }
        }
        SLOT_WAND | SLOT_SCEPTRE | SLOT_STAFF => {
            if socks >= 2 && ilvl >= 81 {
                0.25
            } else if ilvl >= 81 {
                0.12
            } else {
                0.0
            }
        }
        SLOT_QUIVER if ilvl >= 82 => 0.08,
        _ => 0.0,
        };
        base_tier_floor
    };

    // Magic 1-mod / 2-mod chase affix floors (e.g. +5 Proj Crossbow, 35% MS Boots, +3 Skill Amulet, +4 Minion Sceptre)
    if st.is_magic() && st.len >= 1 {
        let mut magic_chase = 0.0f64;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let f = mod_fam(m);
            let v = mod_val(m);
            match (meta.slot_id, f) {
                (SLOT_CROSSBOW | SLOT_BOW, FAM_PROJ_LVL) if v >= 5 && socks >= 2 => {
                    magic_chase = magic_chase.max(1.00);
                }
                (SLOT_CROSSBOW | SLOT_BOW, FAM_PROJ_LVL) if v >= 4 && socks >= 2 => {
                    magic_chase = magic_chase.max(0.45);
                }
                (SLOT_SWORD | SLOT_QUARTERSTAFF | SLOT_MACE, FAM_MELEE_LVL) if v >= 5 && socks >= 2 => {
                    magic_chase = magic_chase.max(1.00);
                }
                (SLOT_SWORD | SLOT_QUARTERSTAFF | SLOT_MACE, FAM_MELEE_LVL) if v >= 4 && socks >= 2 => {
                    magic_chase = magic_chase.max(0.45);
                }
                (SLOT_BOOTS, FAM_MS) if v >= 35 && socks >= 2 => {
                    magic_chase = magic_chase.max(0.80);
                }
                (SLOT_BOOTS, FAM_MS) if v >= 35 => {
                    magic_chase = magic_chase.max(0.25);
                }
                (SLOT_AMULET, FAM_SPELL_LVL | FAM_MINION | FAM_MELEE_LVL | FAM_PROJ_LVL) if v >= 3 => {
                    magic_chase = magic_chase.max(0.60);
                }
                (SLOT_SCEPTRE, FAM_MINION) if v >= 4 => {
                    magic_chase = magic_chase.max(0.80);
                }
                (SLOT_WAND | SLOT_STAFF, FAM_SPELL_LVL) if v >= 4 => {
                    magic_chase = magic_chase.max(0.60);
                }
                (SLOT_BODY, FAM_PCT_ES) if v >= 92 && socks >= 3 && crate::base_items::is_top_tier_base(meta) => {
                    magic_chase = magic_chase.max(1.50);
                }
                _ => {}
            }
        }
        floor = floor.max(magic_chase);
    }

    (floor * 100.0).round() * 0.01
}

#[cfg(test)]
mod wave4a_state_tests {
    use super::*;

    #[test]
    fn live_base_floor_takes_strict_precedence_over_hardcoded_fallback() {
        // 3S Q28 Vile Robe normally has a hardcoded 8.0d fallback when live_base_floor == 0.0.
        let st_normal = CraftState::empty().with_rarity(RARITY_NORMAL);
        let meta_vile = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 171,
            ilvl: 82,
            sockets: 3,
            actual_sockets: 3,
            quality: 28,
            actual_quality: 28,
            ..ItemMeta::default()
        };
        let fallback_only = crafting_base_floor_d(&st_normal, &meta_vile, 0.0);
        assert!(
            fallback_only >= 5.0,
            "offline fallback should still provide a floor when live_base_floor == 0.0, got {fallback_only}"
        );
        // When live Trade2 surface reports 1.75d (LOWER than 8.0d!), return 1.75d verbatim — NEVER .max(8.0)!
        let live_lower = crafting_base_floor_d(&st_normal, &meta_vile, 1.75);
        assert!(
            (live_lower - 1.75).abs() < 1e-9,
            "live_base_floor > 0.0 MUST be returned verbatim (expected 1.75d, got {live_lower}d)"
        );
        // And when live Trade2 surface reports 24.50d (HIGHER than 8.0d), return 24.50d verbatim!
        let live_higher = crafting_base_floor_d(&st_normal, &meta_vile, 24.50);
        assert!((live_higher - 24.50).abs() < 1e-9);
    }

    #[test]
    fn iron_rune_pct_constants_are_centralized_and_exact() {
        assert_eq!(iron_rune_pct_per_socket(false, false, false), GREATER_IRON_RUNE_PCT);
        assert_eq!(iron_rune_pct_per_socket(false, false, true), PERFECT_IRON_RUNE_PCT);
        assert_eq!(iron_rune_pct_per_socket(false, true, false), GREATER_IRON_RUNE_HORROR_PCT);
        assert_eq!(iron_rune_pct_per_socket(false, true, true), PERFECT_IRON_RUNE_HORROR_PCT);
        assert_eq!(iron_rune_pct_per_socket(true, true, true), 0);
        assert_eq!(GREATER_IRON_RUNE_PCT, 18);
        assert_eq!(PERFECT_IRON_RUNE_PCT, 20);
        assert_eq!(GREATER_IRON_RUNE_HORROR_PCT, 28);
        assert_eq!(PERFECT_IRON_RUNE_HORROR_PCT, 32);
    }

    #[test]
    fn normal_max_sockets_matches_poe2_1_0_artificer_orb_rules_and_projects_2s_body_armour() {
        assert_eq!(normal_max_sockets("Body Armour (STR)"), 2);
        assert_eq!(normal_max_sockets("Body Armour (INT)"), 2);
        assert_eq!(normal_max_sockets("Body Armour (STR/DEX/INT)"), 2);
        assert_eq!(normal_max_sockets("Bow"), 2);
        assert_eq!(normal_max_sockets("Crossbow"), 2);
        assert_eq!(normal_max_sockets("Quarterstaff"), 2);
        assert_eq!(normal_max_sockets("Staff"), 2);
        assert_eq!(normal_max_sockets("Talisman"), 2);
        assert_eq!(normal_max_sockets("Two-Hand Sword"), 2);
        assert_eq!(normal_max_sockets("Two-Hand Mace"), 2);
        assert_eq!(normal_max_sockets("Two-Hand Axe"), 2);

        assert_eq!(normal_max_sockets("Helmet (INT)"), 1);
        assert_eq!(normal_max_sockets("Gloves (STR)"), 1);
        assert_eq!(normal_max_sockets("Boots (DEX)"), 1);
        assert_eq!(normal_max_sockets("Focus"), 1);
        assert_eq!(normal_max_sockets("Tower Shield"), 1);
        assert_eq!(normal_max_sockets("Targe"), 1);
        assert_eq!(normal_max_sockets("Buckler"), 1);
        assert_eq!(normal_max_sockets("Wand"), 1);
        assert_eq!(normal_max_sockets("Sceptre"), 1);
        assert_eq!(normal_max_sockets("One-Hand Mace"), 1);

        assert_eq!(normal_max_sockets("Ring"), 0);
        assert_eq!(normal_max_sockets("Amulet"), 0);
        assert_eq!(normal_max_sockets("Belt"), 0);
        assert_eq!(normal_max_sockets("Quiver"), 0);
        assert_eq!(normal_max_sockets("Sapphire Jewel"), 0);

        // 0S Q0 Body Armour (no `Sockets:` line) must project 2 normal sockets via Artificer's Orb,
        // matching an explicit `Sockets: S S` Body Armour in projected defences & rune count.
        let pdb = crate::Poe2Db::empty();
        let body_0s = "\
Item Class: Body Armours
Rarity: Rare
Titan Shell
Warlord Cuirass
--------
Armour: 1620 (augmented)
--------
Item Level: 82
--------
+180 to Armour
105% increased Armour
+38% to Fire Resistance";
        let body_2s = body_0s.replace(
            "Item Level: 82",
            "Sockets: S S\n--------\nItem Level: 82",
        );
        let parsed_0s = crate::parse_poe2_item(body_0s, &pdb).expect("parse 0S body");
        let parsed_2s = crate::parse_poe2_item(&body_2s, &pdb).expect("parse 2S body");
        let (st_0s, meta_0s) = crate::state_from_parsed(&parsed_0s);
        let (st_2s, meta_2s) = crate::state_from_parsed(&parsed_2s);

        assert_eq!(meta_0s.actual_sockets, 0);
        assert_eq!(meta_0s.sockets, 2, "0S Body Armour must project 2 normal sockets");
        assert_eq!(meta_2s.sockets, 2);
        assert_eq!(
            projected_defences(&st_0s, &meta_0s, false),
            projected_defences(&st_2s, &meta_2s, false),
            "0S and 2S Body Armour must project identical Q20 + 2x Greater Iron Armour"
        );
        assert_eq!(
            projected_defences(&st_0s, &meta_0s, true),
            projected_defences(&st_2s, &meta_2s, true),
            "0S and 2S Body Armour must project identical Q20 + 2x Perfect Iron Armour"
        );

        let prices = crate::SolverPrices::test_fixture();
        let fc_0s = compute_finishing_cost(&meta_0s, &prices);
        assert_eq!(fc_0s.missing_sockets, 2, "0S Body Armour needs 2x Artificer's Orb");
        assert_eq!(fc_0s.missing_iron_runes, 2, "0S Body Armour needs 2x Greater Iron Rune");
        assert_eq!(fc_0s.missing_quality, 20, "Q0 Body Armour needs 20x Armourer's Scrap");
        assert!(fc_0s.socket_cost_div > 0.0);
        assert!(fc_0s.rune_cost_div > 0.0);
    }
}
