//! Turning an item into a Trade2 search.

use super::*;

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
    } else if s.starts_with("one hand mace") || s.starts_with("one handed mace") {
        Some("weapon.onemace")
    } else if s.starts_with("two hand mace") || s.starts_with("two handed mace") {
        Some("weapon.twomace")
    // Jewels (Sapphire Jewel, Ruby Jewel, Emerald Jewel, Jewel, Jewels)
    } else if s.contains("jewel") {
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
    MoveSpeed,
    Spirit,
    MinionLife,
    MinionSpeed,
    MinionCritChance,
    MinionCritDmg,
    MinionAllRes,
    CastSpeed,
    ManaEff,
    MoreSpellDmg,
    Rarity,
    Life,
    ChaosRes,
    EleRes,
    Attrs,
}

const STAT_FAMILY_COUNT: usize = 25;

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

/// Ordered baseline Trade2 stat filter candidates (Tier 1: +Gem Skills, Tier 2: chase/speed/minion,
/// Tier 3: core Life / Resists / Attributes). Exact order breaks ties when `mod_factors` is empty.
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
    StatFilterSpec { family: StatFamily::MoveSpeed, base_priority: 65.0, threshold: 20.0, scale: 1.0, min_floor: 0, stat_id: STAT_MOVEMENT_SPEED, prefix: "", suffix: "% MS" },
    StatFilterSpec { family: StatFamily::Spirit, base_priority: 65.0, threshold: 30.0, scale: 0.85, min_floor: 0, stat_id: STAT_SPIRIT_EXP, prefix: "Spirit>=", suffix: "" },
    StatFilterSpec { family: StatFamily::MinionLife, base_priority: 65.0, threshold: 20.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_LIFE_EXP, prefix: "MinionLife>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionSpeed, base_priority: 65.0, threshold: 6.0, scale: 0.80, min_floor: 1, stat_id: STAT_MINION_SPEED_EXP, prefix: "MinionSpd>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionCritChance, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_CRIT_CHANCE_EXP, prefix: "MinionCrit>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionCritDmg, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_CRIT_DMG_EXP, prefix: "MinionCritDmg>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MinionAllRes, base_priority: 65.0, threshold: 10.0, scale: 0.85, min_floor: 0, stat_id: STAT_MINION_ALL_RES_EXP, prefix: "MinionRes>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::CastSpeed, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_CAST_SPEED_EXP, prefix: "CastSpd>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::ManaEff, base_priority: 65.0, threshold: 10.0, scale: 0.85, min_floor: 0, stat_id: STAT_MANA_EFF_EXP, prefix: "ManaEff>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::MoreSpellDmg, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: "", prefix: "MoreSpell>=", suffix: "%" },
    StatFilterSpec { family: StatFamily::Rarity, base_priority: 65.0, threshold: 15.0, scale: 0.85, min_floor: 0, stat_id: STAT_RARITY_EXP, prefix: "Rarity>=", suffix: "%" },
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

/// Extract stat totals per [`StatFamily`] and whether Minion Skills are desecrated.
fn extract_stat_family_totals(input: &LiveCompQueryInput) -> ([f64; STAT_FAMILY_COUNT], bool) {
    let mut totals = [0.0f64; STAT_FAMILY_COUNT];
    let mut minion_desec = false;
    let is_focus = input.slot_key.to_ascii_lowercase().starts_with("focus");

    for raw_mod in &input.mods {
        let raw_has_desec = raw_mod.to_ascii_lowercase().contains("(desecrated)");
        for clause in split_mod_clauses(raw_mod) {
            let low = clause.to_ascii_lowercase();
            let val = first_number_in_mod(&low).unwrap_or(0.0);
            if val <= 0.0 {
                continue;
            }
            if let Some(&(_, fam)) = SKILL_LEVEL_RULES
                .iter()
                .find(|&&(needle, _)| low.contains(needle))
            {
                let slot = &mut totals[fam as usize];
                *slot = slot.max(val);
                if fam == StatFamily::MinionLvl
                    && (raw_has_desec || low.contains("(desecrated)") || is_focus)
                {
                    minion_desec = true;
                }
            } else if low.contains("minions have")
                && let Some(&(_, fam)) = MINION_MOD_RULES
                    .iter()
                    .find(|&&(needle, _)| low.contains(needle))
            {
                totals[fam as usize] += val;
            } else if low.contains("increased cast speed") && !low.contains("minions") {
                totals[StatFamily::CastSpeed as usize] += val;
            } else if low.contains("increased mana cost efficiency")
                && !low.contains("curses")
                && !low.contains("totems")
            {
                totals[StatFamily::ManaEff as usize] += val;
            } else if low.contains("more spell damage")
                && !low.contains("cost life")
                && !low.contains("parried")
            {
                totals[StatFamily::MoreSpellDmg as usize] += val;
            } else if low.contains("increased movement speed") && !low.contains("minions") {
                let slot = &mut totals[StatFamily::MoveSpeed as usize];
                *slot = slot.max(val);
            } else if low.contains("to spirit") && !low.contains("increased") {
                totals[StatFamily::Spirit as usize] += val;
            } else if low.contains("increased rarity of items found") {
                totals[StatFamily::Rarity as usize] += val;
            } else if low.contains("to maximum life") && !low.contains("minions") {
                totals[StatFamily::Life as usize] += val;
            } else if low.contains("to all elemental resistances") && !low.contains("minions") {
                totals[StatFamily::EleRes as usize] += val * 3.0;
            } else if (low.contains("to fire resistance")
                || low.contains("to cold resistance")
                || low.contains("to lightning resistance"))
                && !low.contains("minions")
            {
                totals[StatFamily::EleRes as usize] += val;
            } else if low.contains("to chaos resistance") && !low.contains("minions") {
                totals[StatFamily::ChaosRes as usize] += val;
            } else if low.contains("to all attributes") {
                totals[StatFamily::Attrs as usize] += val * 3.0;
            } else if low.contains("to strength")
                || low.contains("to dexterity")
                || low.contains("to intelligence")
            {
                totals[StatFamily::Attrs as usize] += val;
            }
        }
    }

    (totals, minion_desec)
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
        StatFamily::MoveSpeed => {
            (low.contains("increased movement speed") && !low.contains("minions"))
                || low.contains("pseudo_increased_movement_speed")
        }
        StatFamily::Spirit => {
            (low.contains("to spirit") && !low.contains("increased"))
                || low.contains("pseudo_total_spirit")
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
    Single { id: &'static str, min_v: u64 },
    MoreSpellCount { min_v: u64 },
}

struct CandidateStatFilter {
    order: usize,
    score: f64,
    cost: usize,
    label: String,
    kind: CandidateStatKind,
}

/// Build a clean, rate-limit-safe PoE2 Trade2 search query (max 4 stat filters, `securable`,
/// `sort: price asc`) from a parsed item summary.
pub fn build_live_comp_search_query(input: &LiveCompQueryInput) -> BuiltLiveCompQuery {
    let mut filter_summary: Vec<String> = Vec::new();
    let mut filters_obj = serde_json::Map::new();

    // 1) Type filters (category + nonunique)
    let mut type_f = serde_json::Map::new();
    type_f.insert("rarity".to_string(), json_option("nonunique"));
    if let Some(cat) = slot_key_to_trade2_category(&input.slot_key) {
        type_f.insert("category".to_string(), json_option(cat));
        filter_summary.push(cat.to_string());
    }
    insert_filter_section(&mut filters_obj, "type_filters", type_f);

    // 2) Equipment filters (0.95x on 400+ ES cliff, 0.90x on 350+ ES / 600+ DPS, 0.85x below)
    let mut equip_f = serde_json::Map::new();
    let mut push_equip_min = |key: &str, label: &str, val: f64, thresh: f64, mult: f64| {
        if val >= thresh {
            let min_v = (val * mult).floor() as u64;
            equip_f.insert(key.to_string(), json_min(min_v));
            filter_summary.push(format!("{label}>={min_v}"));
        }
    };
    let es_mult = if input.es >= 400.0 {
        0.95
    } else if input.es >= 350.0 {
        0.90
    } else {
        0.85
    };
    let dps_mult = if input.total_dps >= 600.0 { 0.90 } else { 0.85 };
    push_equip_min("es", "ES", input.es, 80.0, es_mult);
    push_equip_min("ev", "EV", input.ev, 120.0, 0.85);
    push_equip_min("ar", "AR", input.ar, 120.0, 0.85);
    push_equip_min("dps", "DPS", input.total_dps, 150.0, dps_mult);
    insert_filter_section(&mut filters_obj, "equipment_filters", equip_f);

    // 3) Misc filters (corrupted flag + ilvl floor for high-tier craft bases)
    let mut misc_f = serde_json::Map::new();
    misc_f.insert(
        "corrupted".to_string(),
        json_option(if input.corrupted { "true" } else { "false" }),
    );
    if input.corrupted {
        filter_summary.push("corrupted".to_string());
    }
    let min_ilvl = if input.ilvl >= 82 && input.slot_key.to_ascii_lowercase().starts_with("boots") {
        Some(82u8)
    } else if input.ilvl >= 80 {
        Some(input.ilvl.saturating_sub(2))
    } else {
        None
    };
    if let Some(min_ilvl) = min_ilvl {
        misc_f.insert("ilvl".to_string(), json_min(min_ilvl as u64));
        filter_summary.push(format!("ilvl>={min_ilvl}"));
    }
    insert_filter_section(&mut filters_obj, "misc_filters", misc_f);

    // Chase implicit base filtering (`query.type`) for high-value implicit bases
    let chase_base = CHASE_IMPLICIT_BASES
        .iter()
        .copied()
        .find(|b| b.eq_ignore_ascii_case(input.base_type.trim()));
    if let Some(base) = chase_base {
        filter_summary.push(base.to_string());
    }

    // 4) Extract high-signal stat filters (strictly <= MAX_UNAUTH_STAT_FILTERS = 4 across all groups)
    let (totals, minion_desec) = extract_stat_family_totals(input);

    // Priority-ordered candidate stat filters (boosted by `poe2price -m` mod multipliers when present;
    // strictly capped at MAX_UNAUTH_STAT_FILTERS = 4 across `and` + optional `count` group).
    let mut candidates: Vec<CandidateStatFilter> = Vec::new();
    for spec in STAT_FILTER_SPECS {
        let val = totals[spec.family as usize];
        if val < spec.threshold {
            continue;
        }
        let min_v = ((val * spec.scale).floor() as u64).max(spec.min_floor);
        if min_v == 0 {
            continue;
        }
        let id = if spec.family == StatFamily::MinionLvl && minion_desec {
            STAT_MINION_LVL_DES
        } else {
            spec.stat_id
        };
        let order = candidates.len();
        let score = spec.base_priority + poe2price_priority_delta(spec.family, &input.mod_factors);
        let (cost, kind) = if spec.family == StatFamily::MoreSpellDmg {
            (
                STAT_MORE_SPELL_DMG_IDS.len(),
                CandidateStatKind::MoreSpellCount { min_v },
            )
        } else {
            (1, CandidateStatKind::Single { id, min_v })
        };
        candidates.push(CandidateStatFilter {
            order,
            score,
            cost,
            label: format!("{}{min_v}{}", spec.prefix, spec.suffix),
            kind,
        });
    }

    // Rank highest priority score first; exact baseline order breaks ties when `mod_factors` is empty
    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.order.cmp(&b.order))
    });

    let mut stat_filters: Vec<serde_json::Value> = Vec::new();
    let mut extra_stat_groups: Vec<serde_json::Value> = Vec::new();
    let mut extra_summary_labels: Vec<String> = Vec::new();
    let mut used_stat_slots: usize = 0;

    for cand in candidates {
        if used_stat_slots + cand.cost > MAX_UNAUTH_STAT_FILTERS {
            continue;
        }
        match cand.kind {
            CandidateStatKind::Single { id, min_v } => {
                stat_filters.push(json_stat_min(id, min_v));
                filter_summary.push(cand.label);
            }
            CandidateStatKind::MoreSpellCount { min_v } => {
                let count_filters: Vec<serde_json::Value> = STAT_MORE_SPELL_DMG_IDS
                    .iter()
                    .map(|id| json_stat_min(id, min_v))
                    .collect();
                extra_stat_groups.push(serde_json::json!({
                    "type": "count",
                    "value": { "min": 1 },
                    "filters": count_filters
                }));
                extra_summary_labels.push(cand.label);
            }
        }
        used_stat_slots += cand.cost;
    }
    filter_summary.extend(extra_summary_labels);

    let mut stat_groups: Vec<serde_json::Value> = vec![serde_json::json!({
        "type": "and",
        "filters": stat_filters
    })];
    stat_groups.extend(extra_stat_groups);

    let mut query_inner = serde_json::Map::new();
    query_inner.insert("status".to_string(), json_option("securable"));
    if let Some(base) = chase_base {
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
