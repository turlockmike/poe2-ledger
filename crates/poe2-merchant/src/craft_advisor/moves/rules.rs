//! What the game lets an item take, and which currency fits its slot.

use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, SLOT_AMULET, SLOT_BELT, SLOT_BODY, SLOT_BOOTS,
    SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_RING, slot_category, slot_key_to_id,
};
use poe2_craft_solver::{ParsedItem, ParsedMod, SolverPrices};

fn first_number(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = text[start..i].parse::<f64>() {
                return v;
            }
        }
        i += 1;
    }
    0.0
}

/// Effective modifier level for `Omen of Whittling` targeting, matching
/// `poe2-craft-solver/src/orbs/removal.rs:21-65`:
/// - Crafted modifiers with `ilvl == 0` act as effective `ilvl == 1` (Whittle-magnet).
/// - Non-crafted modifiers with `ilvl == 0` return `None` (unknown level -> bail conservatively).
pub(crate) fn whittling_effective_ilvl(m: &ParsedMod) -> Option<u8> {
    if m.ilvl == 0 {
        if m.crafted { Some(1) } else { None }
    } else {
        Some(m.ilvl)
    }
}

/// The mods an `Omen of Whittling` (optionally paired with `Omen of Sinistral / Dextral Erasure`
/// via `side_filter`) can remove: the unfractured, non-veiled modifiers on `side_filter` with the
/// lowest effective modifier level, at random.
///
/// Empty when any eligible modifier has an unknown level (`ilvl == 0 && !crafted`), matching
/// `poe2-craft-solver/src/orbs/removal.rs:21-65` so the wrong mod is never named.
pub(crate) fn whittling_targets_on_side(
    parsed: &ParsedItem,
    side_filter: Option<&str>,
) -> Vec<usize> {
    let mut open: Vec<(usize, u8)> = Vec::with_capacity(parsed.mods.len());
    let mut lowest = u8::MAX;
    for (i, m) in parsed.mods.iter().enumerate() {
        if m.fractured || is_unrevealed_desecrated_mod(m) {
            continue;
        }
        if let Some(side) = side_filter
            && !m.side.eq_ignore_ascii_case(side)
        {
            continue;
        }
        let Some(eff_il) = whittling_effective_ilvl(m) else {
            return Vec::new();
        };
        if eff_il < lowest {
            lowest = eff_il;
        }
        open.push((i, eff_il));
    }
    if lowest == u8::MAX {
        return Vec::new();
    }
    open.into_iter()
        .filter(|&(_, ilvl)| ilvl == lowest)
        .map(|(i, _)| i)
        .collect()
}

/// The mods an Omen of Whittling can remove: the unfractured ones with the lowest modifier level, at random.
/// Empty when a level is unknown, because the wrong mod could then be named.
#[allow(dead_code)]
pub(crate) fn whittling_targets(parsed: &ParsedItem) -> Vec<usize> {
    whittling_targets_on_side(parsed, None)
}

/// True when `parsed` exhibits the PoE2 Combined Hybrid `%ES` game-mechanic trap (`> 100%`
/// explicit `%ES` on Gloves/Boots/Helmet/Focus, or `> 110%` on Body Armour), where a single
/// `%ES` line is a merged hybrid+pure mod and `Incurable Hide` risks bricking both.
pub fn is_combined_hybrid_es_trap(parsed: &ParsedItem) -> bool {
    let slot_id = slot_key_to_id(&parsed.slot_key);
    if !matches!(
        slot_id,
        SLOT_BOOTS | SLOT_GLOVES | SLOT_HELMET | SLOT_BODY | SLOT_FOCUS
    ) {
        return false;
    }
    let threshold = if slot_id == SLOT_BODY { 110.0 } else { 100.0 };
    let mut total_explicit_pct_es = 0.0f64;
    for m in &parsed.mods {
        let low = m.text.to_ascii_lowercase();
        if low.contains("bonded:") || low.contains("(rune)") || low.contains("minions") {
            continue;
        }
        if low.contains("% increased energy shield")
            || (low.contains("increased")
                && low.contains("energy shield")
                && !low.contains("recharge"))
        {
            let v = first_number(&low);
            if v > threshold {
                return true;
            }
            total_explicit_pct_es += v;
        }
    }
    total_explicit_pct_es > threshold
}

/// True when a parsed modifier is an unrevealed Desecrated Prefix/Suffix placeholder
/// (not a revealed Desecrated modifier and not a Forgemark/Bloodmark veil).
pub(super) fn is_unrevealed_desecrated_mod(m: &ParsedMod) -> bool {
    let low = m.text.to_ascii_lowercase();
    let name_low = m.name.to_ascii_lowercase();
    if low.contains("forgemark") || low.contains("bloodmark") {
        return false;
    }
    low.contains("desecrated prefix")
        || low.contains("desecrated suffix")
        || low.contains("desecrated modifier")
        || low.contains("veiled prefix")
        || low.contains("veiled suffix")
        || low.contains("veiled modifier")
        || low.contains("unrevealed desecrated")
        || name_low == "veiled"
        || name_low == "of the veil"
}

