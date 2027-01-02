//! Turning an item into a Trade2 search.

use super::*;
use std::borrow::Cow;

/// Verified PoE2 1.0 GGG Trade2 `/api/trade2/data/filters` `type_filters.category` option IDs.
pub const VALID_TRADE2_CATEGORIES: &[&str] = &[
    "weapon",
    "weapon.onemelee",
    "weapon.unarmed",
    "weapon.claw",
    "weapon.dagger",
    "weapon.onesword",
    "weapon.oneaxe",
    "weapon.onemace",
    "weapon.spear",
    "weapon.flail",
    "weapon.twomelee",
    "weapon.twosword",
    "weapon.twoaxe",
    "weapon.twomace",
    "weapon.warstaff",
    "weapon.talisman",
    "weapon.ranged",
    "weapon.bow",
    "weapon.crossbow",
    "weapon.caster",
    "weapon.wand",
    "weapon.sceptre",
    "weapon.staff",
    "weapon.rod",
    "weapon.trap",
    "armour",
    "armour.helmet",
    "armour.chest",
    "armour.gloves",
    "armour.boots",
    "armour.quiver",
    "armour.shield",
    "armour.towershield",
    "armour.targe",
    "armour.crestshield",
    "armour.focus",
    "armour.buckler",
    "accessory",
    "accessory.amulet",
    "accessory.belt",
    "accessory.ring",
    "jewel",
    "flask",
    "flask.life",
    "flask.mana",
    "flask.charm",
];

/// Map a PoE2 solver `slot_key` (or PoE2 `Item Class` name) to its exact GGG Trade2
/// `type_filters.category.option` string verified against `/api/trade2/data/filters`.
pub fn slot_key_to_trade2_category(slot_key: &str) -> Option<&'static str> {
    let norm = slot_key
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let s = norm.as_str();
    if s.is_empty() {
        return None;
    }

    // Armour (specific shield/offhand subclasses before generic "shield")
    if s.starts_with("boots") {
        Some("armour.boots")
    } else if s.starts_with("gloves") {
        Some("armour.gloves")
    } else if s.starts_with("helmet") {
        Some("armour.helmet")
    } else if s.starts_with("body") || s.starts_with("chest") {
        Some("armour.chest")
    } else if s.starts_with("focus") || s == "foci" {
        Some("armour.focus")
    } else if s.starts_with("tower shield") {
        Some("armour.towershield")
    } else if s.starts_with("crest shield") {
        Some("armour.crestshield")
    } else if s.starts_with("targe") {
        Some("armour.targe")
    } else if s.starts_with("buckler") {
        Some("armour.buckler")
    } else if s.starts_with("shield") {
        Some("armour.shield")
    } else if s.starts_with("quiver") {
        Some("armour.quiver")
    // Accessories
    } else if s.starts_with("ring") {
        Some("accessory.ring")
    } else if s.starts_with("amulet") {
        Some("accessory.amulet")
    } else if s.starts_with("belt") {
        Some("accessory.belt")
    // Weapons (Quarterstaff before Staff; Crossbow before Bow)
    } else if s.starts_with("wand") {
        Some("weapon.wand")
    } else if s.starts_with("sceptre") {
        Some("weapon.sceptre")
    } else if s.starts_with("quarterstaff") || s.starts_with("quarterstaves") {
        Some("weapon.warstaff")
    } else if s.starts_with("staff") || s.starts_with("staves") {
        Some("weapon.staff")
    } else if s.starts_with("crossbow") {
        Some("weapon.crossbow")
    } else if s.starts_with("bow") {
        Some("weapon.bow")
    } else if s.starts_with("spear") {
        Some("weapon.spear")
    } else if s.starts_with("talisman") {
        Some("weapon.talisman")
    } else if s.starts_with("dagger") {
        Some("weapon.dagger")
    } else if s.starts_with("claw") {
        Some("weapon.claw")
    } else if s.starts_with("flail") {
        Some("weapon.flail")
    } else if s.starts_with("trap") {
        Some("weapon.trap")
    } else if s.starts_with("fishing rod") {
        Some("weapon.rod")
    } else if s.starts_with("one hand sword") || s.starts_with("one handed sword") {
        Some("weapon.onesword")
    } else if s.starts_with("two hand sword") || s.starts_with("two handed sword") {
        Some("weapon.twosword")
    } else if s.starts_with("one hand axe") || s.starts_with("one handed axe") {
        Some("weapon.oneaxe")
    } else if s.starts_with("two hand axe") || s.starts_with("two handed axe") {
        Some("weapon.twoaxe")
    } else if s.starts_with("one hand mace")
        || s.starts_with("one handed mace")
        || s == "mace"
        || s == "maces"
    {
        Some("weapon.onemace")
    } else if s.starts_with("two hand mace")
        || s.starts_with("two handed mace")
        || s.starts_with("greathammer")
        || s.starts_with("great hammer")
    {
        Some("weapon.twomace")
    // Jewels (Sapphire/Ruby/Emerald Jewel, Time-Lost Sapphire/Ruby/Emerald/Diamond, Jewel)
    } else if s.contains("jewel") || s.contains("time-lost") || s.contains("time lost") {
        Some("jewel")
    // Flasks & Charms
    } else if s.starts_with("life flask") {
        Some("flask.life")
    } else if s.starts_with("mana flask") {
        Some("flask.mana")
    } else if s.starts_with("charm") {
        Some("flask.charm")
    } else {
        None
    }
}

fn first_number_in_mod(line: &str) -> Option<f64> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = line[start..i].parse::<f64>() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

