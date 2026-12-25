//! Trade2 `/fetch` JSON listing parser (`parse_trade2_surface_entry`) and per-slot
//! suffix/secondary quality scoring functions.

#![forbid(unsafe_code)]

use crate::live_comps::{extract_listing_key_stats, strip_poe2_markup};
use crate::live_surface::types::{
    SurfaceListing, convert_price_to_div, format_price_label, parse_iso8601_utc_secs,
};
use poe2_craft_solver::base_items::BaseItemSpec;
use poe2_craft_solver::parser::extract_midpoint_int;
use poe2_craft_solver::state::iron_rune_pct_per_socket;
use poe2_craft_solver::{compute_belt_flask_score, compute_mod_minion_score, lookup_base};

/// PoE2 1.0 Greater Iron Rune local `% increased Physical Damage` per socket on Martial Weapons
/// (Armour pieces use `GREATER_IRON_RUNE_PCT = 18` via `iron_rune_pct_per_socket`).
pub(crate) const WEAPON_GREATER_IRON_RUNE_PCT: i32 = 25;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum ParsedSlotKind {
    Boots,
    Gloves,
    Helmet,
    Body,
    Focus,
    Shield,
    Amulet,
    Ring,
    Belt,
    Wand,
    Crossbow,
    Bow,
    Quarterstaff,
    TwoHandSword,
    Sceptre,
    Quiver,
    Jewel,
    OtherAtkWeapon { two_hand: bool },
    Other,
}

#[inline]
fn has_word(hay: &str, word: &str) -> bool {
    hay.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == word)
}

fn classify_slot_from_base_spec(spec: &BaseItemSpec) -> Option<ParsedSlotKind> {
    let ic = spec.item_class.trim();
    if ic.eq_ignore_ascii_case("Boots") {
        Some(ParsedSlotKind::Boots)
    } else if ic.eq_ignore_ascii_case("Gloves") {
        Some(ParsedSlotKind::Gloves)
    } else if ic.eq_ignore_ascii_case("Helmets") {
        Some(ParsedSlotKind::Helmet)
    } else if ic.eq_ignore_ascii_case("Body Armours") {
        Some(ParsedSlotKind::Body)
    } else if ic.eq_ignore_ascii_case("Foci") {
        Some(ParsedSlotKind::Focus)
    } else if ic.eq_ignore_ascii_case("Shields") || ic.eq_ignore_ascii_case("Bucklers") {
        Some(ParsedSlotKind::Shield)
    } else if ic.eq_ignore_ascii_case("Amulets") {
        Some(ParsedSlotKind::Amulet)
    } else if ic.eq_ignore_ascii_case("Rings") {
        Some(ParsedSlotKind::Ring)
    } else if ic.eq_ignore_ascii_case("Belts") {
        Some(ParsedSlotKind::Belt)
    } else if ic.eq_ignore_ascii_case("Wands") {
        Some(ParsedSlotKind::Wand)
    } else if ic.eq_ignore_ascii_case("Crossbows") {
        Some(ParsedSlotKind::Crossbow)
    } else if ic.eq_ignore_ascii_case("Bows") {
        Some(ParsedSlotKind::Bow)
    } else if ic.eq_ignore_ascii_case("Quarterstaves") || ic.eq_ignore_ascii_case("Talismans") {
        Some(ParsedSlotKind::Quarterstaff)
    } else if ic.eq_ignore_ascii_case("Two Hand Swords") {
        Some(ParsedSlotKind::TwoHandSword)
    } else if ic.eq_ignore_ascii_case("Sceptres") {
        Some(ParsedSlotKind::Sceptre)
    } else if ic.eq_ignore_ascii_case("Quivers") {
        Some(ParsedSlotKind::Quiver)
    } else if ic.eq_ignore_ascii_case("Jewels") {
        Some(ParsedSlotKind::Jewel)
    } else if ic.eq_ignore_ascii_case("Two Hand Axes") || ic.eq_ignore_ascii_case("Two Hand Maces")
    {
        Some(ParsedSlotKind::OtherAtkWeapon { two_hand: true })
    } else if ic.eq_ignore_ascii_case("One Hand Swords")
        || ic.eq_ignore_ascii_case("One Hand Axes")
        || ic.eq_ignore_ascii_case("One Hand Maces")
        || ic.eq_ignore_ascii_case("Flails")
        || ic.eq_ignore_ascii_case("Spears")
        || ic.eq_ignore_ascii_case("Claws")
        || ic.eq_ignore_ascii_case("Daggers")
    {
        Some(ParsedSlotKind::OtherAtkWeapon { two_hand: false })
    } else {
        None
    }
}

fn classify_parsed_slot_kind(
    base_spec: Option<&BaseItemSpec>,
    source_query: &str,
    subcat_low: &str,
    bt_low: &str,
) -> ParsedSlotKind {
    // 1. Canonical base-type database lookup ALWAYS takes precedence so base names such as
    //    `Jewelled Gloves`, `Belted Coat`, `Ring Mail`, `Ring Flail`, `Crown Mace`, `Bastard Sword`,
    //    `Montante`, `Khanda`, `Fists of Stone`, `Grand Manchettes`, `Tethering Bands`,
    //    `Runic Fork`, and all 8 Jewels NEVER suffer substring collisions!
    if let Some(kind) = base_spec.and_then(classify_slot_from_base_spec) {
        return kind;
    }

    // 2. Fallback to authoritative Trade2 `source_query` tag prefixes when `lookup_base` misses.
    if source_query.starts_with("bdi_")
        || source_query.starts_with("s1_")
        || source_query.starts_with("s2_")
    {
        return ParsedSlotKind::Boots;
    }
    if source_query.starts_with("gstr_")
        || source_query.starts_with("gstrdex_")
        || source_query.starts_with("g1_")
        || source_query.starts_with("g2_")
    {
        return ParsedSlotKind::Gloves;
    }
    if source_query.starts_with("h_") {
        return ParsedSlotKind::Helmet;
    }
    if source_query.starts_with("b_") {
        return ParsedSlotKind::Body;
    }
    if source_query.starts_with("f_") {
        return ParsedSlotKind::Focus;
    }
    if source_query.starts_with("tsh_") || source_query.starts_with("csh_") {
        return ParsedSlotKind::Shield;
    }
    if source_query.starts_with("a_") {
        return ParsedSlotKind::Amulet;
    }
    if source_query.starts_with("rg_") {
        return ParsedSlotKind::Ring;
    }
    if source_query.starts_with("bl_") {
        return ParsedSlotKind::Belt;
    }
    if source_query.starts_with("wd_") {
        return ParsedSlotKind::Wand;
    }
    if source_query.starts_with("xb_") {
        return ParsedSlotKind::Crossbow;
    }
    if source_query.starts_with("bw_") {
        return ParsedSlotKind::Bow;
    }
    if source_query.starts_with("qs_") {
        return ParsedSlotKind::Quarterstaff;
    }
    if source_query.starts_with("tws_") {
        return ParsedSlotKind::TwoHandSword;
    }
    if source_query.starts_with("sc_") {
        return ParsedSlotKind::Sceptre;
    }
    if source_query.starts_with("qv_") {
        return ParsedSlotKind::Quiver;
    }
    if source_query.starts_with("jw_") {
        return ParsedSlotKind::Jewel;
    }

    // 3. Trade2 `extended.subcategories[0]` fallback.
    match subcat_low {
        "boots" => return ParsedSlotKind::Boots,
        "gloves" => return ParsedSlotKind::Gloves,
        "helmet" => return ParsedSlotKind::Helmet,
        "chest" | "body" | "bodyarmour" => return ParsedSlotKind::Body,
        "focus" | "foci" => return ParsedSlotKind::Focus,
        "shield" | "buckler" => return ParsedSlotKind::Shield,
        "amulet" => return ParsedSlotKind::Amulet,
        "ring" => return ParsedSlotKind::Ring,
        "belt" => return ParsedSlotKind::Belt,
        "wand" => return ParsedSlotKind::Wand,
        "crossbow" => return ParsedSlotKind::Crossbow,
        "bow" => return ParsedSlotKind::Bow,
        "warstaff" | "quarterstaff" | "talisman" => return ParsedSlotKind::Quarterstaff,
        "twosword" => return ParsedSlotKind::TwoHandSword,
        "sceptre" => return ParsedSlotKind::Sceptre,
        "quiver" => return ParsedSlotKind::Quiver,
        "jewel" => return ParsedSlotKind::Jewel,
        "twoaxe" | "twomace" => return ParsedSlotKind::OtherAtkWeapon { two_hand: true },
        "onesword" | "oneaxe" | "onemace" | "flail" | "spear" | "claw" | "dagger" => {
            return ParsedSlotKind::OtherAtkWeapon { two_hand: false };
        }
        _ => {}
    }

    // 4. Whole-word / tail-noun heuristic fallback for unknown synthetic base types.
    let last_word = bt_low
        .split(|c: char| !c.is_ascii_alphanumeric())
        .rfind(|w| !w.is_empty())
        .unwrap_or("");
    match last_word {
        "crossbow" => return ParsedSlotKind::Crossbow,
        "bow" => return ParsedSlotKind::Bow,
        "quarterstaff" | "talisman" => return ParsedSlotKind::Quarterstaff,
        "greatsword" | "claymore" | "flamberge" | "zweihander" | "broadblade" | "longsword"
        | "montante" | "khanda" => return ParsedSlotKind::TwoHandSword,
        "sword"
            if has_word(bt_low, "bastard")
                || bt_low.contains("two-hand")
                || bt_low.contains("two hand") =>
        {
            return ParsedSlotKind::TwoHandSword;
        }
        "sceptre" => return ParsedSlotKind::Sceptre,
        "wand" => return ParsedSlotKind::Wand,
        "fork" if has_word(bt_low, "runic") => return ParsedSlotKind::Wand,
        "quiver" => return ParsedSlotKind::Quiver,
        "focus" | "foci" => return ParsedSlotKind::Focus,
        "shield" | "buckler" | "targe" => return ParsedSlotKind::Shield,
        "amulet" => return ParsedSlotKind::Amulet,
        "ring" | "rings" | "signet" => return ParsedSlotKind::Ring,
        "belt" | "sash" => return ParsedSlotKind::Belt,
        "jewel" | "sapphire" | "ruby" | "emerald" | "diamond" => return ParsedSlotKind::Jewel,
        "gloves" | "glove" | "gauntlets" | "gauntlet" | "mitts" | "cuffs" | "wraps"
        | "bracers" | "manchettes" | "bands" => return ParsedSlotKind::Gloves,
        "boots" | "boot" | "greaves" | "slippers" | "sandals" | "shoes" | "leggings"
        | "sabaton" | "sabatons" => return ParsedSlotKind::Boots,
        "tiara" | "circlet" | "crown" | "diadem" | "veil" | "mask" | "helm" | "helmet"
        | "hood" | "visor" | "cap" => return ParsedSlotKind::Helmet,
        "robe" | "raiment" | "mantle" | "vestment" | "coat" | "mail" | "armour" | "cuirass"
        | "plate" | "garb" | "tunic" | "jacket" | "doublet" | "regalia" => {
            return ParsedSlotKind::Body;
        }
        "sledge" | "maul" | "greataxe" | "halberd" | "glaive" => {
            return ParsedSlotKind::OtherAtkWeapon { two_hand: true };
        }
        "mace" | "flail" | "axe" | "dagger" | "claw" | "spear" | "club" | "sword" => {
            return ParsedSlotKind::OtherAtkWeapon { two_hand: false };
        }
        _ => {}
    }

    if bt_low == "fists of stone" || has_word(bt_low, "gloves") || has_word(bt_low, "gauntlets") {
        ParsedSlotKind::Gloves
    } else if has_word(bt_low, "boots") || has_word(bt_low, "greaves") {
        ParsedSlotKind::Boots
    } else if has_word(bt_low, "crossbow") {
        ParsedSlotKind::Crossbow
    } else if has_word(bt_low, "bow") {
        ParsedSlotKind::Bow
    } else if has_word(bt_low, "quarterstaff") {
        ParsedSlotKind::Quarterstaff
    } else if has_word(bt_low, "sceptre") {
        ParsedSlotKind::Sceptre
    } else if has_word(bt_low, "quiver") {
        ParsedSlotKind::Quiver
    } else if has_word(bt_low, "focus") || has_word(bt_low, "foci") {
        ParsedSlotKind::Focus
    } else if has_word(bt_low, "amulet") {
        ParsedSlotKind::Amulet
    } else if has_word(bt_low, "belt") {
        ParsedSlotKind::Belt
    } else if has_word(bt_low, "wand") {
        ParsedSlotKind::Wand
    } else if has_word(bt_low, "jewel") {
        ParsedSlotKind::Jewel
    } else if has_word(bt_low, "ring") {
        ParsedSlotKind::Ring
    } else {
        ParsedSlotKind::Other
    }
}