/// True when a parsed modifier is ANY unrevealed veil (Desecrated, Forgemark, or Bloodmark).
/// Forgemarks and Bloodvials must NEVER target an unrevealed modifier.
pub(super) fn is_unrevealed_mod(m: &ParsedMod) -> bool {
    if is_unrevealed_desecrated_mod(m) {
        return true;
    }
    let low = m.text.to_ascii_lowercase();
    low.contains("forgemark")
        || low.contains("bloodmarked")
        || low.contains("unrevealed")
}

/// True when the item's post-`Item Level:` modifier text contains a pending Forgemark or Bloodmark
/// veil (which must be revealed at the Reforging Bench before further crafting).
pub(super) fn has_pending_forgemark_or_bloodmark(item_text: &str) -> bool {
    let mut after_ilvl = false;
    for raw in item_text.lines() {
        let t = raw.trim();
        if t.starts_with("Item Level:") {
            after_ilvl = true;
            continue;
        }
        if !after_ilvl || t.is_empty() {
            continue;
        }
        let low = t.to_ascii_lowercase();
        if low.contains("forgemark") || low.contains("bloodmark") {
            return true;
        }
    }
    false
}

/// Game-rule check for Void Flux eligibility: explicit non-fractured, non-crafted, non-desecrated
/// single Elemental Resistance suffix.
pub(super) fn is_single_ele_res_suffix(m: &ParsedMod) -> bool {
    if m.side != "suffix" || m.fractured || m.crafted || m.desecrated {
        return false;
    }
    let low = m.text.to_ascii_lowercase();
    if low.contains("minions") || low.contains("all elemental") || low.contains("chaos") {
        return false;
    }
    low.contains("to fire resistance")
        || low.contains("to cold resistance")
        || low.contains("to lightning resistance")
}

/// Game-rule check for Void Flux: item must have zero explicit Chaos Resistance.
pub(super) fn has_explicit_chaos_res(parsed: &ParsedItem) -> bool {
    parsed.mods.iter().any(|m| {
        let low = m.text.to_ascii_lowercase();
        !low.contains("minions") && low.contains("to chaos resistance")
    })
}

pub(super) fn has_horror_mod(parsed: &ParsedItem) -> bool {
    parsed.mods.iter().any(|m| {
        let low = m.text.to_ascii_lowercase();
        low.contains("effect of socketed augment") || low.contains("effect of socketed items")
    })
}

pub(super) fn has_max_quality_mod(parsed: &ParsedItem) -> bool {
    parsed
        .mods
        .iter()
        .any(|m| m.text.to_ascii_lowercase().contains("to maximum quality"))
}

fn is_breach_ring(parsed: &ParsedItem) -> bool {
    parsed
        .base_type
        .to_ascii_lowercase()
        .contains("breach ring")
}

/// Game-rule check: detect the best PoE2 1.0 Catalyst family for a Ring or Amulet directly from
/// the item's actual modifiers (`ImplicitTags` / catalyst categories), returning
/// `(catalyst_name, catalyst_quality_kind, target_q, label)`.
pub(super) fn detect_jewellery_catalyst_plan(
    parsed: &ParsedItem,
    slot_id: u8,
    will_have_max_q20: bool,
) -> Option<(&'static str, &'static str, u8, String)> {
    let breach_base = is_breach_ring(parsed);
    let max_q: u8 = if breach_base && will_have_max_q20 {
        60
    } else if breach_base || will_have_max_q20 {
        40
    } else {
        20
    };

    if slot_id == SLOT_AMULET {
        // PoE2 1.0.1 Mods.datc64 ImplicitTags: +3 Minion / +3 Spell / +3 Melee reach +4 at Q34%.
        // (+3 Projectile & +3 Trap have empty ImplicitTags and cannot be scaled by any Catalyst!)
        for m in &parsed.mods {
            let low = m.text.to_ascii_lowercase();
            if low.contains("level of all ") && low.contains(" skills") && first_number(&low) >= 3.0
            {
                let target_q = if will_have_max_q20 { 34 } else { 20 };
                if low.contains("minion") {
                    return Some((
                        "Necrotic Catalyst",
                        "Minion Modifiers",
                        target_q,
                        format!("Q{target_q}% Necrotic Catalyst"),
                    ));
                }
                if low.contains("spell") {
                    return Some((
                        "Sibilant Catalyst",
                        "Caster Modifiers",
                        target_q,
                        format!("Q{target_q}% Sibilant Catalyst"),
                    ));
                }
                if low.contains("melee") {
                    return Some((
                        "Reaver Catalyst",
                        "Attack Modifiers",
                        target_q,
                        format!("Q{target_q}% Reaver Catalyst"),
                    ));
                }
            }
        }
        if will_have_max_q20 {
            return Some((
                "Carapace Catalyst",
                "Defence Modifiers",
                max_q,
                format!("Q{max_q}% Carapace Catalyst"),
            ));
        }
        return None;
    }

    if slot_id == SLOT_RING {
        // Pick the Catalyst matching the highest count of scalable modifiers on this Ring!
        let mut counts: [(&'static str, &'static str, usize); 5] = [
            ("Necrotic Catalyst", "Minion Modifiers", 0),
            ("Reaver Catalyst", "Attack Modifiers", 0),
            ("Flesh Catalyst", "Life Modifiers", 0),
            ("Chayula's Catalyst", "Chaos Modifiers", 0),
            ("Adaptive Catalyst", "Attribute Modifiers", 0),
        ];
        for m in &parsed.mods {
            let low = m.text.to_ascii_lowercase();
            if low.contains("minion") && !low.contains("melee splash") {
                counts[0].2 += 1;
            }
            if low.contains("to attacks") || low.contains("attack speed") {
                counts[1].2 += 1;
            }
            if low.contains("to maximum life") && !low.contains("minion") {
                counts[2].2 += 1;
            }
            if low.contains("chaos") && !low.contains("minion") {
                counts[3].2 += 1;
            }
            if low.contains("to strength")
                || low.contains("to dexterity")
                || low.contains("to intelligence")
                || low.contains("to all attributes")
            {
                counts[4].2 += 1;
            }
        }
        let best = counts.into_iter().max_by_key(|c| c.2)?;
        if best.2 >= 2 || (will_have_max_q20 && best.2 >= 1) {
            return Some((best.0, best.1, max_q, format!("Q{max_q}% {}", best.0)));
        }
    }

    None
}