/// Split a compound modifier string (e.g. multi-line hybrid mods or Alloy templates like
/// `"(15—20)% increased Physical Damage+(7—10) to all Attributes"`) into individual stat clauses
/// so each stat matcher extracts ONLY its own clause's numeric value.
pub fn split_mod_clauses(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in raw.split('\n') {
        for part in line.split(" + ") {
            let bytes = part.as_bytes();
            let mut start = 0usize;
            for i in 1..bytes.len() {
                if bytes[i] == b'+' {
                    let prev = bytes[i - 1];
                    // Split right before `+` when glued onto a preceding clause (e.g. `Damage+(7—10)` or `)+(`)
                    if prev.is_ascii_alphabetic() || prev == b')' || prev == b'%' {
                        let seg = part[start..i].trim();
                        if !seg.is_empty() {
                            out.push(seg);
                        }
                        start = i;
                    }
                }
            }
            let tail = part[start..].trim();
            if !tail.is_empty() {
                out.push(tail);
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum StatFamily {
    MinionLvl = 0,
    MeleeLvl,
    SpellLvl,
    LightSpellLvl,
    FireSpellLvl,
    ColdSpellLvl,
    ChaosSpellLvl,
    PhysSpellLvl,
    ProjLvl,
    AttackLvl,
    Horror,
    MaxQuality20,
    MoveSpeed,
    Spirit,
    PctSpirit,
    PctMaxEs,
    ArmourToEle,
    LocalCritChance,
    AttackSpeed,
    SpellDmg,
    EleAtkDmg,
    ChaosDmg,
    SpellCritChance,
    SpellCritDmg,
    AtkCritChance,
    AtkCritDmg,
    FlatCritDmg,
    CritChance,
    CritDmg,
    MinionDmg,
    MinionDmgRecent,
    MinionLife,
    MinionSpeed,
    MinionCritChance,
    MinionCritDmg,
    MinionAllRes,
    CastSpeed,
    ManaEff,
    MoreSpellDmg,
    Rarity,
    RingSingleStr,
    RingSingleDex,
    RingSingleInt,
    Life,
    ChaosRes,
    EleRes,
    Attrs,
}

const STAT_FAMILY_COUNT: usize = 47;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatArchetype {
    Neutral,
    Attack,
    Caster,
}

fn family_archetype(family: StatFamily) -> StatArchetype {
    match family {
        StatFamily::MeleeLvl
        | StatFamily::ProjLvl
        | StatFamily::AttackLvl
        | StatFamily::EleAtkDmg
        | StatFamily::AttackSpeed
        | StatFamily::AtkCritChance
        | StatFamily::AtkCritDmg
        | StatFamily::LocalCritChance => StatArchetype::Attack,
        StatFamily::SpellLvl
        | StatFamily::LightSpellLvl
        | StatFamily::FireSpellLvl
        | StatFamily::ColdSpellLvl
        | StatFamily::ChaosSpellLvl
        | StatFamily::PhysSpellLvl
        | StatFamily::SpellDmg
        | StatFamily::ChaosDmg
        | StatFamily::CastSpeed
        | StatFamily::SpellCritChance
        | StatFamily::SpellCritDmg
        | StatFamily::MoreSpellDmg
        | StatFamily::ManaEff => StatArchetype::Caster,
        _ => StatArchetype::Neutral,
    }
}

fn stat_id_archetype(stat_id: &str) -> StatArchetype {
    let norm: Cow<'_, str> = if let Some(rest) = stat_id.strip_prefix("desecrated.") {
        Cow::Owned(format!("explicit.{rest}"))
    } else {
        Cow::Borrowed(stat_id)
    };
    match norm.as_ref() {
        STAT_MELEE_LVL_EXP
        | STAT_PROJ_LVL_EXP
        | STAT_ATTACK_LVL_EXP
        | STAT_ELE_ATK_DMG_EXP
        | STAT_ATK_SPEED_EXP
        | STAT_ATK_CRIT_CHANCE_EXP
        | STAT_ATK_CRIT_DMG_EXP
        | STAT_WEAPON_LOCAL_CRIT_CHANCE_EXP
        | STAT_LOCAL_CRIT_CHANCE_EXP
        | STAT_PHYS_DMG_EXP => StatArchetype::Attack,
        STAT_SPELL_LVL_EXP
        | STAT_LIGHTNING_SPELL_LVL_EXP
        | STAT_FIRE_SPELL_LVL_EXP
        | STAT_COLD_SPELL_LVL_EXP
        | STAT_CHAOS_SPELL_LVL_EXP
        | STAT_PHYS_SPELL_LVL_EXP
        | STAT_SPELL_DMG_EXP
        | STAT_CHAOS_DMG_EXP
        | STAT_CAST_SPEED_EXP
        | STAT_SPELL_CRIT_CHANCE_EXP
        | STAT_SPELL_CRIT_DMG_EXP
        | STAT_MANA_EFF_EXP => StatArchetype::Caster,
        id if STAT_MORE_SPELL_DMG_IDS.contains(&id) => StatArchetype::Caster,
        _ => StatArchetype::Neutral,
    }
}

fn is_pure_attack_slot(slot_key: &str) -> bool {
    matches!(
        slot_key_to_trade2_category(slot_key),
        Some(
            "weapon.bow"
                | "weapon.crossbow"
                | "weapon.onesword"
                | "weapon.twosword"
                | "weapon.oneaxe"
                | "weapon.twoaxe"
                | "weapon.onemace"
                | "weapon.twomace"
                | "weapon.spear"
                | "weapon.warstaff"
                | "weapon.claw"
                | "weapon.flail"
                | "armour.quiver"
        )
    )
}

fn is_pure_caster_slot(slot_key: &str) -> bool {
    matches!(
        slot_key_to_trade2_category(slot_key),
        Some("weapon.wand" | "weapon.staff" | "armour.focus")
    )
}

fn is_martial_weapon_slot(slot_key: &str) -> bool {
    matches!(
        slot_key_to_trade2_category(slot_key),
        Some(
            "weapon.bow"
                | "weapon.crossbow"
                | "weapon.onesword"
                | "weapon.twosword"
                | "weapon.oneaxe"
                | "weapon.twoaxe"
                | "weapon.onemace"
                | "weapon.twomace"
                | "weapon.spear"
                | "weapon.warstaff"
                | "weapon.claw"
                | "weapon.flail"
                | "weapon.dagger"
                | "weapon.talisman"
        )
    )
}

fn is_one_hand_or_compact_weapon_slot(slot_key: &str) -> bool {
    matches!(
        slot_key_to_trade2_category(slot_key),
        Some(
            "weapon.dagger"
                | "weapon.spear"
                | "weapon.onemace"
                | "weapon.onesword"
                | "weapon.oneaxe"
                | "weapon.claw"
                | "weapon.flail"
                | "weapon.talisman"
        )
    )
}

/// Prune mutually-exclusive attack-damage vs spell/chaos-caster Trade2 stat filters so hybrid
/// items do not force contradictory mods onto the same query and return 0 listings.
pub fn prune_conflicting_stat_filters(
    filters: Vec<serde_json::Value>,
    slot_key: &str,
    total_dps: f64,
) -> Vec<serde_json::Value> {
    let mut atk_count = 0usize;
    let mut cast_count = 0usize;
    let mut first_atk: Option<usize> = None;
    let mut first_cast: Option<usize> = None;

    for (idx, f) in filters.iter().enumerate() {
        let Some(id) = f.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        match stat_id_archetype(id) {
            StatArchetype::Attack => {
                atk_count += 1;
                first_atk.get_or_insert(idx);
            }
            StatArchetype::Caster => {
                cast_count += 1;
                first_cast.get_or_insert(idx);
            }
            StatArchetype::Neutral => {}
        }
    }

    if atk_count == 0 || cast_count == 0 {
        return filters;
    }

    let drop_arch = if is_pure_attack_slot(slot_key)
        || (total_dps >= 150.0 && !is_pure_caster_slot(slot_key))
    {
        StatArchetype::Caster
    } else if is_pure_caster_slot(slot_key) {
        StatArchetype::Attack
    } else if atk_count > cast_count {
        StatArchetype::Caster
    } else if cast_count > atk_count {
        StatArchetype::Attack
    } else if first_atk.unwrap_or(usize::MAX) <= first_cast.unwrap_or(usize::MAX) {
        StatArchetype::Caster
    } else {
        StatArchetype::Attack
    };

    filters
        .into_iter()
        .filter(|f| {
            f.get("id")
                .and_then(|v| v.as_str())
                .map(stat_id_archetype)
                != Some(drop_arch)
        })
        .collect()
}

#[derive(Clone, Copy)]
struct StatFilterSpec {
    family: StatFamily,
    base_priority: f64,
    threshold: f64,
    scale: f64,
    min_floor: u64,
    stat_id: &'static str,
    prefix: &'static str,
    suffix: &'static str,
}

/// Ordered baseline Trade2 stat filter candidates (Tier 1: +Gem Skills, Tier 2: chase/speed/crit/
/// damage/armour-to-ele/minion, Tier 3: T1 ring single-attr + core Life / Resists / Attributes).
/// Exact order breaks ties when `mod_factors` is empty.
const STAT_FILTER_SPECS: &[StatFilterSpec] = &[
    StatFilterSpec { family: StatFamily::MinionLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_MINION_LVL_EXP, prefix: "+", suffix: " Minion" },
    StatFilterSpec { family: StatFamily::MeleeLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_MELEE_LVL_EXP, prefix: "+", suffix: " Melee" },
    StatFilterSpec { family: StatFamily::SpellLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_SPELL_LVL_EXP, prefix: "+", suffix: " Spell" },
    StatFilterSpec { family: StatFamily::LightSpellLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_LIGHTNING_SPELL_LVL_EXP, prefix: "+", suffix: " LightSpell" },
    StatFilterSpec { family: StatFamily::FireSpellLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_FIRE_SPELL_LVL_EXP, prefix: "+", suffix: " FireSpell" },
    StatFilterSpec { family: StatFamily::ColdSpellLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_COLD_SPELL_LVL_EXP, prefix: "+", suffix: " ColdSpell" },
    StatFilterSpec { family: StatFamily::ChaosSpellLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_CHAOS_SPELL_LVL_EXP, prefix: "+", suffix: " ChaosSpell" },
    StatFilterSpec { family: StatFamily::PhysSpellLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_PHYS_SPELL_LVL_EXP, prefix: "+", suffix: " PhysSpell" },
    StatFilterSpec { family: StatFamily::ProjLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_PROJ_LVL_EXP, prefix: "+", suffix: " Proj" },
    StatFilterSpec { family: StatFamily::AttackLvl, base_priority: 100.0, threshold: 1.0, scale: 1.0, min_floor: 0, stat_id: STAT_ATTACK_LVL_EXP, prefix: "+", suffix: " Attack" },
    StatFilterSpec { family: StatFamily::Horror, base_priority: 86.0, threshold: 50.0, scale: 1.0, min_floor: 50, stat_id: STAT_HORROR_CRAFT, prefix: "Horror>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MaxQuality20, base_priority: 86.0, threshold: 15.0, scale: 1.0, min_floor: 15, stat_id: STAT_MAX_QUALITY_CRAFT, prefix: "MaxQ>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MoveSpeed, base_priority: 75.0, threshold: 20.0, scale: 1.0, min_floor: 0, stat_id: STAT_MOVEMENT_SPEED, prefix: "", suffix: "% MS" },
    StatFilterSpec { family: StatFamily::Spirit, base_priority: 75.0, threshold: 30.0, scale: 1.0, min_floor: 0, stat_id: STAT_SPIRIT_EXP, prefix: "Spirit>=", suffix: "" },
    StatFilterSpec { family: StatFamily::PctSpirit, base_priority: 72.0, threshold: 25.0, scale: 0.85, min_floor: 0, stat_id: STAT_PCT_SPIRIT_EXP, prefix: "Spirit%>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::PctMaxEs, base_priority: 72.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_PCT_MAX_ES_EXP, prefix: "%MaxES>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::ArmourToEle, base_priority: 72.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_ARMOUR_TO_ELE_EXP, prefix: "ArToEle>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::LocalCritChance, base_priority: 72.0, threshold: 2.0, scale: 0.85, min_floor: 1, stat_id: STAT_LOCAL_CRIT_CHANCE_EXP, prefix: "Crit+>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::AttackSpeed, base_priority: 70.0, threshold: 12.0, scale: 0.85, min_floor: 0, stat_id: STAT_ATK_SPEED_EXP, prefix: "AtkSpd>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::CastSpeed, base_priority: 70.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_CAST_SPEED_EXP, prefix: "CastSpd>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::SpellDmg, base_priority: 68.0, threshold: 40.0, scale: 0.85, min_floor: 0, stat_id: STAT_SPELL_DMG_EXP, prefix: "SpellDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::EleAtkDmg, base_priority: 68.0, threshold: 35.0, scale: 0.85, min_floor: 0, stat_id: STAT_ELE_ATK_DMG_EXP, prefix: "EleAtk>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::ChaosDmg, base_priority: 66.0, threshold: 35.0, scale: 0.85, min_floor: 0, stat_id: STAT_CHAOS_DMG_EXP, prefix: "ChaosDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::SpellCritChance, base_priority: 68.0, threshold: 45.0, scale: 0.85, min_floor: 0, stat_id: STAT_SPELL_CRIT_CHANCE_EXP, prefix: "SpellCrit>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::SpellCritDmg, base_priority: 68.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_SPELL_CRIT_DMG_EXP, prefix: "SpellCritDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::AtkCritChance, base_priority: 68.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_ATK_CRIT_CHANCE_EXP, prefix: "AtkCrit>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::AtkCritDmg, base_priority: 68.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_ATK_CRIT_DMG_EXP, prefix: "AtkCritDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::FlatCritDmg, base_priority: 66.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_FLAT_CRIT_DMG_EXP, prefix: "CritMulti>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::CritChance, base_priority: 64.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_CRIT_CHANCE_EXP, prefix: "Crit>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::CritDmg, base_priority: 64.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_CRIT_DMG_EXP, prefix: "CritDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionDmg, base_priority: 68.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_DMG_EXP, prefix: "MinionDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionDmgRecent, base_priority: 68.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_DMG_RECENT_EXP, prefix: "MinionDmgRec>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionLife, base_priority: 65.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_LIFE_EXP, prefix: "MinionLife>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionSpeed, base_priority: 65.0, threshold: 6.0, scale: 0.80, min_floor: 1, stat_id: STAT_MINION_SPEED_EXP, prefix: "MinionSpd>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionCritChance, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_CRIT_CHANCE_EXP, prefix: "MinionCrit>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionCritDmg, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_CRIT_DMG_EXP, prefix: "MinionCritDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionAllRes, base_priority: 65.0, threshold: 10.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_ALL_RES_EXP, prefix: "MinionRes>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::ManaEff, base_priority: 65.0, threshold: 10.0, scale: 0.85, min_floor: 0, stat_id: STAT_MANA_EFF_EXP, prefix: "ManaEff>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MoreSpellDmg, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: "", prefix: "MoreSpell>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::Rarity, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_RARITY_EXP, prefix: "Rarity>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::RingSingleStr, base_priority: 62.0, threshold: 27.0, scale: 0.85, min_floor: 0, stat_id: STAT_STR_PSEUDO, prefix: "Str>=", suffix: "" },
    StatFilterSpec { family: StatFamily::RingSingleDex, base_priority: 62.0, threshold: 27.0, scale: 0.85, min_floor: 0, stat_id: STAT_DEX_PSEUDO, prefix: "Dex>=", suffix: "" },
    StatFilterSpec { family: StatFamily::RingSingleInt, base_priority: 62.0, threshold: 27.0, scale: 0.85, min_floor: 0, stat_id: STAT_INT_PSEUDO, prefix: "Int>=", suffix: "" },
    StatFilterSpec { family: StatFamily::Life, base_priority: 45.0, threshold: 70.0, scale: 0.80, min_floor: 0, stat_id: STAT_LIFE, prefix: "Life>=", suffix: "" },
    StatFilterSpec { family: StatFamily::ChaosRes, base_priority: 45.0, threshold: 15.0, scale: 0.80, min_floor: 0, stat_id: STAT_CHAOS_RES, prefix: "ChaosRes>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::EleRes, base_priority: 45.0, threshold: 25.0, scale: 0.80, min_floor: 0, stat_id: STAT_ELE_RES, prefix: "EleRes>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::Attrs, base_priority: 45.0, threshold: 20.0, scale: 0.80, min_floor: 0, stat_id: STAT_ATTRS, prefix: "Attr>=", suffix: "" },
];

const SKILL_LEVEL_RULES: &[(&str, StatFamily)] = &[
    ("level of all minion skills", StatFamily::MinionLvl),
    ("level of all melee skills", StatFamily::MeleeLvl),
    ("level of all spell skills", StatFamily::SpellLvl),
    ("level of all projectile skills", StatFamily::ProjLvl),
    ("level of all attack skills", StatFamily::AttackLvl),
    ("level of all lightning spell skills", StatFamily::LightSpellLvl),
    ("level of all fire spell skills", StatFamily::FireSpellLvl),
    ("level of all cold spell skills", StatFamily::ColdSpellLvl),
    ("level of all chaos spell skills", StatFamily::ChaosSpellLvl),
    ("level of all physical spell skills", StatFamily::PhysSpellLvl),
];

const MINION_MOD_RULES: &[(&str, StatFamily)] = &[
    ("increased maximum life", StatFamily::MinionLife),
    ("critical hit chance", StatFamily::MinionCritChance),
    ("critical damage bonus", StatFamily::MinionCritDmg),
    ("attack and cast speed", StatFamily::MinionSpeed),
    ("to all elemental resistances", StatFamily::MinionAllRes),
];

fn json_option(option: &str) -> serde_json::Value {
    serde_json::json!({ "option": option })
}

fn json_min(min: u64) -> serde_json::Value {
    serde_json::json!({ "min": min })
}

fn json_stat_min(id: &str, min_v: u64) -> serde_json::Value {
    serde_json::json!({ "id": id, "value": { "min": min_v } })
}

fn insert_filter_section(
    filters_obj: &mut serde_json::Map<String, serde_json::Value>,
    section_key: &str,
    section: serde_json::Map<String, serde_json::Value>,
) {
    if !section.is_empty() {
        filters_obj.insert(
            section_key.to_string(),
            serde_json::json!({ "filters": section }),
        );
    }
}

struct ExtractedStatTotals {
    totals: [f64; STAT_FAMILY_COUNT],
    all_desecrated: [bool; STAT_FAMILY_COUNT],
    rarity_exp: f64,
    rarity_imp: f64,
    spirit_exp: f64,
    spirit_imp: f64,
    has_phys_weapon_mod: bool,
    has_flat_ele_weapon_mod: bool,
}

fn resolve_stat_id(base_id: &'static str, is_desecrated: bool) -> Cow<'static, str> {
    if is_desecrated && let Some(suffix) = base_id.strip_prefix("explicit.") {
        Cow::Owned(format!("desecrated.{suffix}"))
    } else {
        Cow::Borrowed(base_id)
    }
}

/// Extract stat totals per [`StatFamily`], per-family desecrated status, implicit/explicit splits,
/// and weapon profile.
fn extract_stat_family_totals(input: &LiveCompQueryInput) -> ExtractedStatTotals {
    let mut totals = [0.0f64; STAT_FAMILY_COUNT];
    let mut matched_desec = [false; STAT_FAMILY_COUNT];
    let mut matched_non_desec = [false; STAT_FAMILY_COUNT];
    let mut rarity_exp = 0.0f64;
    let mut rarity_imp = 0.0f64;
    let mut spirit_exp = 0.0f64;
    let mut spirit_imp = 0.0f64;
    let mut has_phys_weapon_mod = false;
    let mut has_flat_ele_weapon_mod = false;
    let is_focus = input.slot_key.to_ascii_lowercase().starts_with("focus");
    let is_ring = slot_key_to_trade2_category(&input.slot_key) == Some("accessory.ring");

    let mut record_desec = |fam: StatFamily, is_desec: bool| {
        if is_desec {
            matched_desec[fam as usize] = true;
        } else {
            matched_non_desec[fam as usize] = true;
        }
    };

    if input.has_horror {
        totals[StatFamily::Horror as usize] = totals[StatFamily::Horror as usize].max(60.0);
    }
    if input.has_max_quality_20 {
        totals[StatFamily::MaxQuality20 as usize] =
            totals[StatFamily::MaxQuality20 as usize].max(20.0);
    }

    for raw_mod in &input.mods {
        let raw_low = raw_mod.to_ascii_lowercase();
        let raw_has_desec = raw_low.contains("(desecrated)");
        let raw_has_imp = raw_low.contains("(implicit)");
        for clause in split_mod_clauses(raw_mod) {
            let low = clause.to_ascii_lowercase();
            let val = first_number_in_mod(&low).unwrap_or(0.0);
            if val <= 0.0 {
                continue;
            }
            let is_clause_desec = raw_has_desec || low.contains("(desecrated)");
            let is_clause_imp = raw_has_imp || low.contains("(implicit)");
            if (low.contains("increased physical damage")
                || (low.contains("adds") && low.contains("physical damage")))
                && !low.contains("minion")
            {
                has_phys_weapon_mod = true;
            }
            if low.contains("adds")
                && (low.contains("fire damage")
                    || low.contains("cold damage")
                    || low.contains("lightning damage"))
                && !low.contains("spells")
            {
                has_flat_ele_weapon_mod = true;
            }

            if let Some(&(_, fam)) = SKILL_LEVEL_RULES
                .iter()
                .find(|&&(needle, _)| low.contains(needle))
            {
                let slot = &mut totals[fam as usize];
                *slot = slot.max(val);
                let is_desec = is_clause_desec || (fam == StatFamily::MinionLvl && is_focus);
                record_desec(fam, is_desec);
            } else if low.contains("effect of socketed augment") {
                totals[StatFamily::Horror as usize] = totals[StatFamily::Horror as usize].max(val);
            } else if low.contains("to maximum quality") {
                totals[StatFamily::MaxQuality20 as usize] =
                    totals[StatFamily::MaxQuality20 as usize].max(val);
            } else if low.contains("increased maximum energy shield")
                && !low.contains("radius")
                && !low.contains("bonded:")
            {
                totals[StatFamily::PctMaxEs as usize] += val;
                record_desec(StatFamily::PctMaxEs, is_clause_desec);
            } else if low.contains("minions deal")
                && low.contains("increased damage")
                && low.contains("hit recently")
            {
                totals[StatFamily::MinionDmgRecent as usize] += val;
                record_desec(StatFamily::MinionDmgRecent, is_clause_desec);
            } else if low.contains("minions deal")
                && low.contains("increased damage")
                && !low.contains("command skills")
                && !low.contains("per ")
                && !low.contains("radius")
                && !low.contains("bonded:")
            {
                totals[StatFamily::MinionDmg as usize] += val;
                record_desec(StatFamily::MinionDmg, is_clause_desec);
            } else if low.contains("minions have")
                && let Some(&(_, fam)) = MINION_MOD_RULES
                    .iter()
                    .find(|&&(needle, _)| low.contains(needle))
            {
                totals[fam as usize] += val;
                record_desec(fam, is_clause_desec);
            } else if low.contains("of armour also applies to elemental damage") {
                totals[StatFamily::ArmourToEle as usize] += val;
                record_desec(StatFamily::ArmourToEle, is_clause_desec);
            } else if low.contains("increased spell damage")
                && !low.contains("per ")
                && !low.contains("triggered")
            {
                totals[StatFamily::SpellDmg as usize] += val;
                record_desec(StatFamily::SpellDmg, is_clause_desec);
            } else if low.contains("increased elemental damage with attacks") {
                totals[StatFamily::EleAtkDmg as usize] += val;
                record_desec(StatFamily::EleAtkDmg, is_clause_desec);
            } else if low.contains("increased chaos damage")
                && !low.contains("minion")
                && !low.contains("per ")
            {
                totals[StatFamily::ChaosDmg as usize] += val;
                record_desec(StatFamily::ChaosDmg, is_clause_desec);
            } else if low.contains("increased attack speed")
                && !low.contains("minions")
                && !low.contains("allies")
                && !low.contains("companion")
            {
                totals[StatFamily::AttackSpeed as usize] += val;
                record_desec(StatFamily::AttackSpeed, is_clause_desec);
            } else if low.contains("increased cast speed")
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::CastSpeed as usize] += val;
                record_desec(StatFamily::CastSpeed, is_clause_desec);
            } else if low.contains("increased critical hit chance for spells") {
                totals[StatFamily::SpellCritChance as usize] += val;
                record_desec(StatFamily::SpellCritChance, is_clause_desec);
            } else if low.contains("increased critical spell damage bonus")
                || low.contains("critical damage bonus for spells")
            {
                totals[StatFamily::SpellCritDmg as usize] += val;
                record_desec(StatFamily::SpellCritDmg, is_clause_desec);
            } else if low.contains("increased critical hit chance for attack") {
                totals[StatFamily::AtkCritChance as usize] += val;
                record_desec(StatFamily::AtkCritChance, is_clause_desec);
            } else if low.contains("critical damage bonus for attack") {
                totals[StatFamily::AtkCritDmg as usize] += val;
                record_desec(StatFamily::AtkCritDmg, is_clause_desec);
            } else if low.contains("to critical hit chance")
                && !low.contains("spell")
                && !low.contains("thorns")
                && !low.contains("unarmed")
            {
                totals[StatFamily::LocalCritChance as usize] += val;
                record_desec(StatFamily::LocalCritChance, is_clause_desec);
            } else if low.contains("to critical damage bonus") && !low.contains("no critical") {
                totals[StatFamily::FlatCritDmg as usize] += val;
                record_desec(StatFamily::FlatCritDmg, is_clause_desec);
            } else if low.contains("increased critical hit chance")
                && !low.contains("minions")
                && !low.contains("allies")
                && !low.contains("monsters")
                && !low.contains("hazard")
            {
                totals[StatFamily::CritChance as usize] += val;
                record_desec(StatFamily::CritChance, is_clause_desec);
            } else if low.contains("increased critical damage bonus")
                && !low.contains("minions")
                && !low.contains("allies")
                && !low.contains("monsters")
                && !low.contains("hazard")
            {
                totals[StatFamily::CritDmg as usize] += val;
                record_desec(StatFamily::CritDmg, is_clause_desec);
            } else if low.contains("increased mana cost efficiency")
                && !low.contains("curses")
                && !low.contains("totems")
            {
                totals[StatFamily::ManaEff as usize] += val;
                record_desec(StatFamily::ManaEff, is_clause_desec);
            } else if low.contains("more spell damage")
                && !low.contains("cost life")
                && !low.contains("parried")
            {
                totals[StatFamily::MoreSpellDmg as usize] += val;
                record_desec(StatFamily::MoreSpellDmg, is_clause_desec);
            } else if low.contains("increased movement speed") && !low.contains("minions") {
                let slot = &mut totals[StatFamily::MoveSpeed as usize];
                *slot = slot.max(val);
            } else if low.contains("increased spirit") && !low.contains("reservation") {
                totals[StatFamily::PctSpirit as usize] += val;
                record_desec(StatFamily::PctSpirit, is_clause_desec);
            } else if low.contains("to spirit")
                && !low.contains("increased")
                && !low.contains("reservation")
            {
                if is_clause_imp {
                    spirit_imp += val;
                } else {
                    spirit_exp += val;
                }
                totals[StatFamily::Spirit as usize] += val;
            } else if low.contains("increased rarity of items found") {
                if is_clause_imp {
                    rarity_imp += val;
                } else {
                    rarity_exp += val;
                }
                totals[StatFamily::Rarity as usize] += val;
                record_desec(StatFamily::Rarity, is_clause_desec);
            } else if low.contains("to maximum life")
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::Life as usize] += val;
            } else if low.contains("to all elemental resistances")
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::EleRes as usize] += val * 3.0;
            } else if (low.contains("to fire and cold resistance")
                || low.contains("to cold and fire resistance")
                || low.contains("to fire and lightning resistance")
                || low.contains("to lightning and fire resistance")
                || low.contains("to cold and lightning resistance")
                || low.contains("to lightning and cold resistance"))
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::EleRes as usize] += val * 2.0;
            } else if (low.contains("to fire and chaos resistance")
                || low.contains("to cold and chaos resistance")
                || low.contains("to lightning and chaos resistance"))
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::EleRes as usize] += val;
                totals[StatFamily::ChaosRes as usize] += val;
            } else if (low.contains("to fire resistance")
                || low.contains("to cold resistance")
                || low.contains("to lightning resistance"))
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::EleRes as usize] += val;
            } else if low.contains("to chaos resistance")
                && !low.contains("minions")
                && !low.contains("allies")
            {
                totals[StatFamily::ChaosRes as usize] += val;
            } else if low.contains("to all attributes") {
                totals[StatFamily::Attrs as usize] += val * 3.0;
            } else if low.contains("to strength") {
                totals[StatFamily::Attrs as usize] += val;
                if is_ring {
                    totals[StatFamily::RingSingleStr as usize] += val;
                }
            } else if low.contains("to dexterity") {
                totals[StatFamily::Attrs as usize] += val;
                if is_ring {
                    totals[StatFamily::RingSingleDex as usize] += val;
                }
            } else if low.contains("to intelligence") {
                totals[StatFamily::Attrs as usize] += val;
                if is_ring {
                    totals[StatFamily::RingSingleInt as usize] += val;
                }
            }
        }
    }

    let mut all_desecrated = [false; STAT_FAMILY_COUNT];
    for i in 0..STAT_FAMILY_COUNT {
        all_desecrated[i] = matched_desec[i] && !matched_non_desec[i];
    }

    ExtractedStatTotals {
        totals,
        all_desecrated,
        rarity_exp,
        rarity_imp,
        spirit_exp,
        spirit_imp,
        has_phys_weapon_mod,
        has_flat_ele_weapon_mod,
    }
}