/// Extract midpoint of `"adds X to Y ..."` attack damage lines for weapon DPS normalization.
pub(crate) fn parse_added_range_mid(low: &str) -> f64 {
    let mut nums: Vec<f64> = Vec::new();
    let mut cur = String::new();
    for ch in low.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>() {
                nums.push(v);
                if nums.len() >= 2 {
                    break;
                }
            }
            cur.clear();
        }
    }
    if nums.len() < 2
        && !cur.is_empty()
        && let Ok(v) = cur.parse::<f64>()
    {
        nums.push(v);
    }
    match nums.as_slice() {
        [a, b, ..] => 0.5 * (a + b),
        [a] => *a,
        _ => 0.0,
    }
}

/// Extract exact `f64` value (or midpoint of `a-b` / `a to b`) preserving decimals such as
/// local weapon `+4.52% to Critical Hit Chance`.
#[inline]
pub(crate) fn parse_first_f64(low: &str) -> f64 {
    let mut nums: Vec<f64> = Vec::new();
    let mut cur = String::new();
    for ch in low.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>() {
                nums.push(v);
                if nums.len() >= 2 {
                    break;
                }
            }
            cur.clear();
        }
    }
    if nums.len() < 2
        && !cur.is_empty()
        && let Ok(v) = cur.parse::<f64>()
    {
        nums.push(v);
    }
    match nums.as_slice() {
        [a, b, ..] if low.contains(" to ") || low.contains('-') => 0.5 * (a + b),
        [a, ..] => *a,
        _ => 0.0,
    }
}