pub(super) fn slot_bone_name(cat: u8) -> &'static str {
    match cat {
        CAT_ARMOUR => "Preserved Rib",
        CAT_JEWELLERY => "Preserved Collarbone",
        CAT_WEAPON | CAT_QUIVER => "Preserved Jawbone",
        _ => "Preserved Cranium",
    }
}

pub(super) fn slot_ancient_bone_name(cat: u8) -> Option<&'static str> {
    match cat {
        CAT_ARMOUR => Some("Ancient Rib"),
        CAT_JEWELLERY => Some("Ancient Collarbone"),
        CAT_WEAPON | CAT_QUIVER => Some("Ancient Jawbone"),
        _ => None,
    }
}

pub(super) fn slot_base_forgemark_name(slot_id: u8, prices: &SolverPrices) -> Option<&'static str> {
    match slot_category(slot_id) {
        CAT_ARMOUR => Some("Scarlet Hide"),
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices.price_chaos("Scarlet Hide").unwrap_or(f64::INFINITY);
                let gold = prices.price_chaos("Vermilion Gold").unwrap_or(f64::INFINITY);
                Some(if hide <= gold {
                    "Scarlet Hide"
                } else {
                    "Vermilion Gold"
                })
            } else {
                Some("Vermilion Gold")
            }
        }
        CAT_WEAPON | CAT_QUIVER => Some("Crimson Iron"),
        _ => None,
    }
}

pub(super) fn slot_forgemark_name(slot_id: u8, prices: &SolverPrices) -> &'static str {
    match slot_category(slot_id) {
        CAT_ARMOUR => "Incurable Hide",
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices
                    .price_chaos("Incurable Hide")
                    .unwrap_or(f64::INFINITY);
                let gold = prices.price_chaos("Auric Gold").unwrap_or(f64::INFINITY);
                if hide <= gold {
                    "Incurable Hide"
                } else {
                    "Auric Gold"
                }
            } else {
                "Auric Gold"
            }
        }
        CAT_WEAPON | CAT_QUIVER => "Sanguine Iron",
        _ => "Raw Bloodstone",
    }
}

pub(super) fn slot_perfect_forgemark_name(slot_id: u8, prices: &SolverPrices) -> Option<&'static str> {
    match slot_category(slot_id) {
        CAT_ARMOUR => Some("Undying Hide"),
        CAT_JEWELLERY => {
            if slot_id == SLOT_BELT {
                let hide = prices
                    .price_chaos("Undying Hide")
                    .unwrap_or(f64::INFINITY);
                let gold = prices
                    .price_chaos("Eternal Gold")
                    .unwrap_or(f64::INFINITY);
                Some(if hide <= gold { "Undying Hide" } else { "Eternal Gold" })
            } else {
                Some("Eternal Gold")
            }
        }
        CAT_WEAPON | CAT_QUIVER => Some("Sovereign Iron"),
        _ => None,
    }
}

pub(super) fn slot_num_label(parsed: &ParsedItem, mod_idx: usize) -> String {
    let Some(target) = parsed.mods.get(mod_idx) else {
        return String::new();
    };
    let mut ordinal = 0u8;
    for (i, m) in parsed.mods.iter().enumerate() {
        if m.side == target.side {
            ordinal += 1;
            if i == mod_idx {
                let prefix = if target.side == "prefix" { "P" } else { "S" };
                return format!("{prefix}{ordinal}");
            }
        }
    }
    String::new()
}