fn stat_family_matches_factor(family: StatFamily, factor_text: &str) -> bool {
    let low = factor_text.trim().to_ascii_lowercase();
    match family {
        StatFamily::MinionLvl => low.contains("level of all minion skills"),
        StatFamily::MeleeLvl => low.contains("level of all melee skills"),
        StatFamily::SpellLvl => low.contains("level of all spell skills"),
        StatFamily::LightSpellLvl => low.contains("level of all lightning spell skills"),
        StatFamily::FireSpellLvl => low.contains("level of all fire spell skills"),
        StatFamily::ColdSpellLvl => low.contains("level of all cold spell skills"),
        StatFamily::ChaosSpellLvl => low.contains("level of all chaos spell skills"),
        StatFamily::PhysSpellLvl => low.contains("level of all physical spell skills"),
        StatFamily::ProjLvl => low.contains("level of all projectile skills"),
        StatFamily::AttackLvl => low.contains("level of all attack skills"),
        StatFamily::Horror => low.contains("effect of socketed augment"),
        StatFamily::MaxQuality20 => low.contains("to maximum quality"),
        StatFamily::MoveSpeed => {
            (low.contains("increased movement speed") && !low.contains("minions"))
                || low.contains("pseudo_increased_movement_speed")
        }
        StatFamily::Spirit => {
            (low.contains("to spirit") && !low.contains("increased"))
                || low.contains("pseudo_total_spirit")
        }
        StatFamily::PctSpirit => low.contains("increased spirit"),
        StatFamily::PctMaxEs => {
            low.contains("increased maximum energy shield")
                || low.contains("pseudo_increased_energy_shield")
        }
        StatFamily::ArmourToEle => low.contains("of armour also applies to elemental damage"),
        StatFamily::LocalCritChance => low.contains("to critical hit chance"),
        StatFamily::AttackSpeed => low.contains("increased attack speed") && !low.contains("minions"),
        StatFamily::SpellDmg => low.contains("increased spell damage"),
        StatFamily::EleAtkDmg => low.contains("increased elemental damage with attacks"),
        StatFamily::ChaosDmg => low.contains("increased chaos damage") && !low.contains("minions"),
        StatFamily::SpellCritChance => low.contains("critical hit chance for spells"),
        StatFamily::SpellCritDmg => {
            low.contains("critical spell damage bonus") || low.contains("critical damage bonus for spells")
        }
        StatFamily::AtkCritChance => low.contains("critical hit chance for attack"),
        StatFamily::AtkCritDmg => low.contains("critical damage bonus for attack"),
        StatFamily::FlatCritDmg => low.contains("to critical damage bonus"),
        StatFamily::CritChance => {
            low.contains("increased critical hit chance") && !low.contains("minions")
        }
        StatFamily::CritDmg => {
            low.contains("increased critical damage bonus") && !low.contains("minions")
        }
        StatFamily::MinionDmg => {
            low.contains("minions deal")
                && low.contains("increased damage")
                && !low.contains("hit recently")
        }
        StatFamily::MinionDmgRecent => {
            low.contains("minions deal")
                && low.contains("increased damage")
                && low.contains("hit recently")
        }
        StatFamily::MinionLife => {
            low.contains("minions have") && low.contains("maximum life")
        }
        StatFamily::MinionSpeed => {
            low.contains("minions have") && low.contains("attack and cast speed")
        }
        StatFamily::MinionCritChance => {
            low.contains("minions have") && low.contains("critical hit chance")
        }
        StatFamily::MinionCritDmg => {
            low.contains("minions have") && low.contains("critical damage bonus")
        }
        StatFamily::MinionAllRes => {
            low.contains("minions have") && low.contains("all elemental resistances")
        }
        StatFamily::CastSpeed => low.contains("increased cast speed") && !low.contains("minions"),
        StatFamily::ManaEff => {
            low.contains("increased mana cost efficiency")
                && !low.contains("curses")
                && !low.contains("totems")
        }
        StatFamily::MoreSpellDmg => {
            low.contains("more spell damage")
                && !low.contains("cost life")
                && !low.contains("parried")
        }
        StatFamily::Rarity => low.contains("rarity of items found"),
        StatFamily::RingSingleStr => {
            low.contains("to strength") || low.contains("pseudo_total_strength")
        }
        StatFamily::RingSingleDex => {
            low.contains("to dexterity") || low.contains("pseudo_total_dexterity")
        }
        StatFamily::RingSingleInt => {
            low.contains("to intelligence") || low.contains("pseudo_total_intelligence")
        }
        StatFamily::Life => {
            (low.contains("to maximum life") && !low.contains("minions"))
                || low.contains("pseudo_total_life")
        }
        StatFamily::ChaosRes => {
            (low.contains("chaos resistance") && !low.contains("minions"))
                || low.contains("pseudo_total_chaos_resistance")
        }
        StatFamily::EleRes => {
            ((low.contains("all elemental resistances")
                || low.contains("to fire and cold resistance")
                || low.contains("to cold and fire resistance")
                || low.contains("to fire and lightning resistance")
                || low.contains("to lightning and fire resistance")
                || low.contains("to cold and lightning resistance")
                || low.contains("to lightning and cold resistance")
                || low.contains("to fire and chaos resistance")
                || low.contains("to cold and chaos resistance")
                || low.contains("to lightning and chaos resistance")
                || low.contains("to fire resistance")
                || low.contains("to cold resistance")
                || low.contains("to lightning resistance"))
                && !low.contains("minions"))
                || low.contains("pseudo_total_elemental_resistance")
                || low.contains("pseudo_total_fire_resistance")
                || low.contains("pseudo_total_cold_resistance")
                || low.contains("pseudo_total_lightning_resistance")
        }
        StatFamily::Attrs => {
            low.contains("to all attributes")
                || low.contains("to strength")
                || low.contains("to dexterity")
                || low.contains("to intelligence")
                || low.contains("pseudo_total_attributes")
                || low.contains("pseudo_total_strength")
                || low.contains("pseudo_total_dexterity")
                || low.contains("pseudo_total_intelligence")
        }
    }
}