/// Extract normalized [`SurfaceListing`] from one GGG Trade2 `/fetch` result JSON object.
pub fn parse_trade2_surface_entry(
    entry: &serde_json::Value,
    chaos_per_div: f64,
    ex_per_div: f64,
    source_query: &str,
) -> Option<SurfaceListing> {
    let id = entry.get("id")?.as_str()?.to_string();
    let item = entry.get("item")?;
    let listing = entry.get("listing")?;
    let price = listing.get("price")?;
    let amount = price.get("amount")?.as_f64()?;
    let currency = price.get("currency")?.as_str()?.to_string();
    if !amount.is_finite() || amount <= 0.0 {
        return None;
    }
    let price_div = convert_price_to_div(amount, &currency, chaos_per_div, ex_per_div);
    if !price_div.is_finite() || price_div <= 0.0 || price_div > 500.0 {
        return None;
    }
    let corrupted = item
        .get("corrupted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if corrupted {
        return None;
    }

    let name = strip_poe2_markup(item.get("name").and_then(|v| v.as_str()).unwrap_or(""))
        .trim()
        .to_string();
    let base_type = strip_poe2_markup(item.get("baseType").and_then(|v| v.as_str()).unwrap_or(""))
        .trim()
        .to_string();
    let ilvl = item
        .get("ilvl")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(100) as u8;
    let sockets = item
        .get("sockets")
        .and_then(|v| v.as_array())
        .map(|a| a.len().min(6) as u8)
        .unwrap_or(0);

    let mut quality = 0u8;
    let mut quality_is_minion = false;
    if let Some(arr) = item.get("properties").and_then(|v| v.as_array()) {
        for pr in arr {
            let nm = strip_poe2_markup(pr.get("name").and_then(|s| s.as_str()).unwrap_or(""))
                .to_ascii_lowercase();
            if nm.contains("quality") {
                if nm.contains("minion") {
                    quality_is_minion = true;
                }
                let val_s = pr
                    .get("values")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                quality = quality.max(extract_midpoint_int(val_s).min(100) as u8);
            }
        }
    }

    let mut fractured = item
        .get("fractured")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || item
            .get("fracturedMods")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
        || item
            .get("extended")
            .and_then(|e| e.get("hashes"))
            .and_then(|h| h.get("fractured"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
    let mut crafted = item
        .get("craftedMods")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
        || item
            .get("extended")
            .and_then(|e| e.get("hashes"))
            .and_then(|h| h.get("crafted"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
    let mut desecrated = item
        .get("desecratedMods")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
        || item
            .get("extended")
            .and_then(|e| e.get("hashes"))
            .and_then(|h| h.get("desecrated"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());

    let listed_es = item
        .get("extended")
        .and_then(|e| e.get("es"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_ev = item
        .get("extended")
        .and_then(|e| e.get("ev"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_ar = item
        .get("extended")
        .and_then(|e| e.get("ar"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_dps = item
        .get("extended")
        .and_then(|e| e.get("dps"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_pdps = item
        .get("extended")
        .and_then(|e| e.get("pdps"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_edps = item
        .get("extended")
        .and_then(|e| e.get("edps"))
        .and_then(|v| v.as_f64())
        .filter(|&v| v > 0.0)
        .unwrap_or_else(|| (listed_dps - listed_pdps).max(0.0));
    let subcat_low = item
        .get("extended")
        .and_then(|e| e.get("subcategories"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Keep pure ES items for pure-ES surfaces (skip hybrid AR/ES or EV/ES bases),
    // while preserving hybrid Boots (`bdi_*`), hybrid Gloves (`g1_hyb_*` / `g2_hyb_*`),
    // STR Gloves (`gstr_*`), and AR/EV Gloves (`gstrdex_*`).
    let is_hybrid_boots_query = source_query.starts_with("bdi_");
    let is_hybrid_gloves_query =
        source_query.starts_with("g1_hyb_") || source_query.starts_with("g2_hyb_");
    let is_str_gloves_query = source_query.starts_with("gstr_");
    let is_str_dex_gloves_query = source_query.starts_with("gstrdex_");
    let is_tower_shield_query = source_query.starts_with("tsh_");
    let is_crest_shield_query = source_query.starts_with("csh_");
    let is_pure_es_query = !is_hybrid_boots_query
        && !is_hybrid_gloves_query
        && !is_str_gloves_query
        && !is_str_dex_gloves_query
        && !is_tower_shield_query
        && !is_crest_shield_query
        && (source_query.starts_with("s1_")
            || source_query.starts_with("s2_")
            || source_query.starts_with("g1_")
            || source_query.starts_with("g2_")
            || source_query.starts_with("h_")
            || source_query.starts_with("f_")
            || source_query.starts_with("b_"));
    if is_pure_es_query && (listed_ev > 0.0 || listed_ar > 0.0) {
        return None;
    }
    if is_hybrid_boots_query && (listed_ar > 0.0 || listed_ev <= 0.0 || listed_es <= 0.0) {
        return None;
    }
    if is_str_gloves_query && (listed_ev > 0.0 || listed_es > 0.0) {
        return None;
    }
    if is_str_dex_gloves_query && (listed_es > 0.0 || listed_ar <= 0.0 || listed_ev <= 0.0) {
        return None;
    }
    if is_tower_shield_query && (listed_ev > 0.0 || listed_es > 0.0 || listed_ar <= 0.0) {
        return None;
    }
    if is_crest_shield_query && (listed_ev > 0.0 || listed_ar <= 0.0 || listed_es <= 0.0) {
        return None;
    }

    let bt_low = base_type.to_ascii_lowercase();
    let base_spec = lookup_base(&base_type);
    let slot_kind = classify_parsed_slot_kind(base_spec, source_query, &subcat_low, &bt_low);
    let is_focus = slot_kind == ParsedSlotKind::Focus;
    let is_boots = slot_kind == ParsedSlotKind::Boots;
    let is_gloves = slot_kind == ParsedSlotKind::Gloves;
    let is_str_gloves = is_gloves
        && (is_str_gloves_query
            || base_spec.is_some_and(|s| s.ar > 0.0 && s.es == 0.0 && s.ev == 0.0)
            || (base_spec.is_none_or(|s| s.ar == 0.0 && s.es == 0.0 && s.ev == 0.0)
                && (bt_low.contains("mitts")
                    || (listed_ar > 0.0 && listed_es == 0.0 && listed_ev == 0.0))));
    let is_str_dex_gloves = is_gloves
        && !is_str_gloves
        && (is_str_dex_gloves_query
            || base_spec.is_some_and(|s| s.ar > 0.0 && s.ev > 0.0 && s.es == 0.0)
            || (base_spec.is_none_or(|s| s.ar == 0.0 && s.es == 0.0 && s.ev == 0.0)
                && listed_ar > 0.0
                && listed_ev > 0.0
                && listed_es == 0.0));
    let is_helmet = slot_kind == ParsedSlotKind::Helmet;
    let is_body = slot_kind == ParsedSlotKind::Body;
    let is_shield = slot_kind == ParsedSlotKind::Shield;
    let is_tower_shield = is_shield
        && (is_tower_shield_query
            || base_spec.is_some_and(|s| s.ar > 0.0 && s.es == 0.0 && s.ev == 0.0)
            || (base_spec.is_none_or(|s| s.ar == 0.0 && s.es == 0.0 && s.ev == 0.0)
                && (bt_low.contains("tower shield")
                    || (listed_ar > 0.0 && listed_es == 0.0 && listed_ev == 0.0))));
    let is_crest_shield = is_shield
        && !is_tower_shield
        && (is_crest_shield_query
            || base_spec.is_some_and(|s| s.ar > 0.0 && s.es > 0.0 && s.ev == 0.0)
            || (base_spec.is_none_or(|s| s.ar == 0.0 && s.es == 0.0 && s.ev == 0.0)
                && (bt_low.contains("crest")
                    || (listed_ar > 0.0 && listed_es > 0.0 && listed_ev == 0.0))));
    let is_amulet = slot_kind == ParsedSlotKind::Amulet;
    let is_crossbow = slot_kind == ParsedSlotKind::Crossbow;
    let is_bow = slot_kind == ParsedSlotKind::Bow;
    let is_quarterstaff = slot_kind == ParsedSlotKind::Quarterstaff;
    let is_2h_sword = slot_kind == ParsedSlotKind::TwoHandSword;
    let is_sceptre = slot_kind == ParsedSlotKind::Sceptre;
    let is_ring = slot_kind == ParsedSlotKind::Ring;
    let is_belt = slot_kind == ParsedSlotKind::Belt;
    let is_wand = slot_kind == ParsedSlotKind::Wand;
    let is_quiver = slot_kind == ParsedSlotKind::Quiver;
    let is_jewel = slot_kind == ParsedSlotKind::Jewel;
    let is_2h_atk_weapon = matches!(
        slot_kind,
        ParsedSlotKind::TwoHandSword
            | ParsedSlotKind::Crossbow
            | ParsedSlotKind::Bow
            | ParsedSlotKind::Quarterstaff
            | ParsedSlotKind::OtherAtkWeapon { two_hand: true }
    );
    let is_atk_weapon = is_2h_atk_weapon
        || matches!(slot_kind, ParsedSlotKind::OtherAtkWeapon { two_hand: false });

    // Collect explicit / desecrated / fractured / crafted mod lines (EXCLUDING runeMods so
    // socketed Resistance Runes do not inflate eff_res_score or distort projected ES/AR!).
    let mut flat_es = 0i32;
    let mut inc_es = 0i32;
    let mut flat_ar = 0i32;
    let mut inc_ar = 0i32;
    let mut flat_ev = 0i32;
    let mut inc_ev = 0i32;
    let mut pct_max_es = 0.0f64;
    let mut global_def = 0.0f64;
    let mut phys_pct = 0i32;
    let mut flat_phys = 0.0f64;
    let mut flat_ele = 0.0f64;
    let mut max_life = 0.0f64;
    let mut max_mana = 0.0f64;
    let mut charm_slots = 0u8;
    let mut minion_score = 0.0f64;
    let mut minion_crit_chance = 0.0f64;
    let mut minion_crit_damage = 0.0f64;
    let mut minion_dmg = 0.0f64;
    let mut minion_speed = 0.0f64;
    let mut minion_life = 0.0f64;
    let mut has_melee_splash = false;
    let mut flask_score = 0.0f64;
    let mut ms = 0u8;
    let mut has_horror = false;
    let mut has_cbf = false;
    let mut has_chill_imm = false;
    let mut has_cb_imm = false;
    let mut has_life_as_es = false;
    let mut has_eldra_cull = false;
    let mut has_eldra_focus = false;
    let mut has_eldra_totem = false;
    let mut has_eldra_shield = false;
    let mut shield_pdr = 0.0f64;
    let mut shield_block = 0.0f64;
    let mut armour_to_ele = 0.0f64;
    let mut has_sevira = false;
    let mut has_max_quality_20 = false;
    let mut rithva_reseff = 0.0f64;
    let mut has_grenade = is_crossbow
        && (source_query.contains("desec") || source_query.contains("grenade"));
    let mut ele_res = 0.0f64;
    let mut chaos_res = 0.0f64;
    let mut int_attr = 0.0f64;
    let mut str_attr = 0.0f64;
    let mut dex_attr = 0.0f64;
    let mut rarity = 0.0f64;
    let mut minion_skills = 0u8;
    let mut spell_skills = 0u8;
    let mut melee_skills = 0u8;
    let mut proj_skills = 0u8;
    let mut all_skills = 0u8;
    let mut cast_speed = 0.0f64;
    let mut atk_speed = 0.0f64;
    let mut local_atk_speed = 0.0f64;
    let mut es_recharge = 0.0f64;
    let mut crit_score = 0.0f64;
    let mut crit_multi = 0.0f64;
    let mut base_crit_chance = 0.0f64;
    let mut spell_crit_chance = 0.0f64;
    let mut spell_crit_damage = 0.0f64;
    let mut more_spell_dmg = 0.0f64;
    let mut spell_dmg_inc = 0.0f64;
    let mut ele_dmg_inc = 0.0f64;
    let mut extra_ele_dmg = 0.0f64;
    let mut add_proj_chance = 0.0f64;
    let mut cooldown_recovery = 0.0f64;
    let mut ally_dmg = 0.0f64;
    let mut ally_speed = 0.0f64;
    let mut ally_crit = 0.0f64;
    let mut flat_atk_dmg = 0.0f64;
    let mut proj_speed = 0.0f64;
    let mut bow_dmg = 0.0f64;
    let mut has_ulaman_proj_to_bow = is_quiver && source_query == "qv_ulaman_bow";
    let mut spirit = 0.0f64;
    let mut affix_count = 0u8;

    for field in [
        "explicitMods",
        "desecratedMods",
        "fracturedMods",
        "craftedMods",
    ] {
        let Some(arr) = item.get(field).and_then(|v| v.as_array()) else {
            continue;
        };
        affix_count = affix_count.saturating_add(arr.len().min(6) as u8).min(6);
        for mv in arr {
            let mut line_is_frac = field == "fracturedMods";
            let mut line_is_desec = field == "desecratedMods";
            if let Some(dom) = mv.get("domain").and_then(|d| d.as_str()) {
                match dom {
                    "fractured" => {
                        fractured = true;
                        line_is_frac = true;
                    }
                    "crafted" => crafted = true,
                    "desecrated" => {
                        desecrated = true;
                        line_is_desec = true;
                    }
                    _ => {}
                }
            }
            if mv
                .get("flags")
                .and_then(|f| f.get("fractured"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                fractured = true;
                line_is_frac = true;
            }
            let Some(raw) = mv
                .as_str()
                .or_else(|| mv.get("description").and_then(|d| d.as_str()))
            else {
                continue;
            };
            let clean = strip_poe2_markup(raw);
            for line in clean.split('\n') {
                let low = line.trim().to_ascii_lowercase();
                if low.is_empty() {
                    continue;
                }
                let v = extract_midpoint_int(&low) as f64;
                if low.contains("effect of socketed augment") {
                    if v >= 50.0 || v == 0.0 {
                        has_horror = true;
                    }
                    continue;
                }
                if low.contains("to maximum quality") {
                    has_max_quality_20 = true;
                    continue;
                }
                if low.contains("reservation efficiency of skills")
                    || low.contains("skill reservation efficiency")
                {
                    rithva_reseff += v.max(5.0);
                    continue;
                }
                if low.contains("cannot be frozen") {
                    has_cbf = true;
                    continue;
                }
                if low.contains("immune to chill") {
                    has_chill_imm = true;
                    continue;
                }
                if low.contains("corrupted blood cannot be inflicted") {
                    has_cb_imm = true;
                    continue;
                }
                if low.contains("maximum life as extra maximum energy shield") {
                    has_life_as_es = true;
                    continue;
                }
                if low.contains("critical strikes have culling strike") {
                    has_eldra_cull = true;
                    continue;
                }
                if low.contains("increased cooldown recovery rate") {
                    cooldown_recovery += v;
                    if is_focus {
                        has_eldra_focus = true;
                    }
                    if is_shield {
                        has_eldra_shield = true;
                    }
                    continue;
                }
                if (is_focus || is_shield) && low.contains("reduced critical damage bonus") {
                    if is_focus {
                        has_eldra_focus = true;
                    }
                    if is_shield {
                        has_eldra_shield = true;
                    }
                    continue;
                }
                if (is_focus || is_shield)
                    && low.contains("maximum number of summoned totems")
                    && !low.contains("which cast")
                    && !low.contains("which use")
                {
                    if is_focus {
                        has_eldra_focus = true;
                    }
                    if is_shield {
                        has_eldra_shield = true;
                    }
                    has_eldra_totem = true;
                    continue;
                }
                if is_shield && low.contains("maximum block chance") {
                    if line_is_desec && !line_is_frac && v <= 2.0 {
                        shield_block += v * 10.0;
                    } else {
                        has_eldra_shield = true;
                    }
                    continue;
                }
                if is_shield
                    && low.contains("additional physical damage reduction")
                    && !low.contains("minion")
                {
                    shield_pdr += v;
                    continue;
                }
                if is_shield
                    && (low.contains("of armour also applies to elemental damage")
                        || low.contains("of armour also applies to chaos damage"))
                {
                    armour_to_ele += v;
                    continue;
                }
                if is_shield && low.contains("increased block") {
                    shield_block += v;
                    continue;
                }
                if is_belt
                    && (low.contains("bonuses gained from left equipped ring")
                        || low.contains("bonuses gained from right equipped ring")
                        || low.contains("mage's legacy")
                        || low.contains("grants skill: purity of"))
                {
                    has_sevira = true;
                    continue;
                }
                if low.contains("to level of all skills") {
                    all_skills = all_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all minion skills") {
                    minion_skills = minion_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all") && low.contains("spell skills") {
                    spell_skills = spell_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all attack skills") {
                    if is_crossbow || is_bow {
                        proj_skills = proj_skills.max((v.round() as u8).clamp(1, 5));
                    } else {
                        melee_skills = melee_skills.max((v.round() as u8).clamp(1, 5));
                    }
                    continue;
                }
                if low.contains("to level of all melee skills") {
                    melee_skills = melee_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all projectile skills") {
                    proj_skills = proj_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                // Crossbow & Two-Hand Sword Abyssal / Desecrated chase modifiers
                if is_crossbow {
                    if low.contains("grenade skills have") && low.contains("cooldown use") {
                        flat_atk_dmg += v.max(1.0) * 60.0;
                        has_grenade = true;
                        continue;
                    }
                    if low.contains("grenades have") && low.contains("activate a second time") {
                        flat_atk_dmg += v.max(15.0) * 3.0;
                        has_grenade = true;
                        continue;
                    }
                    if low.contains("increased grenade damage") {
                        flat_atk_dmg += v * 0.55;
                        has_grenade = true;
                        continue;
                    }
                    if low.contains("increased reload speed")
                        || (low.contains("reload") && low.contains("immediate"))
                    {
                        flat_atk_dmg += v;
                        continue;
                    }
                }
                if is_2h_sword
                    && (low.contains("from ready stance")
                        || low.contains("buried blades are in your presence")
                        || low.contains("empowered attacks deal"))
                    && low.contains("increased damage")
                {
                    flat_atk_dmg += v.max(45.0);
                    continue;
                }
                if is_atk_weapon {
                    if low.contains("increased physical damage") {
                        phys_pct += v.round() as i32;
                        continue;
                    }
                    if low.contains("adds ")
                        && low.contains("physical damage")
                        && !low.contains("to attacks")
                    {
                        flat_phys += parse_added_range_mid(&low);
                        continue;
                    }
                    if low.contains("adds ")
                        && (low.contains("fire damage")
                            || low.contains("cold damage")
                            || low.contains("lightning damage"))
                        && !low.contains("to attacks")
                    {
                        flat_ele += parse_added_range_mid(&low);
                        continue;
                    }
                }
                if (is_str_gloves || is_str_dex_gloves || is_tower_shield || is_crest_shield)
                    && !low.contains("armour break")
                    && !low.contains("applies to")
                    && !low.contains("from equipped")
                {
                    if low.contains("to armour") && !low.contains("increased") {
                        flat_ar += v.round() as i32;
                        continue;
                    }
                    if low.contains("to evasion rating") && !low.contains("increased") {
                        flat_ev += v.round() as i32;
                        continue;
                    }
                    if low.contains("increased armour") && low.contains("energy shield") {
                        inc_ar += v.round() as i32;
                        inc_es += v.round() as i32;
                        continue;
                    }
                    if low.contains("increased armour") && low.contains("evasion") {
                        inc_ar += v.round() as i32;
                        inc_ev += v.round() as i32;
                        continue;
                    }
                    if low.contains("increased armour") {
                        inc_ar += v.round() as i32;
                        continue;
                    }
                    if low.contains("increased evasion") {
                        inc_ev += v.round() as i32;
                        continue;
                    }
                }
                if low.contains("to maximum life")
                    && !low.contains("regen")
                    && !low.contains("leech")
                    && !low.contains("minion")
                {
                    max_life += v;
                } else if is_amulet
                    && low.contains("increased maximum life")
                    && !low.contains("minion")
                {
                    max_life += v * 8.0;
                }
                if low.contains("to maximum mana") && !low.contains("regen") && !low.contains("leech")
                {
                    max_mana += v;
                } else if (is_amulet || is_ring) && low.contains("increased maximum mana") {
                    max_mana += v * 8.0;
                }
                if low.contains("charm slot") {
                    charm_slots = charm_slots.max((v.round() as u8).min(6));
                }
                if is_belt || is_ring || is_amulet {
                    let ms_val = compute_mod_minion_score(&low, v as f32) as f64;
                    if ms_val > 0.0 {
                        minion_score += ms_val;
                        if low.contains("melee splash") {
                            has_melee_splash = true;
                        }
                        if low.contains("minions have")
                            && (low.contains("critical hit chance")
                                || low.contains("critical strike chance"))
                        {
                            minion_crit_chance += v;
                        } else if low.contains("minions have")
                            && (low.contains("critical damage bonus")
                                || low.contains("critical strike multiplier"))
                        {
                            minion_crit_damage += v;
                        } else if low.contains("minions have")
                            && low.contains("attack and cast speed")
                        {
                            minion_speed += v;
                        } else if low.contains("minions have") && low.contains("maximum life") {
                            minion_life += v;
                        } else if ((low.contains("minions deal") && low.contains("increased damage"))
                            || low.contains("increased minion damage"))
                            && !low.contains("if you've")
                            && !low.contains("recently")
                        {
                            minion_dmg += v;
                        }
                    }
                    if is_belt {
                        flask_score += compute_belt_flask_score(&low, v as f32) as f64;
                    }
                }
                if low.contains("allies in your presence") {
                    if (low.contains("additional") || low.contains("added"))
                        && low.contains("damage")
                    {
                        let mid = parse_added_range_mid(&low);
                        if mid > 0.0 {
                            flat_atk_dmg += mid;
                            ally_dmg += mid * 1.5;
                            if is_sceptre {
                                more_spell_dmg += mid * 1.5;
                            }
                        }
                        continue;
                    }
                    if low.contains("increased attack speed")
                        || low.contains("increased cast speed")
                    {
                        ally_speed += v;
                        if is_sceptre {
                            atk_speed += v;
                        }
                        continue;
                    }
                    if low.contains("critical") {
                        ally_crit += v;
                        if is_sceptre || is_jewel {
                            crit_score += v;
                        }
                        continue;
                    }
                    if low.contains("increased damage") {
                        ally_dmg += v;
                        if is_sceptre || is_jewel {
                            crit_score += v;
                        }
                        continue;
                    }
                }
                if is_sceptre || is_jewel {
                    if (low.contains("minions deal") && low.contains("increased damage"))
                        || low.contains("increased minion damage")
                    {
                        minion_dmg += v;
                        more_spell_dmg += v;
                        minion_score += v * 2.4;
                        continue;
                    }
                    if low.contains("minions have") && low.contains("attack and cast speed") {
                        minion_speed += v;
                        cast_speed += v * 2.0;
                        minion_score += v * 8.5;
                        continue;
                    }
                    if is_jewel && low.contains("minions have") {
                        if low.contains("maximum life") {
                            minion_life += v;
                            minion_score += v * 1.6;
                            more_spell_dmg += v * 0.6;
                            continue;
                        }
                        if low.contains("critical hit chance")
                            || low.contains("critical strike chance")
                        {
                            minion_crit_chance += v;
                            crit_score += v;
                            minion_score += v * 2.2;
                            continue;
                        }
                        if low.contains("critical damage bonus")
                            || low.contains("critical strike multiplier")
                        {
                            minion_crit_damage += v;
                            crit_multi += v;
                            crit_score += v;
                            minion_score += v * 2.8;
                            continue;
                        }
                        if low.contains("movement speed") {
                            minion_score += v * 2.5;
                            more_spell_dmg += v * 1.2;
                            continue;
                        }
                        if low.contains("resistance") {
                            let res_mult = if low.contains("all elemental resistance") {
                                1.6
                            } else {
                                0.8
                            };
                            minion_score += v * res_mult;
                            more_spell_dmg += v * 0.5;
                            continue;
                        }
                    }
                }
                if low.contains("increased global armour, evasion and energy shield")
                    || low.contains("increased global defences")
                {
                    global_def += v;
                    continue;
                }
                if low.contains("increased spell damage") && !low.contains("per ") {
                    spell_dmg_inc += v;
                    if is_wand {
                        more_spell_dmg += v * 0.7;
                    }
                    continue;
                }
                if !low.contains("minion")
                    && !low.contains("allies")
                    && !low.contains("with ")
                    && (low.contains("increased fire damage")
                        || low.contains("increased cold damage")
                        || low.contains("increased lightning damage")
                        || low.contains("increased chaos damage")
                        || low.contains("increased elemental damage"))
                {
                    ele_dmg_inc += v;
                    continue;
                }
                if is_quiver {
                    if low.contains("projectile speed also apply to damage with bows") {
                        has_ulaman_proj_to_bow = true;
                        continue;
                    }
                    if low.contains("increased projectile speed")
                        || low.contains("increased arrow speed")
                    {
                        proj_speed += v;
                        continue;
                    }
                    if low.contains("increased damage with bow") {
                        bow_dmg += v;
                        continue;
                    }
                }
                if (is_bow || is_quiver) && low.contains("additional projectile") {
                    if low.contains("chance") {
                        add_proj_chance += v;
                    } else if low.contains("fires an additional") {
                        add_proj_chance += 100.0;
                    }
                    continue;
                }
                if low.contains("gain ")
                    && low.contains("damage as extra")
                    && !low.contains("runic ward")
                    && !low.contains("maximum life as extra")
                {
                    extra_ele_dmg += v;
                    if is_atk_weapon || is_wand {
                        more_spell_dmg += v;
                    }
                    continue;
                }
                if low.contains("increased movement speed") && !low.contains("minion") {
                    ms = ms.max((v.round() as u8).min(60));
                    continue;
                }
                if low.contains("increased energy shield recharge rate")
                    || low.contains("faster start of energy shield recharge")
                {
                    es_recharge += v;
                    continue;
                }
                if low.contains("to spirit")
                    && !low.contains("reservation")
                    && !low.contains("minion")
                {
                    spirit += v;
                    continue;
                }
                if low.contains("to maximum energy shield")
                    && !low.contains("increased")
                    && !low.contains("minion")
                {
                    flat_es += v.round() as i32;
                    continue;
                }
                if low.contains("increased maximum energy shield")
                    && !low.contains("recharge")
                    && !low.contains("minion")
                {
                    pct_max_es += v;
                    continue;
                }
                if (low.contains("increased energy shield")
                    || (low.contains("increased ") && low.contains("and energy shield")))
                    && !low.contains("recharge")
                    && !low.contains("minion")
                    && !low.contains("maximum")
                    && !low.contains("from equipped")
                {
                    inc_es += v.round() as i32;
                    continue;
                }
                if low.contains("increased cast speed") && !low.contains("minion") {
                    cast_speed += v;
                    continue;
                }
                if low.contains("increased attack speed")
                    && !low.contains("minion")
                    && !low.contains("companion")
                {
                    let is_conditional = low.contains("recently")
                        || low.contains("if you've")
                        || low.contains("if you have")
                        || low.contains("while")
                        || low.contains("on kill")
                        || low.contains("after");
                    if !is_conditional {
                        local_atk_speed += v;
                        atk_speed += v;
                    } else if !is_atk_weapon {
                        atk_speed += v * 0.5;
                    }
                    continue;
                }
                if low.contains("more spell damage") {
                    more_spell_dmg += v;
                    continue;
                }
                if !low.contains("minion") && !low.contains("against you") {
                    if is_atk_weapon
                        && low.contains("to critical hit chance")
                        && !low.contains("spell")
                        && !low.contains("allies")
                        && !low.contains("thorns")
                    {
                        let bc = parse_first_f64(&low);
                        base_crit_chance += bc;
                        crit_score += bc;
                        continue;
                    }
                    if low.contains("critical hit chance for spells")
                        || low.contains("spell critical hit chance")
                        || low.contains("critical strike chance for spells")
                    {
                        spell_crit_chance += v;
                        crit_score += v;
                        continue;
                    }
                    if low.contains("critical spell damage bonus")
                        || low.contains("critical damage bonus for spell")
                    {
                        spell_crit_damage += v;
                        crit_score += v;
                        continue;
                    }
                    if low.contains("critical damage bonus")
                        || low.contains("critical strike multiplier")
                    {
                        crit_multi += v;
                        crit_score += v;
                        continue;
                    }
                    if low.contains("critical hit chance")
                        || low.contains("critical strike chance")
                    {
                        crit_score += v;
                        continue;
                    }
                }
                if low.contains("adds ")
                    && low.contains("damage to attacks")
                    && (low.contains("physical")
                        || low.contains("fire")
                        || low.contains("cold")
                        || low.contains("lightning")
                        || low.contains("chaos"))
                {
                    flat_atk_dmg += v;
                    continue;
                }
                if !low.contains("minion")
                    && !low.contains("allies")
                    && !low.contains("enemies")
                    && !low.contains("penetrates")
                {
                    if low.contains("to all maximum resistances") {
                        ele_res += 60.0 * v;
                    } else if low.contains("to all maximum elemental resistances") {
                        ele_res += 45.0 * v;
                    } else if low.contains("to maximum fire resistance")
                        || low.contains("to maximum cold resistance")
                        || low.contains("to maximum lightning resistance")
                        || low.contains("to maximum chaos resistance")
                    {
                        ele_res += 15.0 * v;
                    } else if low.contains("to all elemental resistances") {
                        ele_res += 3.0 * v;
                    } else if low.contains("to fire and cold resistances")
                        || low.contains("to fire and lightning resistances")
                        || low.contains("to cold and lightning resistances")
                    {
                        ele_res += 2.0 * v;
                    } else if low.contains("and chaos resistance") {
                        ele_res += v;
                        chaos_res += v;
                    } else if low.contains("to fire resistance")
                        || low.contains("to cold resistance")
                        || low.contains("to lightning resistance")
                    {
                        ele_res += v;
                    } else if low.contains("to chaos resistance") {
                        chaos_res += v;
                    }
                }
                if low.contains("to all attributes") {
                    int_attr += 2.5 * v;
                    str_attr += v;
                    dex_attr += v;
                } else if !low.contains("requirement") && !low.contains("per ") {
                    let has_int =
                        low.contains("to intelligence") || low.contains("and intelligence");
                    let has_str = low.contains("to strength") || low.contains("and strength");
                    let has_dex = low.contains("to dexterity") || low.contains("and dexterity");
                    if has_int {
                        int_attr += v;
                    }
                    if has_str {
                        str_attr += v;
                        int_attr += v;
                    }
                    if has_dex {
                        dex_attr += v;
                        int_attr += v;
                    }
                }
                if low.contains("increased rarity of items found") {
                    rarity += v;
                }
            }
        }
    }

    // Amulet / Belt / Ring / Quiver / Sceptre implicits
    if (is_amulet || is_belt || is_ring || is_quiver || is_sceptre)
        && let Some(arr) = item.get("implicitMods").and_then(|v| v.as_array())
    {
        for mv in arr {
            let Some(raw) = mv
                .as_str()
                .or_else(|| mv.get("description").and_then(|d| d.as_str()))
            else {
                continue;
            };
            let clean = strip_poe2_markup(raw);
            for line in clean.split('\n') {
                let low = line.trim().to_ascii_lowercase();
                if low.is_empty() {
                    continue;
                }
                let v = extract_midpoint_int(&low) as f64;
                if low.contains("to maximum quality") {
                    // Breach Ring's native PoE2 1.0 implicit is `+20% to Maximum Quality` (40% cap).
                    // Keep `has_max_quality_20` strictly for explicit/crafted/fractured
                    // `Essence of the Breach` (+20% above base cap -> 60% on Breach Ring).
                    if !(is_ring && bt_low.contains("breach ring")) {
                        has_max_quality_20 = true;
                    }
                } else if low.contains("charm slot") {
                    charm_slots = charm_slots.max((v.round() as u8).min(6));
                } else if low.contains("to spirit")
                    && !low.contains("reservation")
                    && !low.contains("minion")
                {
                    spirit += v;
                } else if low.contains("to maximum life") && !low.contains("regen") {
                    max_life += v;
                } else if low.contains("to maximum mana") && !low.contains("regen") {
                    max_mana += v;
                } else if is_belt && compute_belt_flask_score(&low, v as f32) > 0.0 {
                    flask_score += (compute_belt_flask_score(&low, v as f32) as f64) * 0.6;
                } else if low.contains("increased maximum energy shield")
                    && !low.contains("recharge")
                    && !low.contains("minion")
                {
                    pct_max_es += v;
                } else if low.contains("to maximum energy shield")
                    && !low.contains("increased")
                    && !low.contains("minion")
                {
                    flat_es += v.round() as i32;
                } else if !low.contains("allies")
                    && !low.contains("minion")
                    && low.contains("to all elemental resistances")
                {
                    ele_res += 3.0 * v;
                } else if !low.contains("allies")
                    && !low.contains("minion")
                    && (low.contains("to fire and cold resistances")
                        || low.contains("to fire and lightning resistances")
                        || low.contains("to cold and lightning resistances"))
                {
                    ele_res += 2.0 * v;
                } else if !low.contains("allies")
                    && !low.contains("minion")
                    && (low.contains("to fire resistance")
                        || low.contains("to cold resistance")
                        || low.contains("to lightning resistance"))
                {
                    ele_res += v;
                } else if !low.contains("allies")
                    && !low.contains("minion")
                    && low.contains("to chaos resistance")
                {
                    chaos_res += v;
                } else if low.contains("to all attributes") {
                    int_attr += 2.5 * v;
                    str_attr += v;
                    dex_attr += v;
                } else if !low.contains("requirement")
                    && !low.contains("per ")
                    && (low.contains("to intelligence")
                        || low.contains("and intelligence")
                        || low.contains("to strength")
                        || low.contains("and strength")
                        || low.contains("to dexterity")
                        || low.contains("and dexterity"))
                {
                    if low.contains("to intelligence") || low.contains("and intelligence") {
                        int_attr += v;
                    }
                    if low.contains("to strength") || low.contains("and strength") {
                        str_attr += v;
                        int_attr += v;
                    }
                    if low.contains("to dexterity") || low.contains("and dexterity") {
                        dex_attr += v;
                        int_attr += v;
                    }
                } else if low.contains("increased rarity of items found") {
                    rarity += v;
                } else if is_quiver
                    && (low.contains("increased projectile speed")
                        || low.contains("increased arrow speed"))
                {
                    proj_speed += v;
                } else if is_quiver && low.contains("increased attack speed") {
                    atk_speed += v;
                } else if is_quiver && low.contains("increased damage with bow") {
                    bow_dmg += v;
                } else if is_quiver
                    && low.contains("adds ")
                    && low.contains("damage to attacks")
                {
                    flat_atk_dmg += v;
                } else if low.contains("critical damage bonus")
                    || low.contains("critical strike multiplier")
                {
                    crit_multi += v;
                    crit_score += v;
                } else if low.contains("critical hit chance") {
                    crit_score += v;
                }
            }
        }
    }

    // Sceptre base Spirit from item properties header (e.g. `Spirit: 185 (augmented)`)
    if is_sceptre
        && let Some(arr) = item.get("properties").and_then(|v| v.as_array())
    {
        for pr in arr {
            let nm = strip_poe2_markup(pr.get("name").and_then(|s| s.as_str()).unwrap_or(""))
                .to_ascii_lowercase();
            if nm == "spirit"
                && let Some(val_s) = pr
                    .get("values")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|s| s.as_str())
            {
                spirit = spirit.max(extract_midpoint_int(val_s) as f64);
            }
        }
    }

    // Exact Q20 + sockets * Greater Iron Rune ES/AR/DPS projection (flooring free Artificer sockets):
    let eff_sockets = if is_body || is_2h_atk_weapon {
        sockets.max(2)
    } else if is_focus || is_gloves || is_helmet || is_boots || is_shield {
        sockets.max(1)
    } else {
        sockets
    };
    let mut obs_rune_es = 0i32;
    let mut obs_rune_ar = 0i32;
    let mut obs_rune_ev = 0i32;
    let mut obs_rune_phys = 0i32;
    if let Some(arr) = item.get("runeMods").and_then(|v| v.as_array()) {
        for rv in arr {
            if let Some(rs) = rv
                .as_str()
                .or_else(|| rv.get("description").and_then(|d| d.as_str()))
            {
                let rl = strip_poe2_markup(rs).to_ascii_lowercase();
                if rl.contains("increased") && rl.contains("energy shield") {
                    obs_rune_es += extract_midpoint_int(&rl) as i32;
                }
                if rl.contains("increased") && rl.contains("armour") {
                    obs_rune_ar += extract_midpoint_int(&rl) as i32;
                }
                if rl.contains("increased") && rl.contains("evasion") {
                    obs_rune_ev += extract_midpoint_int(&rl) as i32;
                }
                if rl.contains("increased") && rl.contains("physical damage") {
                    obs_rune_phys += extract_midpoint_int(&rl) as i32;
                }
            }
        }
    }
    let per_rune = iron_rune_pct_per_socket(false, has_horror && !is_focus, false);
    let rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_es);
    let q_mult = 1.0 + (quality.max(20) as f64) * 0.01;
    let q_fallback_scale = if !corrupted && quality < 20 {
        1.20 / (1.0 + (quality as f64) * 0.01)
    } else {
        1.0
    };
    let (listed_stat_out, proj_es) = if is_atk_weapon {
        let want_pdps = is_2h_sword;
        let qs_use_tot = is_quarterstaff && source_query.starts_with("qs_2s_dps");
        let listed_v = if want_pdps {
            if listed_pdps > 0.0 {
                listed_pdps
            } else {
                listed_dps
            }
        } else if is_quarterstaff {
            if qs_use_tot {
                listed_dps.max(listed_pdps)
            } else if listed_edps > listed_pdps {
                listed_pdps.max(listed_dps * 0.88)
            } else if listed_pdps > 0.0 {
                listed_pdps
            } else {
                listed_dps
            }
        } else if listed_dps > 0.0 {
            listed_dps
        } else {
            listed_pdps
        };
        let proj_v = if let Some(spec) =
            base_spec.filter(|s| s.aps > 0.0 && (s.phys_min + s.phys_max) > 0.0)
        {
            let wep_rune_inc =
                ((eff_sockets as i32) * WEAPON_GREATER_IRON_RUNE_PCT).max(obs_rune_phys);
            let base_phys_avg = 0.5 * (spec.phys_min + spec.phys_max);
            let proj_phys_avg = (base_phys_avg + flat_phys)
                * (1.0 + ((phys_pct + wep_rune_inc) as f64) * 0.01)
                * q_mult;
            let eff_aps = spec.aps * (1.0 + local_atk_speed * 0.01);
            let calc_pdps = proj_phys_avg * eff_aps;
            let calc_edps = if listed_edps > 0.0 {
                listed_edps.max(flat_ele * eff_aps)
            } else {
                flat_ele * eff_aps
            };
            let calc_tot = calc_pdps + calc_edps;
            let listed_pdps_norm = if listed_pdps > 0.0 {
                if wep_rune_inc > obs_rune_phys {
                    let denom = 1.0 + ((phys_pct + obs_rune_phys) as f64) * 0.01;
                    let numer = 1.0 + ((phys_pct + wep_rune_inc) as f64) * 0.01;
                    listed_pdps * (numer / denom).clamp(1.0, 1.50)
                } else {
                    listed_pdps
                }
            } else {
                0.0
            };
            let eff_pdps = calc_pdps.max(listed_pdps_norm);
            let eff_tot = eff_pdps + calc_edps;
            let computed = if want_pdps {
                eff_pdps
            } else if is_quarterstaff {
                if qs_use_tot {
                    eff_tot
                } else if calc_edps > eff_pdps {
                    eff_pdps.max(eff_tot * 0.88)
                } else {
                    eff_pdps
                }
            } else {
                eff_tot
            };
            if computed > 0.0 {
                computed
            } else if listed_v > 0.0 {
                listed_v * q_fallback_scale
            } else {
                calc_tot
            }
        } else if listed_pdps > 0.0 {
            let scaled_pdps = listed_pdps * q_fallback_scale;
            let scaled_tot = scaled_pdps + listed_edps;
            if want_pdps {
                scaled_pdps
            } else if is_quarterstaff {
                if qs_use_tot {
                    scaled_tot
                } else if listed_edps > scaled_pdps {
                    scaled_pdps.max(scaled_tot * 0.88)
                } else {
                    scaled_pdps
                }
            } else {
                scaled_tot
            }
        } else {
            listed_v * q_fallback_scale
        };
        (listed_v.round(), proj_v.round())
    } else if is_str_gloves || is_tower_shield {
        let ar_rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_ar);
        let proj_ar = if let Some(spec) = base_spec.filter(|s| s.ar > 0.0) {
            let base_ar = spec.ar.round() as i32;
            (((base_ar + flat_ar) as f64)
                * (1.0 + ((inc_ar + ar_rune_inc) as f64) * 0.01)
                * q_mult)
                .round()
        } else if listed_ar > 0.0 {
            let denom = 1.0 + ((inc_ar + obs_rune_ar) as f64) * 0.01;
            let numer = 1.0 + ((inc_ar + ar_rune_inc) as f64) * 0.01;
            let base_p = if denom > 0.1 {
                listed_ar * numer / denom
            } else {
                listed_ar
            };
            (base_p * q_fallback_scale).round()
        } else {
            0.0
        };
        (listed_ar.round(), proj_ar)
    } else if is_crest_shield {
        let ar_rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_ar);
        let es_rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_es);
        let proj_ar_es = if let Some(spec) = base_spec.filter(|s| s.ar > 0.0 && s.es > 0.0) {
            let base_ar = spec.ar.round() as i32;
            let base_es = spec.es.round() as i32;
            let p_ar = ((base_ar + flat_ar) as f64)
                * (1.0 + ((inc_ar + ar_rune_inc) as f64) * 0.01)
                * q_mult;
            let p_es = ((base_es + flat_es) as f64)
                * (1.0 + ((inc_es + es_rune_inc) as f64) * 0.01)
                * q_mult;
            (p_ar + 3.0 * p_es).round()
        } else if listed_ar > 0.0 || listed_es > 0.0 {
            let d_ar = 1.0 + ((inc_ar + obs_rune_ar) as f64) * 0.01;
            let n_ar = 1.0 + ((inc_ar + ar_rune_inc) as f64) * 0.01;
            let d_es = 1.0 + ((inc_es + obs_rune_es) as f64) * 0.01;
            let n_es = 1.0 + ((inc_es + es_rune_inc) as f64) * 0.01;
            let p_ar = if d_ar > 0.1 {
                listed_ar * n_ar / d_ar
            } else {
                listed_ar
            };
            let p_es = if d_es > 0.1 {
                listed_es * n_es / d_es
            } else {
                listed_es
            };
            ((p_ar + 3.0 * p_es) * q_fallback_scale).round()
        } else {
            0.0
        };
        ((listed_ar + 3.0 * listed_es).round(), proj_ar_es)
    } else if is_str_dex_gloves {
        let ar_rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_ar);
        let ev_rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_ev);
        let proj_ar_ev = if let Some(spec) =
            base_spec.filter(|s| s.ar > 0.0 && s.ev > 0.0)
        {
            let base_ar = spec.ar.round() as i32;
            let base_ev = spec.ev.round() as i32;
            let p_ar = ((base_ar + flat_ar) as f64)
                * (1.0 + ((inc_ar + ar_rune_inc) as f64) * 0.01)
                * q_mult;
            let p_ev = ((base_ev + flat_ev) as f64)
                * (1.0 + ((inc_ev + ev_rune_inc) as f64) * 0.01)
                * q_mult;
            (p_ar + p_ev).round()
        } else if listed_ar > 0.0 || listed_ev > 0.0 {
            let d_ar = 1.0 + ((inc_ar + obs_rune_ar) as f64) * 0.01;
            let n_ar = 1.0 + ((inc_ar + ar_rune_inc) as f64) * 0.01;
            let d_ev = 1.0 + ((inc_ev + obs_rune_ev) as f64) * 0.01;
            let n_ev = 1.0 + ((inc_ev + ev_rune_inc) as f64) * 0.01;
            let p_ar = if d_ar > 0.1 {
                listed_ar * n_ar / d_ar
            } else {
                listed_ar
            };
            let p_ev = if d_ev > 0.1 {
                listed_ev * n_ev / d_ev
            } else {
                listed_ev
            };
            ((p_ar + p_ev) * q_fallback_scale).round()
        } else {
            0.0
        };
        ((listed_ar + listed_ev).round(), proj_ar_ev)
    } else if is_amulet {
        (listed_es.round(), spirit.round())
    } else if is_sceptre {
        let listed_sp = spirit.round();
        let proj_sp = if !corrupted && quality < 20 && spirit > 0.0 {
            (spirit * q_fallback_scale).round()
        } else {
            listed_sp
        };
        (listed_sp, proj_sp)
    } else if is_ring {
        let primary = max_life * 0.5
            + (flat_es as f64) * 1.4
            + minion_score * 0.9
            + rarity * 1.6
            + rithva_reseff * 6.0;
        (listed_es.round(), primary.round())
    } else if is_belt {
        let primary =
            max_life + (flat_es as f64) * 1.4 + (charm_slots as f64) * 40.0 + minion_score * 0.9;
        (listed_es.round(), primary.round())
    } else if is_wand {
        let primary = more_spell_dmg + cast_speed * 2.0 + crit_score * 0.6;
        (listed_es.round(), primary.round())
    } else if is_quiver {
        let (primary, _) = compute_quiver_scores(
            flat_atk_dmg,
            bow_dmg,
            proj_speed,
            has_ulaman_proj_to_bow,
            atk_speed,
            crit_multi,
            crit_score,
            max_life,
            int_attr,
        );
        (listed_es.round(), primary.round())
    } else if is_jewel {
        let primary = pct_max_es * 3.0
            + more_spell_dmg * 2.0
            + cast_speed * 6.0
            + atk_speed * 6.0
            + crit_score * 2.0
            + (ms as f64) * 15.0;
        (listed_es.round(), primary.round())
    } else if let Some(spec) = base_spec.filter(|s| s.es > 0.0) {
        let base_es = spec.es.round() as i32;
        (
            listed_es.round(),
            (((base_es + flat_es) as f64) * (1.0 + ((inc_es + rune_inc) as f64) * 0.01) * q_mult)
                .round(),
        )
    } else if listed_es > 0.0 {
        let denom = 1.0 + ((inc_es + obs_rune_es) as f64) * 0.01;
        let numer = 1.0 + ((inc_es + rune_inc) as f64) * 0.01;
        let p = if denom > 0.1 {
            (listed_es * numer / denom * q_fallback_scale).round()
        } else {
            (listed_es * q_fallback_scale).round()
        };
        (listed_es.round(), p)
    } else {
        (listed_es.round(), 0.0)
    };

    if is_belt {
        if has_melee_splash || minion_score >= 25.0 || source_query.starts_with("bl_minion_") {
            minion_skills = minion_skills.max(1);
        }
        more_spell_dmg = more_spell_dmg.max(minion_score);
    } else if is_ring {
        if minion_score >= 25.0 || quality_is_minion || source_query.starts_with("rg_minion_") {
            minion_skills = minion_skills.max(1);
        }
        more_spell_dmg = more_spell_dmg.max(minion_score);
    }

    let weapon_crit_eff = crit_score + 9.0 * base_crit_chance;
    let eff_res_score = if is_2h_sword || is_quarterstaff {
        compute_two_hand_sword_suffix_score(
            atk_speed,
            weapon_crit_eff,
            int_attr,
            flat_atk_dmg,
            more_spell_dmg,
        )
    } else if is_crossbow || is_bow {
        compute_crossbow_suffix_score(
            atk_speed,
            weapon_crit_eff,
            int_attr,
            flat_atk_dmg,
            more_spell_dmg,
        )
    } else if is_atk_weapon {
        compute_two_hand_sword_suffix_score(
            atk_speed,
            weapon_crit_eff,
            int_attr,
            flat_atk_dmg,
            more_spell_dmg,
        )
    } else if is_amulet {
        compute_amulet_suffix_score_for_skills(
            minion_skills,
            spell_skills,
            pct_max_es,
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            cast_speed,
            crit_score,
            flat_es as f64,
        ) + 0.35 * max_life
            + 0.15 * max_mana
            + 0.80 * minion_score
            + 4.5 * rithva_reseff
    } else if is_sceptre {
        more_spell_dmg
            + cast_speed * 2.0
            + atk_speed * 2.0
            + crit_score * 1.1
            + int_attr * 0.8
            + ele_res * 0.5
    } else if is_ring {
        compute_ring_suffix_score(
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            flat_atk_dmg,
            max_life,
            max_mana,
            cast_speed,
            atk_speed,
            crit_score,
            minion_score,
        ) + 4.5 * rithva_reseff
    } else if is_belt {
        compute_belt_suffix_score(
            ele_res,
            chaos_res,
            int_attr,
            max_life,
            max_mana,
            flask_score,
            minion_score,
        ) + if has_sevira { 40.0 } else { 0.0 }
    } else if is_wand {
        cast_speed * 2.2 + crit_score * 0.8 + more_spell_dmg * 0.7 + int_attr * 0.7
    } else if is_quiver {
        compute_quiver_scores(
            flat_atk_dmg,
            bow_dmg,
            proj_speed,
            has_ulaman_proj_to_bow,
            atk_speed,
            crit_multi,
            crit_score,
            max_life,
            int_attr,
        )
        .1
    } else if is_jewel {
        pct_max_es * 2.0 + more_spell_dmg + cast_speed * 4.0 + atk_speed * 4.0 + crit_score * 1.5
    } else if is_focus {
        compute_focus_suffix_score_detailed(
            minion_skills,
            ele_res,
            chaos_res,
            int_attr,
            es_recharge,
            cast_speed,
            spell_crit_chance,
            spell_crit_damage,
            crit_score,
            more_spell_dmg,
        )
    } else if is_shield {
        compute_shield_suffix_score(
            max_life,
            ele_res,
            chaos_res,
            int_attr,
            es_recharge,
            armour_to_ele,
            shield_pdr,
            shield_block,
            has_eldra_shield,
        )
    } else if is_helmet {
        compute_helmet_suffix_score(ele_res, chaos_res, int_attr, rarity, es_recharge)
    } else if is_body {
        compute_body_suffix_score_with_eldra(
            ele_res,
            chaos_res,
            int_attr,
            es_recharge,
            has_cb_imm,
            has_life_as_es,
        )
    } else if is_str_gloves || is_str_dex_gloves {
        compute_str_gloves_suffix_score(
            max_life,
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            atk_speed,
            crit_score,
            flat_atk_dmg,
            has_eldra_cull,
        )
    } else if is_gloves {
        compute_gloves_suffix_score(
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            atk_speed,
            cast_speed,
            crit_score,
            melee_skills,
            flat_atk_dmg,
        ) + if has_eldra_cull { 30.0 } else { 0.0 }
    } else {
        compute_boots_suffix_score(ele_res, chaos_res, int_attr, rarity, has_cbf, has_cb_imm)
    };

    let indexed_utc = listing
        .get("indexed")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let indexed_utc_secs = parse_iso8601_utc_secs(&indexed_utc);
    let key_stats = extract_listing_key_stats(item, ilvl);
    if is_crossbow && key_stats.to_ascii_lowercase().contains("grenade") {
        has_grenade = true;
    }

    Some(SurfaceListing {
        id,
        name,
        base_type,
        ilvl,
        sockets,
        ms,
        has_horror,
        has_cbf,
        has_chill_imm,
        has_cb_imm,
        has_grenade,
        listed_es: listed_stat_out,
        proj_es,
        ele_res,
        chaos_res,
        int_attr,
        rarity,
        minion_skills,
        spell_skills,
        melee_skills,
        proj_skills,
        cast_speed,
        atk_speed,
        es_recharge,
        crit_score,
        more_spell_dmg,
        flat_atk_dmg,
        spirit,
        quality,
        eff_res_score: (eff_res_score * 10.0).round() * 0.1,
        fractured,
        crafted: crafted || has_horror,
        desecrated,
        corrupted,
        price_amount: amount,
        price_currency: currency.clone(),
        price_div: (price_div * 1000.0).round() * 0.001,
        price_label: format_price_label(amount, &currency),
        indexed_utc,
        indexed_utc_secs,
        key_stats,
        source_query: source_query.to_string(),
        has_max_quality_20,
        quality_is_minion,
        rithva_reseff,
        minion_score,
        minion_crit_chance,
        minion_crit_damage,
        minion_dmg,
        minion_speed,
        minion_life,
        max_life,
        flat_es: flat_es as f64,
        charm_slots,
        has_sevira,
        listed_ar,
        has_eldra_cull,
        has_eldra_focus,
        spell_crit_chance,
        spell_crit_damage,
        proj_speed,
        bow_dmg,
        crit_multi,
        has_ulaman_proj_to_bow,
        affix_count,
        listed_ev,
        listed_dps,
        listed_pdps,
        listed_edps,
        pct_max_es,
        global_def,
        max_mana,
        str_attr,
        dex_attr,
        base_crit_chance,
        spell_dmg_inc,
        ele_dmg_inc,
        extra_ele_dmg,
        add_proj_chance,
        cooldown_recovery,
        all_skills,
        has_life_as_es,
        has_melee_splash,
        has_eldra_totem,
        ally_dmg,
        ally_speed,
        ally_crit,
        shield_pdr,
        shield_block,
        armour_to_ele,
        has_eldra_shield,
    })
}

#[inline]
pub(crate) fn compute_boots_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    has_cbf: bool,
    has_cb_imm: bool,
) -> f64 {
    // PoE2 1.0 tier-for-tier exchange rate: T1 Ele Res (41-45%, mid 43) vs T1 Chaos Res (24-27%, mid 25.5) -> 1.70x
    ele_res
        + 1.70 * chaos_res
        + 0.8 * int_attr
        + 1.5 * rarity
        + if has_cbf { 42.0 } else { 0.0 }
        + if has_cb_imm { 32.0 } else { 0.0 }
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_gloves_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    atk_speed: f64,
    cast_speed: f64,
    crit_score: f64,
    melee_skills: u8,
    flat_atk_dmg: f64,
) -> f64 {
    ele_res
        + 1.70 * chaos_res
        + 0.8 * int_attr
        + 1.5 * rarity
        + 2.2 * atk_speed
        + 1.6 * cast_speed
        + 0.6 * crit_score
        + 18.0 * (melee_skills as f64)
        + 0.35 * flat_atk_dmg
}

/// Suffix/secondary quality score for `Gloves (STR)`.
/// Note: `atk_speed` is intentionally excluded here because `eval_in_str_gloves_stratum`
/// already models Attack Speed on its own dedicated kernel dimension (`d_as` + `as_mult`);
/// adding `atk_speed` into `eff_res` as well double-counted it and inflated extrapolation.
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_str_gloves_suffix_score(
    max_life: f64,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    _atk_speed: f64,
    crit_score: f64,
    flat_atk_dmg: f64,
    has_eldra_cull: bool,
) -> f64 {
    0.55 * max_life
        + ele_res
        + 1.75 * chaos_res
        + 0.75 * int_attr
        + 1.2 * rarity
        + 0.75 * crit_score
        + 0.65 * flat_atk_dmg
        + if has_eldra_cull { 38.0 } else { 0.0 }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_focus_suffix_score(
    minion_skills: u8,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    cast_speed: f64,
    crit_score: f64,
    more_spell_dmg: f64,
) -> f64 {
    if minion_skills > 0 {
        ele_res + 1.70 * chaos_res + 0.9 * int_attr + 1.25 * es_recharge
    } else {
        ele_res
            + 1.70 * chaos_res
            + 0.8 * int_attr
            + 1.10 * es_recharge
            + 2.10 * cast_speed
            + 0.55 * crit_score
            + 1.15 * more_spell_dmg
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_focus_suffix_score_detailed(
    minion_skills: u8,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    cast_speed: f64,
    spell_crit_chance: f64,
    spell_crit_damage: f64,
    crit_score: f64,
    more_spell_dmg: f64,
) -> f64 {
    if minion_skills > 0 {
        ele_res + 1.70 * chaos_res + 0.9 * int_attr + 1.25 * es_recharge
    } else {
        let crit_contrib = if spell_crit_chance > 0.0 || spell_crit_damage > 0.0 {
            let other_crit = (crit_score - spell_crit_chance - spell_crit_damage).max(0.0);
            0.60 * spell_crit_chance + 1.40 * spell_crit_damage + 0.55 * other_crit
        } else {
            0.55 * crit_score
        };
        ele_res
            + 1.70 * chaos_res
            + 0.8 * int_attr
            + 1.10 * es_recharge
            + 2.10 * cast_speed
            + crit_contrib
            + 1.15 * more_spell_dmg
    }
}

#[inline]
pub(crate) fn compute_helmet_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    es_recharge: f64,
) -> f64 {
    ele_res + 1.80 * chaos_res + 0.95 * int_attr + 1.60 * rarity + 1.20 * es_recharge
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_shield_suffix_score(
    max_life: f64,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    armour_to_ele: f64,
    shield_pdr: f64,
    shield_block: f64,
    has_eldra_shield: bool,
) -> f64 {
    0.35 * max_life
        + ele_res
        + 1.85 * chaos_res
        + 0.70 * int_attr
        + 0.90 * es_recharge
        + 1.25 * armour_to_ele
        + 7.50 * shield_pdr
        + 1.60 * shield_block
        + if has_eldra_shield { 55.0 } else { 0.0 }
}

#[cfg(test)]
#[inline]
pub(crate) fn compute_body_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    has_cb_imm: bool,
) -> f64 {
    compute_body_suffix_score_with_eldra(ele_res, chaos_res, int_attr, es_recharge, has_cb_imm, false)
}

#[inline]
pub(crate) fn compute_body_suffix_score_with_eldra(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    has_cb_imm: bool,
    has_life_as_es: bool,
) -> f64 {
    ele_res
        + 2.00 * chaos_res
        + 1.05 * int_attr
        + 1.35 * es_recharge
        + if has_cb_imm { 28.0 } else { 0.0 }
        + if has_life_as_es { 24.0 } else { 0.0 }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_amulet_suffix_score(
    pct_max_es: f64,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    cast_speed: f64,
    crit_score: f64,
    flat_es: f64,
) -> f64 {
    compute_amulet_suffix_score_for_skills(
        0,
        0,
        pct_max_es,
        ele_res,
        chaos_res,
        int_attr,
        rarity,
        cast_speed,
        crit_score,
        flat_es,
    )
}

/// Skill-aware Amulet suffix/secondary quality score: pure-Minion Amulets (`minion_skills > 0 &&
/// spell_skills == 0`) do NOT scale with player `Cast Speed` or player `Crit` (mirroring `Focus`).
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_amulet_suffix_score_for_skills(
    minion_skills: u8,
    spell_skills: u8,
    pct_max_es: f64,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    cast_speed: f64,
    crit_score: f64,
    flat_es: f64,
) -> f64 {
    let pure_minion = minion_skills > 0 && spell_skills == 0;
    let eff_cast = if pure_minion { 0.0 } else { cast_speed };
    let eff_crit = if pure_minion { 0.0 } else { crit_score };
    1.45 * pct_max_es
        + ele_res
        + 1.75 * chaos_res
        + int_attr
        + 1.85 * rarity
        + 2.20 * eff_cast
        + 0.85 * eff_crit
        + 0.75 * flat_es
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_ring_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    flat_atk_dmg: f64,
    max_life: f64,
    max_mana: f64,
    cast_speed: f64,
    atk_speed: f64,
    crit_score: f64,
    minion_score: f64,
) -> f64 {
    let eff_atk_spd = if minion_score >= 30.0 { 0.0 } else { atk_speed };
    let eff_flat_atk = if minion_score >= 30.0 { 0.0 } else { flat_atk_dmg };
    ele_res
        + 1.85 * chaos_res
        + 0.85 * int_attr
        + 1.85 * rarity
        + 0.90 * eff_flat_atk
        + 0.35 * max_life
        + 0.18 * max_mana
        + 2.00 * cast_speed
        + 1.80 * eff_atk_spd
        + 0.80 * crit_score
        + minion_score
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_belt_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    max_life: f64,
    max_mana: f64,
    flask_score: f64,
    minion_score: f64,
) -> f64 {
    ele_res
        + 2.40 * chaos_res
        + 0.85 * int_attr
        + 0.45 * max_life
        + 0.15 * max_mana
        + 0.50 * flask_score
        + minion_score
}

#[inline]
pub(crate) fn compute_two_hand_sword_suffix_score(
    atk_speed: f64,
    crit_score: f64,
    int_attr: f64,
    ready_stance_score: f64,
    extra_dmg: f64,
) -> f64 {
    2.00 * atk_speed
        + 0.90 * crit_score
        + 0.45 * int_attr
        + 1.00 * ready_stance_score
        + 1.20 * extra_dmg
}

#[inline]
pub(crate) fn compute_crossbow_suffix_score(
    atk_speed: f64,
    crit_score: f64,
    int_attr: f64,
    grenade_score: f64,
    extra_dmg: f64,
) -> f64 {
    1.80 * atk_speed
        + 0.80 * crit_score
        + 0.40 * int_attr
        + 1.00 * grenade_score
        + 1.20 * extra_dmg
}

/// Shared primary/secondary DPS score for Quivers used identically in `parse.rs` and `slot_eval.rs`.
///
/// Couples `proj_speed` into `effective_bow_dmg` whenever Ulaman's Desecrated Prefix
/// (`Increases and Reductions to Projectile Speed also apply to Damage with Bows`) is active.
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn compute_quiver_scores(
    flat_atk_dmg: f64,
    bow_dmg: f64,
    proj_speed: f64,
    has_ulaman_proj_to_bow: bool,
    atk_speed: f64,
    crit_multi: f64,
    crit_score: f64,
    max_life: f64,
    int_attr: f64,
) -> (f64, f64) {
    let eff_bow_dmg = bow_dmg + if has_ulaman_proj_to_bow { proj_speed } else { 0.0 };
    let crit_chance_only = (crit_score - crit_multi).max(0.0);
    let primary = flat_atk_dmg * 1.40
        + eff_bow_dmg * 1.25
        + proj_speed * 0.90
        + atk_speed * 3.50
        + crit_multi * 1.40
        + crit_chance_only * 0.70
        + max_life * 0.35;
    let secondary = atk_speed * 2.80
        + crit_multi * 1.40
        + crit_chance_only * 0.70
        + proj_speed * 0.90
        + eff_bow_dmg * 0.85
        + flat_atk_dmg * 0.80
        + max_life * 0.35
        + int_attr * 0.40;
    (primary, secondary)
}

#[cfg(test)]
mod parse_unit_tests {
    use super::*;

    #[test]
    fn parse_regression_p0_bugs_and_1_0_1_enriched_fields() {
        // 1. Elemental Quarterstaff (750 eDPS / 180 pDPS = 930 tot DPS) must NOT drop below 300!
        let qs_json = serde_json::json!({
            "id": "qs_ele_1",
            "item": {
                "name": "Storm Pole",
                "baseType": "Sinister Quarterstaff",
                "ilvl": 82,
                "sockets": [{}, {}],
                "corrupted": false,
                "extended": { "dps": 930.0, "pdps": 180.0, "edps": 750.0, "subcategories": ["warstaff"] },
                "explicitMods": [
                    "Adds 120 to 260 Lightning Damage",
                    "+4.52% to Critical Hit Chance",
                    "22% increased Attack Speed"
                ]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 8.0, "currency": "divine" } }
        });
        let qs_tot = parse_trade2_surface_entry(&qs_json, 25.0, 250.0, "qs_2s_dps650").unwrap();
        assert!(qs_tot.proj_es >= 900.0, "qs_2s_dps must keep tot_dps, got {}", qs_tot.proj_es);
        assert_eq!(qs_tot.listed_dps, 930.0);
        assert_eq!(qs_tot.listed_pdps, 180.0);
        assert_eq!(qs_tot.listed_edps, 750.0);
        assert!((qs_tot.base_crit_chance - 4.52).abs() < 1e-6);

        let qs_gen = parse_trade2_surface_entry(&qs_json, 25.0, 250.0, "qs_2s_pdps500").unwrap();
        assert!(qs_gen.proj_es >= 800.0, "ele QS must use max(pdps, tot*0.88), got {}", qs_gen.proj_es);

        // 2. Belt +2 Minion Skills + Melee Splash must NOT clobber minion_skills down to 1!
        let belt_json = serde_json::json!({
            "id": "bl_m2",
            "item": {
                "name": "Brood Clasp",
                "baseType": "Double Belt",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "subcategories": ["belt"] },
                "explicitMods": [
                    "+2 to Level of all Minion Skills",
                    "Minions' Strikes have Melee Splash",
                    "+15% to Fire and Cold Resistances"
                ]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 12.0, "currency": "divine" } }
        });
        let bl = parse_trade2_surface_entry(&belt_json, 25.0, 250.0, "bl_minion_splash").unwrap();
        assert_eq!(bl.minion_skills, 2, "must not clobber +2 Minion Skills to 1");
        assert!(bl.has_melee_splash);
        assert_eq!(bl.ele_res, 30.0, "dual ele res must add 2x");

        // 3. s1_ms30_es170 rejects hybrid AR/EV boots!
        let hyb_boot_json = serde_json::json!({
            "id": "b_hyb",
            "item": {
                "name": "Hybrid Boots",
                "baseType": "Fugitive Boots",
                "ilvl": 82,
                "sockets": [{}],
                "corrupted": false,
                "extended": { "es": 180.0, "ev": 220.0 }
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
        });
        assert!(
            parse_trade2_surface_entry(&hyb_boot_json, 25.0, 250.0, "s1_ms30_es170").is_none(),
            "s1_ms30_es170 must reject hybrid EV/ES boots"
        );

        // 4. Focus Eldra totem vs Desecrated Spell Totem + Cooldown Recovery
        let foc_desec_totem = serde_json::json!({
            "id": "f_desec_tot",
            "item": {
                "name": "Desec Focus",
                "baseType": "Sacred Focus",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "es": 350.0 },
                "desecratedMods": ["+1 to maximum number of Summoned Totems which cast Spells"]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 1.0, "currency": "divine" } }
        });
        let fd = parse_trade2_surface_entry(&foc_desec_totem, 25.0, 250.0, "f_s1_es340").unwrap();
        assert!(!fd.has_eldra_focus, "Desecrated 'which cast Spells' totem must NOT set has_eldra_focus");
        assert!(!fd.has_eldra_totem);

        let foc_eldra = serde_json::json!({
            "id": "f_eldra_tot",
            "item": {
                "name": "Eldra Focus",
                "baseType": "Sacred Focus",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "es": 350.0 },
                "fracturedMods": [
                    "+1 to maximum number of Summoned Totems",
                    "25% increased Cooldown Recovery Rate"
                ]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
        });
        let fe = parse_trade2_surface_entry(&foc_eldra, 25.0, 250.0, "f_eldra_es300").unwrap();
        assert!(fe.has_eldra_focus);
        assert!(fe.has_eldra_totem);
        assert_eq!(fe.cooldown_recovery, 25.0);

        // 5. Sceptre Ally resists must NOT leak into player ele_res; Ally dmg/speed/crit populated
        let sc_json = serde_json::json!({
            "id": "sc_ally",
            "item": {
                "name": "Leader Baton",
                "baseType": "Rattling Sceptre",
                "ilvl": 80,
                "corrupted": false,
                "extended": { "subcategories": ["sceptre"] },
                "explicitMods": [
                    "Allies in your Presence have +32% to all Elemental Resistances",
                    "Allies in your Presence deal 45% increased Damage",
                    "Allies in your Presence have 18% increased Attack Speed",
                    "Allies in your Presence have 30% increased Critical Hit Chance"
                ]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 6.0, "currency": "divine" } }
        });
        let sc = parse_trade2_surface_entry(&sc_json, 25.0, 250.0, "sc_m4_spirit").unwrap();
        assert_eq!(sc.ele_res, 0.0, "Ally resist line must NOT leak into player ele_res");
        assert_eq!(sc.ally_dmg, 45.0);
        assert_eq!(sc.ally_speed, 18.0);
        assert_eq!(sc.ally_crit, 30.0);

        // 6. Body Armour Life-as-ES populates has_life_as_es WITHOUT overloading has_cbf
        let body_json = serde_json::json!({
            "id": "b_eldra",
            "item": {
                "name": "Eldra Robe",
                "baseType": "Vile Robe",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "es": 950.0 },
                "fracturedMods": ["Gain 8% of maximum Life as Extra maximum Energy Shield"]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 15.0, "currency": "divine" } }
        });
        let bd = parse_trade2_surface_entry(&body_json, 25.0, 250.0, "b_es920").unwrap();
        assert!(bd.has_life_as_es);
        assert!(!bd.has_cbf, "Body Armour Life-as-ES must NOT overload has_cbf");

        // 7. Amulet/Ring/Wand/Bow 1.0.1 mods: global_def, all_skills, spell_dmg_inc, ele_dmg_inc, extra_ele_dmg, flat chaos, add_proj_chance
        let amu_json = serde_json::json!({
            "id": "a_101",
            "item": {
                "name": "Omni Amulet",
                "baseType": "Solar Amulet",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "subcategories": ["amulet"] },
                "explicitMods": [
                    "+3 to Level of all Skills",
                    "24% increased Global Armour, Evasion and Energy Shield",
                    "44% increased Spell Damage",
                    "Gain 20% of Damage as Extra Lightning Damage",
                    "+35 to Strength",
                    "+28 to Dexterity"
                ]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 25.0, "currency": "divine" } }
        });
        let amu = parse_trade2_surface_entry(&amu_json, 25.0, 250.0, "a_spirit45").unwrap();
        assert_eq!(amu.all_skills, 3);
        assert_eq!(amu.global_def, 24.0);
        assert_eq!(amu.spell_dmg_inc, 44.0);
        assert_eq!(amu.extra_ele_dmg, 20.0);
        assert_eq!(amu.str_attr, 35.0);
        assert_eq!(amu.dex_attr, 28.0);

        let ring_json = serde_json::json!({
            "id": "rg_101",
            "item": {
                "name": "Ele Ring",
                "baseType": "Breach Ring",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "subcategories": ["ring"] },
                "explicitMods": [
                    "26% increased Cold Damage",
                    "Adds 10 to 20 Chaos Damage to Attacks"
                ]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 4.0, "currency": "divine" } }
        });
        let rg = parse_trade2_surface_entry(&ring_json, 25.0, 250.0, "rg_ele_dmg_cast").unwrap();
        assert_eq!(rg.ele_dmg_inc, 26.0);
        assert_eq!(rg.flat_atk_dmg, 15.0);

        let bow_json = serde_json::json!({
            "id": "bw_proj",
            "item": {
                "name": "Split Bow",
                "baseType": "Warmonger Bow",
                "ilvl": 82,
                "corrupted": false,
                "extended": { "dps": 600.0, "pdps": 500.0, "subcategories": ["bow"] },
                "explicitMods": ["18% Surpassing Chance to fire an Additional Projectile"]
            },
            "listing": { "indexed": "2026-12-23T10:00:00Z", "price": { "amount": 10.0, "currency": "divine" } }
        });
        let bw = parse_trade2_surface_entry(&bow_json, 25.0, 250.0, "bw_2s_dps550_proj4").unwrap();
        assert_eq!(bw.add_proj_chance, 18.0);
    }
}
