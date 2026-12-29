//! Which possible results of a craft are worth looking up a price for.

use super::*;

/// Extract the clean added modifier line from a legal `ESSENCE_RARE` `outcome_summary`
/// (e.g. `"[Suffix] +2 to Level of all Minion Skills"` -> `"+2 to Level of all Minion Skills"`).
fn extract_essence_added_mod(outcome_summary: &str) -> Option<String> {
    let trimmed = outcome_summary.trim();
    let stripped = trimmed
        .strip_prefix("[Prefix]")
        .or_else(|| trimmed.strip_prefix("[Suffix]"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if stripped.is_empty() || stripped.eq_ignore_ascii_case("Guaranteed essence modifier") {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Returns `true` when `m` is genuinely a weak/dead Whittling target (never a keeper mod!).
fn is_whittle_dead_mod(m: &poe2_craft_solver::ParsedMod) -> bool {
    if m.fractured || m.ilvl == 0 || m.ilvl > 45 {
        return false;
    }
    // Never Whittle a keeper mod (`is_good == true`) unless it is a T5+ junk roll.
    if m.is_good && m.tier < 5 {
        return false;
    }
    // Never Whittle T1/T2 mods (e.g. Ring T1 Minion AS at i18)
    if matches!(m.tier, 1 | 2) {
        return false;
    }
    true
}

/// Maximum distinct Whittle replacement queries tried when the first returns thin comps (`n < 3`).
pub(super) const MAX_WHITTLE_OUTCOME_TRIES: usize = 3;

pub(super) fn annotate_whittle_for_side(
    mods: &[poe2_craft_solver::ParsedMod],
    move_name: &str,
    side_filter: Option<&str>,
) -> String {
    let mut unfrac: Vec<&poe2_craft_solver::ParsedMod> = mods
        .iter()
        .filter(|m| {
            !m.fractured
                && m.ilvl > 0
                && side_filter.is_none_or(|s| m.side.eq_ignore_ascii_case(s))
        })
        .collect();
    if unfrac.len() < 2 {
        return move_name.to_string();
    }
    unfrac.sort_by_key(|m| m.ilvl);
    let lo = unfrac[0];
    let next = unfrac[1];
    let side_ch = side_letter(&lo.side);
    let verb = if side_filter.is_some() { "snipes" } else { "targets" };
    let scope = if side_filter.is_some() {
        format!(" {side_ch}")
    } else {
        String::new()
    };
    let note = if next.ilvl > lo.ilvl {
        format!(
            "{verb} {side_ch} i{}; next-lowest{scope} i{} -> any <i{}{scope} miss stays re-whittleable!",
            lo.ilvl, next.ilvl, next.ilvl
        )
    } else {
        format!(
            "{verb} {side_ch} i{}; tied with another{scope} i{} mod (50/50 target!)",
            lo.ilvl, next.ilvl
        )
    };

    for marker in ["(targets ", "(snipes "] {
        if let Some(start) = move_name.find(marker)
            && let Some(rel_end) = move_name[start..].find(')')
        {
            let end = start + rel_end;
            return format!("{}({note}){}", &move_name[..start], &move_name[end + 1..]);
        }
    }
    format!("{move_name} ({note})")
}

/// Annotate an `Omen of Whittling` move name with the second-lowest unfractured mod `ilvl`
/// (e.g. `targets S i11; next-lowest i65 -> any <i65 miss stays re-whittleable!`) so the reader knows
/// immediately when a Whittle miss remains safely re-whittleable.
pub fn annotate_whittle_rewhittle_note(
    mods: &[poe2_craft_solver::ParsedMod],
    move_name: &str,
) -> String {
    annotate_whittle_for_side(mods, move_name, None)
}

/// Build ordered outcome comp candidates for `Omen of Whittling` when it targets a dead/low-ilvl mod
/// (e.g., `i11` T5 Spell Crit on a high-ES `+1 Minion` Focus), simulating replacing that dead mod
/// with desirable non-duplicate suffixes/prefixes so `build_craft_brief` can fall back to broader
/// liquid comps (`n >= 3`) if the first candidate (e.g. `ChaosRes>=20%`) returns `n < 3`.
pub(super) fn select_whittle_outcome_candidates(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    max_target_ilvl: u8,
    require_opp_side_full: bool,
) -> Vec<(String, LiveCompQueryInput)> {
    let Some(whittle_mv) = legal_report
        .legal_moves
        .iter()
        .find(|m| m.kind == "WHITTLE_P")
        .or_else(|| {
            legal_report
                .legal_moves
                .iter()
                .find(|m| m.kind == "WHITTLE_G")
        })
    else {
        return Vec::new();
    };

    // Find lowest-ilvl unfractured mod that Whittling will remove
    let Some(target) = parsed
        .mods
        .iter()
        .filter(|m| !m.fractured && m.ilvl > 0)
        .min_by_key(|m| m.ilvl)
    else {
        return Vec::new();
    };

    // Never Whittle a keeper mod or high-ilvl mod
    if !is_whittle_dead_mod(target) || target.ilvl > max_target_ilvl {
        return Vec::new();
    }

    let target_is_suffix = target.side.eq_ignore_ascii_case("suffix");
    if require_opp_side_full {
        let opp_side_full = if target_is_suffix {
            legal_report.max_prefixes == 0 || legal_report.prefixes >= legal_report.max_prefixes
        } else {
            legal_report.max_suffixes == 0 || legal_report.suffixes >= legal_report.max_suffixes
        };
        if !opp_side_full {
            return Vec::new();
        }
    }

    let base_mods: Vec<String> = as_is_input
        .mods
        .iter()
        .filter(|m| !m.eq_ignore_ascii_case(&target.text))
        .cloned()
        .collect();
    let base_factors: Vec<(String, f64)> = as_is_input
        .mod_factors
        .iter()
        .filter(|(txt, _)| !txt.eq_ignore_ascii_case(&target.text))
        .cloned()
        .collect();
    let all_low = base_mods.join(" | ").to_ascii_lowercase();
    let is_atk_wep = is_attack_weapon_slot(legal_report.slot_id);

    let mut out = Vec::new();
    let mut seen_hashes = std::collections::HashSet::new();
    seen_hashes.insert(as_is_query_hash.to_string());

    let mut push_mod_replacements = |reps: &[(&str, &str)]| {
        for &(rep_mod, rep_lbl) in reps {
            let mut sim = as_is_input.clone();
            let mut sim_mods = base_mods.clone();
            sim_mods.push(rep_mod.to_string());
            sim.mods = sim_mods;
            let mut sim_factors = base_factors.clone();
            sim_factors.push((rep_mod.to_string(), 3.0));
            sim.mod_factors = sim_factors;
            let built = build_live_comp_search_query(&sim);
            if seen_hashes.insert(built.query_hash) {
                out.push((format!("{} -> hit {rep_lbl}", whittle_mv.name), sim));
            }
        }
    };

    if is_atk_wep {
        // Attack weapons CANNOT roll ChaosRes, EleRes, Life, Rarity, Cast Speed, or More Spell Dmg.
        // Simulate realistic weapon-legal Suffix (+Skills / Attack Speed DPS bump) or Prefix DPS hits.
        let (dps_mult, dps_lbl) = if target_is_suffix {
            let is_ranged = matches!(
                legal_report.slot_id,
                poe2_craft_solver::state::SLOT_BOW | poe2_craft_solver::state::SLOT_CROSSBOW
            );
            let mut wep_reps: Vec<(&str, &str)> = Vec::new();
            if is_ranged && !all_low.contains("projectile skills") {
                wep_reps.push(("+4 to Level of all Projectile Skills", "+4 Proj"));
            } else if !is_ranged && !all_low.contains("melee skills") {
                wep_reps.push(("+4 to Level of all Melee Skills", "+4 Melee"));
            }
            if !all_low.contains("attack skills") {
                wep_reps.push(("+3 to Level of all Attack Skills", "+3 Attack"));
            }
            push_mod_replacements(&wep_reps);
            (1.18, "Attack Speed (~+18% DPS)")
        } else {
            (1.25, "Phys/Ele Prefix (~+25% DPS)")
        };
        if as_is_input.total_dps >= 150.0 {
            let mut sim = as_is_input.clone();
            sim.mods = base_mods;
            sim.mod_factors = base_factors;
            sim.total_dps = (as_is_input.total_dps * dps_mult).round();
            if as_is_input.phys_dps > 0.0 {
                sim.phys_dps = (as_is_input.phys_dps * dps_mult).round();
            }
            let built = build_live_comp_search_query(&sim);
            if seen_hashes.insert(built.query_hash) {
                out.push((format!("{} -> hit {dps_lbl}", whittle_mv.name), sim));
            }
        }
        return out;
    }

    let has_chaos_res = all_low.contains("chaos resistance");
    let has_int = all_low.contains("to intelligence") || all_low.contains("to all attributes");
    let has_cold_res = all_low.contains("cold resistance");
    let has_light_res = all_low.contains("lightning resistance");
    let has_fire_res = all_low.contains("fire resistance");
    let has_cast_spd = all_low.contains("cast speed");
    let has_life = base_mods.iter().any(|m| {
        let l = m.to_ascii_lowercase();
        l.contains("to maximum life") && !l.contains("minions")
    });
    let has_rarity = all_low.contains("rarity of items found");
    let has_more_spell = all_low.contains("more spell damage");

    // Try high-value realistic replacement suffixes/prefixes without duplicating existing families
    let replacements: Vec<(&str, &str)> = if target_is_suffix {
        let mut r = Vec::new();
        if !has_chaos_res {
            r.push(("+25% to Chaos Resistance", "Chaos Res"));
        }
        if !has_int {
            r.push(("+30 to Intelligence", "Int"));
        }
        if !has_cold_res {
            r.push(("+38% to Cold Resistance", "Cold Res"));
        } else if !has_light_res {
            r.push(("+38% to Lightning Resistance", "Lightning Res"));
        } else if !has_fire_res {
            r.push(("+38% to Fire Resistance", "Fire Res"));
        }
        if !has_cast_spd {
            r.push(("20% increased Cast Speed", "Cast Speed"));
        }
        r
    } else {
        let mut r = Vec::new();
        if !has_life {
            r.push(("+90 to maximum Life", "Life"));
        }
        if !has_rarity {
            r.push(("20% increased Rarity of Items found", "Rarity"));
        }
        if !has_more_spell {
            r.push(("25% more Spell Damage", "more Spell Dmg"));
        }
        r
    };

    push_mod_replacements(&replacements);
    out
}

/// First Whittle outcome comp candidate (convenience wrapper over [`select_whittle_outcome_candidates`]).
#[cfg(test)]
pub(super) fn select_whittle_outcome_candidate(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    max_target_ilvl: u8,
) -> Option<(String, LiveCompQueryInput)> {
    select_whittle_outcome_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        max_target_ilvl,
        false,
    )
    .into_iter()
    .next()
}

/// Returns `true` when an `ESSENCE_RARE` / Alloy mod is too low-impact or mismatched for the
/// item's archetype to justify an extra Trade2 outcome comp query.
pub(super) fn is_low_impact_or_mismatched_essence(
    added_mod: &str,
    omen: &str,
    is_atk_weapon: bool,
) -> bool {
    // Skip completely un-omened Rare Essences/Alloys (random mod removal across both sides)
    if omen.trim().eq_ignore_ascii_case("NONE") {
        return true;
    }
    let low = added_mod.to_ascii_lowercase();
    // Skip caster stats on martial attack weapons (e.g. Mana Cost Efficiency / Cast Speed on Quarterstaff)
    if is_atk_weapon
        && (low.contains("mana cost efficiency")
            || low.contains("cast speed")
            || low.contains("spell damage"))
    {
        return true;
    }
    // Skip tiny <=10 All Attributes riders (e.g. Transcendent Alloy `+(7—10) to all Attributes`)
    if low.contains("to all attributes") {
        for clause in crate::live_comps::split_mod_clauses(added_mod) {
            let cl = clause.to_ascii_lowercase();
            if cl.contains("to all attributes") {
                let first_num = cl
                    .split(|c: char| !c.is_ascii_digit())
                    .find(|s| !s.is_empty())
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                if first_num <= 10 {
                    return true;
                }
            }
        }
    }
    false
}

/// Pick the best deterministic post-craft outcome comp candidate(s): dead-mod `Omen of Whittling`
/// FIRST when a clean `ilvl <= 30` dead mod exists (returning ordered replacement fallbacks so thin
/// `n < 3` queries can broaden to liquid comps), then top Rare Essence/Alloy, then broader
/// `ilvl <= 45` Whittle fallback. Returns `Vec<(move_name, is_essence_rare, sim_input)>`.
pub(super) fn select_outcome_comp_candidates(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    as_is_total_matches: u64,
) -> Vec<(String, bool, LiveCompQueryInput)> {
    // 1) Clean low-ilvl dead-mod Whittle (only when opposite affix side is full, e.g. Eagle Weaver's
    //    3P/3S S T5 i11 Spell Crit) takes priority so Essences never starve clean Whittle comps!
    let whittle_clean = select_whittle_outcome_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        30,
        true,
    );
    if !whittle_clean.is_empty() {
        return whittle_clean
            .into_iter()
            .map(|(mv_name, sim)| (mv_name, false, sim))
            .collect();
    }

    // 2) Top high-signal Rare Essence/Alloy (skip when As-Is market is already ultra-thin n <= 2)
    let is_atk_wep = is_attack_weapon_slot(legal_report.slot_id);
    if as_is_total_matches > 2 {
        let mut candidates: Vec<(&str, f64, String)> = legal_report
            .legal_moves
            .iter()
            .filter(|m| {
                matches!(
                    m.kind.as_str(),
                    "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
                )
            })
            .filter_map(|m| {
                let added_mod = extract_essence_added_mod(&m.outcome_summary)?;
                if is_low_impact_or_mismatched_essence(&added_mod, &m.omen, is_atk_wep) {
                    return None;
                }
                Some((m.name.as_str(), m.step_cost_d, added_mod))
            })
            .collect();

        // Prioritize high-signal essence mods that Trade2 live comps can filter on, then lowest step cost
        candidates.sort_by(|a, b| {
            let score = |s: &str| -> u8 {
                let low = s.to_ascii_lowercase();
                if low.contains("minion skills")
                    || low.contains("melee skills")
                    || low.contains("spell skills")
                    || low.contains("projectile skills")
                    || low.contains("attack skills")
                    || low.contains("movement speed")
                    || low.contains("to spirit")
                    || low.contains("cast speed")
                    || low.contains("mana cost efficiency")
                    || low.contains("more spell damage")
                    || low.contains("rarity of items found")
                    || low.contains("chaos resistance")
                    || low.contains("maximum life")
                    || low.contains("all elemental resistances")
                    || low.contains("all attributes")
                    || low.contains("minions have")
                {
                    0
                } else {
                    1
                }
            };
            score(&a.2)
                .cmp(&score(&b.2))
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.0.cmp(b.0))
        });

        for (mv_name, _, added_mod) in candidates {
            let mut sim = as_is_input.clone();
            sim.mods.push(added_mod.clone());
            sim.mod_factors.push((added_mod, 3.0));
            let built = build_live_comp_search_query(&sim);
            if built.query_hash != as_is_query_hash {
                return vec![(mv_name.to_string(), true, sim)];
            }
        }
    }

    // 2b) Open-Prefix attack weapon (e.g. P=2/3, S=3/3 physical weapon with Preserved Jawbone / Greater Exalt):
    //     simulate hitting a strong 3rd Prefix (~+25% DPS) instead of jumping straight to a risky
    //     [WARN: opp side open!] Whittle.
    if is_atk_wep
        && legal_report.prefixes < legal_report.max_prefixes
        && as_is_input.total_dps >= 150.0
        && let Some(open_p_mv) = legal_report
            .legal_moves
            .iter()
            .find(|m| m.kind == "RIB_P")
            .or_else(|| legal_report.legal_moves.iter().find(|m| m.kind == "EXALT_P"))
    {
        let mut sim = as_is_input.clone();
        sim.total_dps = (as_is_input.total_dps * 1.25).round();
        if as_is_input.phys_dps > 0.0 {
            sim.phys_dps = (as_is_input.phys_dps * 1.25).round();
        }
        let built = build_live_comp_search_query(&sim);
        if built.query_hash != as_is_query_hash {
            return vec![(
                format!("{} -> hit Flat Phys/Ele Prefix (~+25% DPS)", open_p_mv.name),
                false,
                sim,
            )];
        }
    }

    // 3) Broader dead-mod Whittle fallback (ilvl <= 45)
    select_whittle_outcome_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        45,
        false,
    )
    .into_iter()
    .map(|(mv_name, sim)| (mv_name, false, sim))
    .collect()
}

#[cfg(test)]
pub(super) fn select_outcome_comp_candidate(
    parsed: &ParsedItem,
    as_is_input: &LiveCompQueryInput,
    as_is_query_hash: &str,
    legal_report: &LegalMovesReport,
    as_is_total_matches: u64,
) -> Option<(String, bool, LiveCompQueryInput)> {
    select_outcome_comp_candidates(
        parsed,
        as_is_input,
        as_is_query_hash,
        legal_report,
        as_is_total_matches,
    )
    .into_iter()
    .next()
}