/// Compute a log-proportional priority delta from `poe2price -m` mod multipliers matching `family`.
/// - `factor >= 1.25`: boosts priority proportionally (`45.0 * ln(factor)`), so e.g.
///   `x21.26` (`+137.6`), `x3.31` (`+53.9`), `x2.24` (`+36.3`), `x1.70` (`+23.9`) cleanly win
///   top Trade2 filter slots over lower-impact affixes across any slot/patch.
/// - `0 < factor < 0.90`: slight penalty (`25.0 * ln(factor)`) so dead/drag stats fall behind.
/// - No matching factor (or empty `mod_factors`): `0.0` (exact deterministic baseline order).
fn poe2price_priority_delta(family: StatFamily, mod_factors: &[(String, f64)]) -> f64 {
    let mut best_factor: Option<f64> = None;
    for (txt, factor) in mod_factors {
        if !factor.is_finite() || *factor <= 0.0 {
            continue;
        }
        if stat_family_matches_factor(family, txt) {
            best_factor = Some(match best_factor {
                Some(prev) => prev.max(*factor),
                None => *factor,
            });
        }
    }
    match best_factor {
        Some(f) if f >= 1.25 => 45.0 * f.ln(),
        Some(f) if f < 0.90 => 25.0 * f.ln(),
        _ => 0.0,
    }
}

enum CandidateStatKind {
    Single { id: Cow<'static, str>, min_v: u64 },
    Dynamic { id: String, min_v: Option<u64> },
    MoreSpellCount { min_v: u64, desecrated: bool },
    RarityWeightSum { min_v: u64, fallback_exp_min: u64 },
    SpiritWeightSum { min_v: u64, fallback_exp_min: u64 },
}

struct CandidateStatFilter {
    family: Option<StatFamily>,
    order: usize,
    score: f64,
    cost: usize,
    label: String,
    kind: CandidateStatKind,
}

fn is_magic_base_input(input: &LiveCompQueryInput) -> bool {
    input.slot_key.to_ascii_lowercase().contains("magic")
        || input
            .mods
            .iter()
            .any(|m| m.trim().eq_ignore_ascii_case("rarity: magic"))
}

/// Build a Trade2 search query specifically for a high-ilvl Magic crafting base (`rarity: magic`,
/// `ilvl >= 79` exact floor, and exact base type).
pub fn build_magic_base_search_query(input: &LiveCompQueryInput) -> BuiltLiveCompQuery {
    build_live_comp_search_query_with_mode(input, true, false, None, None)
}

/// Build a clean, rate-limit-safe PoE2 Trade2 search query (max 4 stat filters, `securable`,
/// `sort: price asc`) from a parsed item summary (Step 1 tight query at ~85% roll mins).
pub fn build_live_comp_search_query(input: &LiveCompQueryInput) -> BuiltLiveCompQuery {
    build_live_comp_search_query_with_mode(input, is_magic_base_input(input), false, None, None)
}

/// Build a relaxed Step 2 Trade2 comp query from `input` for automatic fallback when Step 1
/// returns `< 3` listings: drops the lowest-weight stat filter (keeping `>= 2` when `>= 2` were
/// selected) and relaxes continuous numeric minimums from ~85% down to ~70%.
pub fn build_relaxed_live_comp_search_query(input: &LiveCompQueryInput) -> BuiltLiveCompQuery {
    build_live_comp_search_query_with_mode(input, is_magic_base_input(input), true, None, None)
}

/// Build a model-ranked PoE2 Trade2 search query using `data/trade2_stats_1_0.json` and
/// [`crate::local_model::LocalFactorModel`]: keeps item Defences/DPS in `equipment_filters`
/// first, then ranks every modifier on the item by learned marginal `|log_mult|` across the full
/// dynamic PoE2 1.0 stat catalog (strictly capped at `MAX_UNAUTH_STAT_FILTERS = 4`).
pub fn build_live_comp_query_with_model(
    input: &LiveCompQueryInput,
    model: Option<&crate::local_model::LocalFactorModel>,
    overrides: Option<&crate::local_model::ModelOverridesFile>,
    relaxed: bool,
) -> BuiltLiveCompQuery {
    build_live_comp_search_query_with_mode(
        input,
        is_magic_base_input(input),
        relaxed,
        model,
        overrides,
    )
}

fn is_redundant_local_equip_mod(low: &str, input: &LiveCompQueryInput) -> bool {
    let has_armour_def = input.es > 0.0 || input.ev > 0.0 || input.ar > 0.0;
    if has_armour_def
        && !low.contains("minions")
        && !low.contains("allies")
        && !low.contains("maximum life")
        && !low.contains("maximum mana")
        && !low.contains("recharge")
        && !low.contains("stun")
        && !low.contains("increased maximum energy shield")
        && (low.contains("increased energy shield")
            || low.contains("to maximum energy shield")
            || low.contains("increased evasion")
            || low.contains("to evasion rating")
            || low.contains("increased armour")
            || low.contains("to armour"))
    {
        return true;
    }
    if input.total_dps > 0.0
        && !low.contains("minions")
        && !low.contains("allies")
        && !low.contains("to attacks")
        && !low.contains("to spells")
        && (low.contains("increased physical damage")
            || (low.contains("adds")
                && (low.contains("physical damage")
                    || low.contains("fire damage")
                    || low.contains("cold damage")
                    || low.contains("lightning damage"))))
    {
        return true;
    }
    false
}

fn compact_dynamic_stat_label(mod_key: &str, min_v: Option<u64>) -> String {
    let clean = mod_key
        .replace("+#% ", "")
        .replace("+# ", "")
        .replace("#% ", "")
        .replace("# ", "");
    let short: String = clean.trim().chars().take(28).collect();
    match min_v {
        Some(v) => format!("{short}>={v}"),
        None => short,
    }
}

fn match_mod_factor_for_key(mod_key: &str, mod_factors: &[(String, f64)]) -> Option<f64> {
    let norm_target = normalize_trade2_template_key(mod_key);
    let mut best: Option<f64> = None;
    for (txt, factor) in mod_factors {
        if !factor.is_finite() || *factor <= 0.0 {
            continue;
        }
        if normalize_trade2_stat_text(txt) == norm_target {
            best = Some(match best {
                Some(prev) => prev.max(*factor),
                None => *factor,
            });
        }
    }
    best
}

fn candidate_primary_stat_id(kind: &CandidateStatKind) -> Option<&str> {
    match kind {
        CandidateStatKind::Single { id, .. } => Some(id.as_ref()),
        CandidateStatKind::Dynamic { id, .. } => Some(id.as_str()),
        _ => None,
    }
}

fn family_is_exact_breakpoint(family: StatFamily) -> bool {
    matches!(
        family,
        StatFamily::MinionLvl
            | StatFamily::MeleeLvl
            | StatFamily::SpellLvl
            | StatFamily::LightSpellLvl
            | StatFamily::FireSpellLvl
            | StatFamily::ColdSpellLvl
            | StatFamily::ChaosSpellLvl
            | StatFamily::PhysSpellLvl
            | StatFamily::ProjLvl
            | StatFamily::AttackLvl
            | StatFamily::Horror
            | StatFamily::MaxQuality20
    )
}

fn build_live_comp_search_query_with_mode(
    input: &LiveCompQueryInput,
    force_magic: bool,
    relaxed: bool,
    model: Option<&crate::local_model::LocalFactorModel>,
    overrides: Option<&crate::local_model::ModelOverridesFile>,
) -> BuiltLiveCompQuery {
    let mut filter_summary: Vec<String> = Vec::new();
    let mut filters_obj = serde_json::Map::new();

    if relaxed {
        filter_summary.push("relaxed".to_string());
    }

    // 1) Type filters (category + rarity: magic or nonunique + ilvl floor)
    let mut type_f = serde_json::Map::new();
    let rarity_opt = if force_magic { "magic" } else { "nonunique" };
    type_f.insert("rarity".to_string(), json_option(rarity_opt));
    if force_magic {
        filter_summary.push("magic".to_string());
    }
    if let Some(cat) = slot_key_to_trade2_category(&input.slot_key) {
        type_f.insert("category".to_string(), json_option(cat));
        filter_summary.push(cat.to_string());
    }
    let is_tablet = poe2_craft_solver::is_tablet_slot_key(&input.slot_key)
        || poe2_craft_solver::canonical_tablet_kind(&input.base_type).is_some();
    let min_ilvl = if is_tablet {
        None
    } else if force_magic && input.ilvl >= 79 {
        Some(input.ilvl)
    } else if input.ilvl >= 82 && input.slot_key.to_ascii_lowercase().starts_with("boots") {
        Some(82u8)
    } else if input.ilvl >= 80 && !relaxed {
        Some(input.ilvl.saturating_sub(2))
    } else if input.ilvl >= 82 && relaxed {
        Some(input.ilvl.saturating_sub(4))
    } else {
        None
    };
    if let Some(min_ilvl) = min_ilvl {
        type_f.insert("ilvl".to_string(), json_min(min_ilvl as u64));
        filter_summary.push(format!("ilvl>={min_ilvl}"));
    }
    insert_filter_section(&mut filters_obj, "type_filters", type_f);

    let extracted = extract_stat_family_totals(input);

    // 2) Equipment filters (0.95x on 400+ ES cliff, 0.90x on 350+ ES / 600+ DPS, 0.85x below;
    //    Step 2 relaxed softens defence/DPS mins by ~10-15%; preserves min_sockets for 2S/3S bases).
    let mut equip_f = serde_json::Map::new();
    let mut push_equip_min = |key: &str, label: &str, val: f64, thresh: f64, mult: f64| {
        if val >= thresh {
            let min_v = (val * mult).floor() as u64;
            equip_f.insert(key.to_string(), json_min(min_v));
            filter_summary.push(format!("{label}>={min_v}"));
        }
    };
    let active_defs = usize::from(input.es > 0.0)
        + usize::from(input.ev > 0.0)
        + usize::from(input.ar > 0.0);
    let is_hybrid_armour = active_defs >= 2;
    let es_thresh = if is_hybrid_armour { 45.0 } else { 80.0 };
    let ev_thresh = if is_hybrid_armour { 70.0 } else { 120.0 };
    let ar_thresh = if is_hybrid_armour { 70.0 } else { 120.0 };
    let es_mult = if relaxed {
        if input.es >= 400.0 {
            0.82
        } else if input.es >= 350.0 {
            0.78
        } else {
            0.70
        }
    } else if input.es >= 400.0 {
        0.95
    } else if input.es >= 350.0 {
        0.90
    } else {
        0.85
    };
    let def_mult = if relaxed { 0.70 } else { 0.85 };
    let dps_thresh = if is_one_hand_or_compact_weapon_slot(&input.slot_key) {
        100.0
    } else {
        150.0
    };
    let dps_mult = if relaxed {
        if input.total_dps >= 600.0 { 0.78 } else { 0.70 }
    } else if input.total_dps >= 600.0 {
        0.90
    } else {
        0.85
    };
    push_equip_min("es", "ES", input.es, es_thresh, es_mult);
    push_equip_min("ev", "EV", input.ev, ev_thresh, def_mult);
    push_equip_min("ar", "AR", input.ar, ar_thresh, def_mult);
    push_equip_min("dps", "DPS", input.total_dps, dps_thresh, dps_mult);
    let eff_phys_dps = if input.phys_dps.is_finite() && input.phys_dps > 0.0 {
        input.phys_dps
    } else {
        input.total_dps
    };
    if is_martial_weapon_slot(&input.slot_key)
        && eff_phys_dps >= dps_thresh
        && extracted.has_phys_weapon_mod
        && !extracted.has_flat_ele_weapon_mod
    {
        let pdps_mult = if relaxed { 0.70 } else { 0.80 };
        push_equip_min("pdps", "pDPS", eff_phys_dps, dps_thresh, pdps_mult);
    }
    if let Some(s) = input.min_sockets
        && s >= 2
    {
        equip_f.insert("rune_sockets".to_string(), json_min(s as u64));
        filter_summary.push(format!("S>={s}"));
    }
    insert_filter_section(&mut filters_obj, "equipment_filters", equip_f);

    // 3) Misc filters (corrupted / sanctified flags + quality floor)
    let mut misc_f = serde_json::Map::new();
    if input.is_sanctified {
        misc_f.insert("sanctified".to_string(), json_option("true"));
        filter_summary.push("sanctified".to_string());
    } else if input.corrupted {
        misc_f.insert("corrupted".to_string(), json_option("true"));
        filter_summary.push("corrupted".to_string());
    } else {
        misc_f.insert("corrupted".to_string(), json_option("false"));
        misc_f.insert("sanctified".to_string(), json_option("false"));
    }
    if let Some(q) = input.min_quality
        && q > 0
    {
        // Preserve Q34 hard `+3 -> +4` Amulet breakpoint even when relaxed; broaden Q50+ Breach Rings to Q40+
        let eff_q = if relaxed && q >= 50 {
            40u8
        } else if relaxed && q < 34 {
            ((q as f64) * 0.80).floor().max(1.0) as u8
        } else {
            q
        };
        misc_f.insert("quality".to_string(), json_min(eff_q as u64));
        filter_summary.push(format!("Q>={eff_q}%"));
    }
    insert_filter_section(&mut filters_obj, "misc_filters", misc_f);

    // Exact base type filtering (`query.type`) for explicit override, Tablets, chase implicit bases, or high-ilvl Magic bases
    let pinned_base: Option<String> = input
        .exact_base_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            poe2_craft_solver::canonical_tablet_kind(&input.base_type)
                .or_else(|| poe2_craft_solver::canonical_tablet_kind(&input.slot_key))
                .map(String::from)
        })
        .or_else(|| {
            if force_magic && input.ilvl >= 79 && !input.base_type.trim().is_empty() {
                Some(input.base_type.trim().to_string())
            } else {
                CHASE_IMPLICIT_BASES
                    .iter()
                    .copied()
                    .find(|b| b.eq_ignore_ascii_case(input.base_type.trim()))
                    .map(String::from)
            }
        });
    if let Some(ref base) = pinned_base {
        filter_summary.push(base.clone());
    }

    // 4) Extract high-signal stat filters (strictly <= MAX_UNAUTH_STAT_FILTERS = 4 across all groups)
    let totals = extracted.totals;
    let all_desecrated = extracted.all_desecrated;
    let is_martial_weapon = is_martial_weapon_slot(&input.slot_key);
    let is_quiver = slot_key_to_trade2_category(&input.slot_key) == Some("armour.quiver");

    // Precompute per-mod learned marginal `log_mult` from `LocalFactorModel` when provided.
    let empty_overrides = crate::local_model::ModelOverridesFile::default();
    let eff_overrides = overrides.unwrap_or(&empty_overrides);
    let mut learned_mod_entries: Vec<(String, f64, f64, Trade2StatCategory, String)> = Vec::new();
    if model.is_some() || !input.mod_factors.is_empty() {
        for raw_mod in &input.mods {
            let raw_low = raw_mod.to_ascii_lowercase();
            if raw_low.starts_with("bonded:")
                || crate::local_model::is_unrevealed_placeholder_mod(raw_mod)
            {
                continue;
            }
            let raw_desec = raw_low.contains("(desecrated)");
            let raw_imp = raw_low.contains("(implicit)");
            let raw_craft = raw_low.contains("(crafted)");
            for clause in split_mod_clauses(raw_mod) {
                let low = clause.to_ascii_lowercase();
                if low.is_empty()
                    || low.starts_with("bonded:")
                    || crate::local_model::is_unrevealed_placeholder_mod(clause)
                    || is_redundant_local_equip_mod(&low, input)
                {
                    continue;
                }
                let (mod_key, roll) = crate::local_model::normalize_mod_key_and_roll(clause);
                if mod_key.is_empty() {
                    continue;
                }
                let cat_hint = if raw_desec || low.contains("(desecrated)") {
                    Trade2StatCategory::Desecrated
                } else if raw_imp || low.contains("(implicit)") {
                    Trade2StatCategory::Implicit
                } else if raw_craft || low.contains("(crafted)") {
                    Trade2StatCategory::Crafted
                } else {
                    Trade2StatCategory::Explicit
                };
                let log_mult_opt = if let Some(m) = model {
                    m.lookup_learned_mod_mult(eff_overrides, &input.slot_key, &mod_key, roll)
                        .filter(|v| v.is_finite() && *v > 0.0)
                        .map(f64::ln)
                        .or_else(|| {
                            match_mod_factor_for_key(&mod_key, &input.mod_factors).map(f64::ln)
                        })
                } else {
                    match_mod_factor_for_key(&mod_key, &input.mod_factors).map(f64::ln)
                };
                if let Some(lm) = log_mult_opt {
                    learned_mod_entries.push((mod_key, roll, lm, cat_hint, clause.to_string()));
                }
            }
        }
    }

    let mut candidates: Vec<CandidateStatFilter> = Vec::new();
    for spec in STAT_FILTER_SPECS {
        let val = totals[spec.family as usize];
        let eff_thresh = if spec.family == StatFamily::Rarity
            && extracted.rarity_exp <= 0.0
            && extracted.rarity_imp > 0.0
        {
            12.0
        } else {
            spec.threshold
        };
        if val < eff_thresh {
            continue;
        }
        let eff_scale = if relaxed && !family_is_exact_breakpoint(spec.family) {
            0.70
        } else {
            spec.scale
        };
        let min_v = ((val * eff_scale).floor() as u64).max(spec.min_floor);
        if min_v == 0 {
            continue;
        }
        let order = candidates.len();
        let score = if model.is_some() {
            let best_lm = learned_mod_entries
                .iter()
                .filter(|(mk, _, _, _, _)| stat_family_matches_factor(spec.family, mk))
                .map(|(_, _, lm, _, _)| *lm)
                .fold(None::<f64>, |acc, lm| {
                    Some(match acc {
                        Some(prev) => prev.max(lm),
                        None => lm,
                    })
                });
            match best_lm {
                Some(lm) if lm > 0.0 => {
                    let bp_bonus = if family_is_exact_breakpoint(spec.family) {
                        10.0
                    } else {
                        0.0
                    };
                    50.0 + 100.0 * lm + 15.0 * lm.abs() + bp_bonus
                }
                Some(_) => spec.base_priority * 0.35,
                None => spec.base_priority * 0.65,
            }
        } else {
            spec.base_priority + poe2price_priority_delta(spec.family, &input.mod_factors)
        };
        let fam_desec = all_desecrated[spec.family as usize];

        let (cost, kind) = if spec.family == StatFamily::MoreSpellDmg {
            (
                STAT_MORE_SPELL_DMG_IDS.len(),
                CandidateStatKind::MoreSpellCount {
                    min_v,
                    desecrated: fam_desec,
                },
            )
        } else if spec.family == StatFamily::Rarity {
            if extracted.rarity_exp > 0.0 && extracted.rarity_imp > 0.0 {
                let fallback_exp_min = (extracted.rarity_exp * eff_scale).floor() as u64;
                (
                    2,
                    CandidateStatKind::RarityWeightSum {
                        min_v,
                        fallback_exp_min,
                    },
                )
            } else if extracted.rarity_imp > 0.0 && extracted.rarity_exp <= 0.0 {
                (
                    1,
                    CandidateStatKind::Single {
                        id: Cow::Borrowed(STAT_RARITY_IMP),
                        min_v,
                    },
                )
            } else {
                (
                    1,
                    CandidateStatKind::Single {
                        id: resolve_stat_id(STAT_RARITY_EXP, fam_desec),
                        min_v,
                    },
                )
            }
        } else if spec.family == StatFamily::Spirit {
            if extracted.spirit_exp > 0.0 && extracted.spirit_imp > 0.0 {
                let fallback_exp_min = (extracted.spirit_exp * eff_scale).floor() as u64;
                (
                    2,
                    CandidateStatKind::SpiritWeightSum {
                        min_v,
                        fallback_exp_min,
                    },
                )
            } else if extracted.spirit_imp > 0.0 && extracted.spirit_exp <= 0.0 {
                (
                    1,
                    CandidateStatKind::Single {
                        id: Cow::Borrowed(STAT_SPIRIT_IMP),
                        min_v,
                    },
                )
            } else {
                (
                    1,
                    CandidateStatKind::Single {
                        id: Cow::Borrowed(STAT_SPIRIT_EXP),
                        min_v,
                    },
                )
            }
        } else {
            let base_id = match spec.family {
                StatFamily::CritChance if is_martial_weapon => STAT_WEAPON_LOCAL_CRIT_CHANCE_EXP,
                StatFamily::CritChance if is_quiver => STAT_ATK_CRIT_CHANCE_EXP,
                _ => spec.stat_id,
            };
            let id = resolve_stat_id(base_id, fam_desec);
            (1, CandidateStatKind::Single { id, min_v })
        };

        candidates.push(CandidateStatFilter {
            family: Some(spec.family),
            order,
            score,
            cost,
            label: format!("{}{min_v}{}", spec.prefix, spec.suffix),
            kind,
        });
    }

    // Dynamic PoE2 1.0 stat-catalog candidates (`k80`): resolve ANY learned high-value modifier
    // outside the legacy `StatFamily` table (e.g. `Cooldown Recovery Rate`, `Gain #% of Elemental
    // Damage as Extra Cold Damage`, `Minions' Strikes have Melee Splash`) directly from
    // `data/trade2_stats_1_0.json` and rank by learned marginal `|log_mult|`.
    if !learned_mod_entries.is_empty() {
        let mut seen_stat_ids: HashSet<String> = candidates
            .iter()
            .filter_map(|c| candidate_primary_stat_id(&c.kind).map(String::from))
            .collect();
        for (mod_key, roll, lm, cat_hint, raw_clause) in &learned_mod_entries {
            // Skip if already represented by a `StatFamily` candidate (e.g. EleRes/Life/SkillLvl).
            if STAT_FILTER_SPECS
                .iter()
                .any(|s| stat_family_matches_factor(s.family, mod_key))
            {
                continue;
            }
            let min_lm = if model.is_some() { 0.12 } else { 1.20_f64.ln() };
            if *lm < min_lm {
                continue;
            }
            let Some(stat_id) = resolve_trade2_stat_id(raw_clause, *cat_hint) else {
                continue;
            };
            if !seen_stat_ids.insert(stat_id.clone()) {
                continue;
            }
            let is_numeric = mod_key.contains('#') && *roll > 0.0;
            let min_v = if is_numeric {
                let eff_scale = if mod_key.to_ascii_lowercase().contains("level of all ")
                    || *roll <= 2.0
                {
                    1.0
                } else if relaxed {
                    0.70
                } else {
                    0.85
                };
                Some(((*roll * eff_scale).floor() as u64).max(1))
            } else {
                None
            };
            let score = if model.is_some() {
                50.0 + 100.0 * (*lm) + 15.0 * lm.abs()
            } else {
                45.0 + 45.0 * (*lm)
            };
            let order = candidates.len();
            candidates.push(CandidateStatFilter {
                family: None,
                order,
                score,
                cost: 1,
                label: compact_dynamic_stat_label(mod_key, min_v),
                kind: CandidateStatKind::Dynamic { id: stat_id, min_v },
            });
        }
    }

    // Rank highest priority score first; exact baseline order breaks ties when `mod_factors` is empty
    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.order.cmp(&b.order))
    });

    // Prune mutually-exclusive Attack vs Spell/Chaos-Caster candidates BEFORE filling the 4 slots
    let cand_arch = |c: &CandidateStatFilter| -> StatArchetype {
        match c.family {
            Some(f) => family_archetype(f),
            None => candidate_primary_stat_id(&c.kind)
                .map_or(StatArchetype::Neutral, stat_id_archetype),
        }
    };
    let has_atk = candidates.iter().any(|c| cand_arch(c) == StatArchetype::Attack);
    let has_cast = candidates.iter().any(|c| cand_arch(c) == StatArchetype::Caster);
    if has_atk && has_cast {
        let drop_arch = if is_pure_attack_slot(&input.slot_key)
            || (input.total_dps >= 150.0 && !is_pure_caster_slot(&input.slot_key))
        {
            StatArchetype::Caster
        } else if is_pure_caster_slot(&input.slot_key) {
            StatArchetype::Attack
        } else {
            let atk_best = candidates
                .iter()
                .filter(|c| cand_arch(c) == StatArchetype::Attack)
                .map(|c| c.score)
                .fold(f64::NEG_INFINITY, f64::max);
            let cast_best = candidates
                .iter()
                .filter(|c| cand_arch(c) == StatArchetype::Caster)
                .map(|c| c.score)
                .fold(f64::NEG_INFINITY, f64::max);
            if atk_best >= cast_best {
                StatArchetype::Caster
            } else {
                StatArchetype::Attack
            }
        };
        candidates.retain(|c| cand_arch(c) != drop_arch);
    }

    // Step 2 relaxation drops the lowest-weight stat filter when >=3 would be selected (keeping >=2).
    let slot_budget = if relaxed {
        let tight_slots = candidates
            .iter()
            .fold(0usize, |acc, c| {
                if acc + c.cost <= MAX_UNAUTH_STAT_FILTERS {
                    acc + c.cost
                } else {
                    acc
                }
            });
        if tight_slots >= 3 {
            (tight_slots - 1).max(2)
        } else {
            MAX_UNAUTH_STAT_FILTERS
        }
    } else {
        MAX_UNAUTH_STAT_FILTERS
    };

    let mut stat_filters: Vec<serde_json::Value> = Vec::new();
    let mut extra_stat_groups: Vec<serde_json::Value> = Vec::new();
    let mut extra_summary_labels: Vec<String> = Vec::new();
    let mut used_stat_slots: usize = 0;
    let mut selected_ring_single_attr_max = 0.0f64;

    for cand in candidates {
        // Avoid duplicating generic `Attrs` on a Ring when a T1 single-attribute already captured it
        if cand.family == Some(StatFamily::Attrs)
            && selected_ring_single_attr_max > 0.0
            && totals[StatFamily::Attrs as usize] <= selected_ring_single_attr_max + 15.0
        {
            continue;
        }
        match cand.kind {
            CandidateStatKind::Single { id, min_v } => {
                if used_stat_slots + cand.cost > slot_budget {
                    continue;
                }
                stat_filters.push(json_stat_min(id.as_ref(), min_v));
                filter_summary.push(cand.label);
                used_stat_slots += cand.cost;
                if let Some(fam) = cand.family
                    && matches!(
                        fam,
                        StatFamily::RingSingleStr
                            | StatFamily::RingSingleDex
                            | StatFamily::RingSingleInt
                    )
                {
                    selected_ring_single_attr_max =
                        selected_ring_single_attr_max.max(totals[fam as usize]);
                }
            }
            CandidateStatKind::Dynamic { id, min_v } => {
                if used_stat_slots + cand.cost > slot_budget {
                    continue;
                }
                match min_v {
                    Some(v) => stat_filters.push(json_stat_min(&id, v)),
                    None => stat_filters.push(serde_json::json!({ "id": id })),
                }
                filter_summary.push(cand.label);
                used_stat_slots += cand.cost;
            }
            CandidateStatKind::MoreSpellCount { min_v, desecrated } => {
                if used_stat_slots + cand.cost > slot_budget {
                    continue;
                }
                let count_filters: Vec<serde_json::Value> = STAT_MORE_SPELL_DMG_IDS
                    .iter()
                    .map(|id| {
                        let resolved = resolve_stat_id(id, desecrated);
                        json_stat_min(resolved.as_ref(), min_v)
                    })
                    .collect();
                extra_stat_groups.push(serde_json::json!({
                    "type": "count",
                    "value": { "min": 1 },
                    "filters": count_filters
                }));
                extra_summary_labels.push(cand.label);
                used_stat_slots += cand.cost;
            }
            CandidateStatKind::RarityWeightSum {
                min_v,
                fallback_exp_min,
            } => {
                if used_stat_slots + 2 <= slot_budget {
                    extra_stat_groups.push(serde_json::json!({
                        "type": "weight",
                        "value": { "min": min_v },
                        "filters": [
                            { "id": STAT_RARITY_EXP, "value": { "weight": 1 } },
                            { "id": STAT_RARITY_IMP, "value": { "weight": 1 } }
                        ]
                    }));
                    extra_summary_labels.push(cand.label);
                    used_stat_slots += 2;
                } else if used_stat_slots < slot_budget && fallback_exp_min > 0 {
                    stat_filters.push(json_stat_min(STAT_RARITY_EXP, fallback_exp_min));
                    filter_summary.push(format!("Rarity>={fallback_exp_min}%"));
                    used_stat_slots += 1;
                }
            }
            CandidateStatKind::SpiritWeightSum {
                min_v,
                fallback_exp_min,
            } => {
                if used_stat_slots + 2 <= slot_budget {
                    extra_stat_groups.push(serde_json::json!({
                        "type": "weight",
                        "value": { "min": min_v },
                        "filters": [
                            { "id": STAT_SPIRIT_EXP, "value": { "weight": 1 } },
                            { "id": STAT_SPIRIT_IMP, "value": { "weight": 1 } }
                        ]
                    }));
                    extra_summary_labels.push(cand.label);
                    used_stat_slots += 2;
                } else if used_stat_slots < slot_budget && fallback_exp_min > 0 {
                    stat_filters.push(json_stat_min(STAT_SPIRIT_EXP, fallback_exp_min));
                    filter_summary.push(format!("Spirit>={fallback_exp_min}"));
                    used_stat_slots += 1;
                }
            }
        }
    }
    filter_summary.extend(extra_summary_labels);

    let stat_filters = prune_conflicting_stat_filters(stat_filters, &input.slot_key, input.total_dps);

    let mut stat_groups: Vec<serde_json::Value> = vec![serde_json::json!({
        "type": "and",
        "filters": stat_filters
    })];
    stat_groups.extend(extra_stat_groups);

    let mut query_inner = serde_json::Map::new();
    query_inner.insert("status".to_string(), json_option("securable"));
    if let Some(base) = pinned_base {
        query_inner.insert("type".to_string(), serde_json::json!(base));
    }
    query_inner.insert("stats".to_string(), serde_json::Value::Array(stat_groups));
    query_inner.insert("filters".to_string(), serde_json::Value::Object(filters_obj));

    let query_body = serde_json::json!({
        "query": serde_json::Value::Object(query_inner),
        "sort": { "price": "asc" }
    });

    let canonical = serde_json::to_string(&query_body).unwrap_or_default();
    let query_hash = query_hash_hex(&input.league, &canonical);

    BuiltLiveCompQuery {
        query_hash,
        query_body,
        filter_summary,
    }
}

/// Map an explicit modifier line on a Unique item to a verified PoE2 1.0 Trade2 explicit stat ID
/// and a relative priority weight for selecting the top `<= 4` roll filters.
fn match_unique_explicit_stat(line: &str) -> Option<(&'static str, u8)> {
    let low = line.to_ascii_lowercase();
    if let Some(&(_, fam)) = SKILL_LEVEL_RULES
        .iter()
        .find(|&&(needle, _)| low.contains(needle))
    {
        let id = STAT_FILTER_SPECS
            .iter()
            .find(|s| s.family == fam)
            .map(|s| s.stat_id)?;
        return Some((id, 100));
    }
    if low.contains("bonuses gained from equipped rings") {
        return Some((STAT_RING_BONUS_EXP, 98));
    }
    if low.contains("bonuses gained from equipped quiver") {
        return Some((STAT_QUIVER_BONUS_EXP, 96));
    }
    if low.contains("effect of socketed augment") {
        return Some((STAT_SOCKET_AUG_EFF_EXP, 96));
    }
    if low.contains("to all attributes") && !low.contains("per ") {
        return Some((STAT_ALL_ATTRS_EXP, 95));
    }
    if low.contains("increased spirit") && !low.contains("reservation") {
        return Some((STAT_PCT_SPIRIT_EXP, 94));
    }
    if low.contains("to spirit") && !low.contains("increased") && !low.contains("reservation") {
        return Some((STAT_SPIRIT_EXP, 94));
    }
    if low.contains("increased movement speed") && !low.contains("minions") {
        return Some((STAT_MS_EXP, 92));
    }
    if low.contains("increased rarity of items found") {
        return Some((STAT_RARITY_EXP, 90));
    }
    if low.contains("of armour also applies to elemental damage") {
        return Some((STAT_ARMOUR_TO_ELE_EXP, 88));
    }
    if low.contains("increased spell damage") && !low.contains("per ") {
        return Some((STAT_SPELL_DMG_EXP, 86));
    }
    if low.contains("increased elemental damage with attacks") {
        return Some((STAT_ELE_ATK_DMG_EXP, 86));
    }
    if low.contains("increased physical damage") && !low.contains("minions") {
        return Some((STAT_PHYS_DMG_EXP, 86));
    }
    if low.contains("increased chaos damage") && !low.contains("minions") {
        return Some((STAT_CHAOS_DMG_EXP, 85));
    }
    if low.contains("increased attack speed") && !low.contains("minions") {
        return Some((STAT_ATK_SPEED_EXP, 84));
    }
    if low.contains("increased cast speed") && !low.contains("minions") {
        return Some((STAT_CAST_SPEED_EXP, 84));
    }
    if low.contains("to critical hit chance") && !low.contains("spell") {
        return Some((STAT_LOCAL_CRIT_CHANCE_EXP, 84));
    }
    if low.contains("increased critical hit chance for spells") {
        return Some((STAT_SPELL_CRIT_CHANCE_EXP, 82));
    }
    if low.contains("increased critical hit chance for attack") {
        return Some((STAT_ATK_CRIT_CHANCE_EXP, 82));
    }
    if low.contains("increased critical hit chance") && !low.contains("minions") {
        return Some((STAT_CRIT_CHANCE_EXP, 82));
    }
    if low.contains("increased critical damage bonus") && !low.contains("minions") {
        return Some((STAT_CRIT_DMG_EXP, 82));
    }
    if low.contains("to maximum life") && !low.contains("minions") && !low.contains("per ") {
        return Some((STAT_LIFE_EXP, 80));
    }
    if low.contains("increased energy shield") && !low.contains("recharge") {
        return Some((STAT_ES_INC_EXP, 80));
    }
    if low.contains("to all elemental resistances")
        && !low.contains("minions")
        && !low.contains("per ")
    {
        return Some((STAT_ALL_ELE_RES_EXP, 82));
    }
    if low.contains("to chaos resistance") && !low.contains("minions") && !low.contains("per ") {
        return Some((STAT_CHAOS_RES_EXP, 80));
    }
    if low.contains("to fire resistance") && !low.contains("minions") {
        return Some((STAT_FIRE_RES_EXP, 75));
    }
    if low.contains("to cold resistance") && !low.contains("minions") {
        return Some((STAT_COLD_RES_EXP, 75));
    }
    if low.contains("to lightning resistance") && !low.contains("minions") {
        return Some((STAT_LIGHT_RES_EXP, 75));
    }
    None
}

/// Build a Trade2 `status: securable` search query for a high-roll `Rarity: Unique` item,
/// targeting exact `name` + `base_type` with explicit stat minimums (`>= 90%` of rolled value
/// on up to `<= 4` top explicit stats).
pub fn build_unique_high_roll_query(item_text: &str) -> Option<serde_json::Value> {
    let (name, base_type, explicit_lines) =
        crate::unique_rolls::extract_unique_header_and_explicit_lines(item_text)?;
    if name.trim().is_empty() {
        return None;
    }

    let is_sanctified = item_text
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("sanctified"));
    let is_corrupted = item_text
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("corrupted"));

    struct UniqueStatCandidate {
        id: &'static str,
        min_v: u64,
        has_range: bool,
        percentile: f64,
        priority: u8,
        order: usize,
    }

    let mut cands: Vec<UniqueStatCandidate> = Vec::new();
    for (order, line) in explicit_lines.iter().enumerate() {
        let Some((stat_id, priority)) = match_unique_explicit_stat(line) else {
            continue;
        };
        let ranges = crate::unique_rolls::parse_mod_roll_ranges(line);
        let (val, has_range, percentile) = if let Some(&(rolled, _, _)) = ranges.first() {
            let pct = ranges
                .iter()
                .map(|&(v, a, b)| crate::unique_rolls::roll_percentile(v, a, b))
                .sum::<f64>()
                / (ranges.len() as f64);
            (rolled, true, pct)
        } else if let Some(num) = first_number_in_mod(line) {
            // Skip explicitly negative rolls (e.g. `-12% to Fire Resistance` on Ventor's Gamble)
            let is_neg = line.trim_start().starts_with('-');
            if is_neg {
                continue;
            }
            (num, false, 50.0)
        } else {
            continue;
        };
        if !val.is_finite() || val <= 0.0 {
            continue;
        }
        // >= 90% of rolled value (capped at rolled value itself)
        let min_v = ((val * 0.90) - 1e-9).ceil().min(val).max(1.0) as u64;
        cands.push(UniqueStatCandidate {
            id: stat_id,
            min_v,
            has_range,
            percentile,
            priority,
            order,
        });
    }

    // Prioritize rolled range mods with highest roll percentile, then stat importance
    cands.sort_by(|a, b| {
        b.has_range
            .cmp(&a.has_range)
            .then_with(|| b.percentile.total_cmp(&a.percentile))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.order.cmp(&b.order))
    });

    let mut seen_ids: HashSet<&'static str> = HashSet::new();
    let mut stat_filters: Vec<serde_json::Value> = Vec::new();
    for c in cands {
        if stat_filters.len() >= MAX_UNAUTH_STAT_FILTERS {
            break;
        }
        if seen_ids.insert(c.id) {
            stat_filters.push(json_stat_min(c.id, c.min_v));
        }
    }

    let mut filters_obj = serde_json::Map::new();
    let mut type_f = serde_json::Map::new();
    type_f.insert("rarity".to_string(), json_option("unique"));
    insert_filter_section(&mut filters_obj, "type_filters", type_f);

    let mut misc_f = serde_json::Map::new();
    if is_sanctified {
        misc_f.insert("sanctified".to_string(), json_option("true"));
    } else if is_corrupted {
        misc_f.insert("corrupted".to_string(), json_option("true"));
    } else {
        misc_f.insert("corrupted".to_string(), json_option("false"));
        misc_f.insert("sanctified".to_string(), json_option("false"));
    }
    insert_filter_section(&mut filters_obj, "misc_filters", misc_f);

    let mut query_inner = serde_json::Map::new();
    query_inner.insert("status".to_string(), json_option("securable"));
    query_inner.insert("name".to_string(), serde_json::json!(name));
    if !base_type.trim().is_empty() && !base_type.eq_ignore_ascii_case(&name) {
        query_inner.insert("type".to_string(), serde_json::json!(base_type));
    }
    query_inner.insert(
        "stats".to_string(),
        serde_json::json!([{
            "type": "and",
            "filters": stat_filters
        }]),
    );
    query_inner.insert("filters".to_string(), serde_json::Value::Object(filters_obj));

    Some(serde_json::json!({
        "query": serde_json::Value::Object(query_inner),
        "sort": { "price": "asc" }
    }))
}
