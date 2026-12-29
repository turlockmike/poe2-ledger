//! What the brief draws on: lessons, own sales, playbook entries and live listings.

use super::*;

/// Load active, non-expired lessons matching `slot_key` (or `"all"` / `"*"`) from `craft_lessons.json`.
/// Gracefully returns an empty vector if the file does not exist or cannot be parsed.
pub fn load_active_slot_lessons(
    league_dir: &Path,
    slot_key: &str,
    now: DateTime<Utc>,
) -> Vec<CraftLesson> {
    let path = craft_lessons_path(league_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let lessons: Vec<CraftLesson> = if let Ok(arr) = serde_json::from_str::<Vec<CraftLesson>>(&raw)
    {
        arr
    } else if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
        val.get("lessons")
            .and_then(|l| serde_json::from_value::<Vec<CraftLesson>>(l.clone()).ok())
            .unwrap_or_default()
    } else {
        return Vec::new();
    };

    lessons
        .into_iter()
        .filter(|l| !l.lesson.trim().is_empty())
        .filter(|l| l.is_active_at(now))
        .filter(|l| slot_matches(&l.slot, slot_key))
        .take(MAX_BRIEF_LESSONS)
        .collect()
}

/// Load up to `MAX_BRIEF_RECENT_SALES` recent completed `Sell` records matching `slot_key` from `trades.jsonl`.
pub fn load_recent_slot_sales(
    league_dir: &Path,
    slot_key: &str,
    base_type: &str,
) -> Vec<BriefRecentSale> {
    let path = trades_path_in_league_dir(league_dir);
    let records = read_trades(&path);
    if records.is_empty() {
        return Vec::new();
    }
    let short = slot_key_to_short(slot_key);
    let base_low = base_type.trim().to_ascii_lowercase();

    let mut matched: Vec<&TradeRecord> = records
        .iter()
        .filter(|r| r.side == TradeSide::Sell && !r.item_name.trim().is_empty())
        .filter(|r| trade_item_matches_slot(&r.item_name, short, &base_low))
        .collect();

    // Newest first by RFC3339 timestamp string
    matched.sort_by(|a, b| b.ts_utc.cmp(&a.ts_utc));
    matched
        .into_iter()
        .take(MAX_BRIEF_RECENT_SALES)
        .map(|r| BriefRecentSale {
            ts_utc: r.ts_utc.clone(),
            item_name: r.item_name.clone(),
            price_label: format_price_label(r.price_amount, &r.price_currency),
            div_value: (r.div_value * 100.0).round() * 0.01,
        })
        .collect()
}

/// Load matching `GO` and `TRAP` strategies for `slot_key` from `morning_craft_playbook.json`.
pub fn load_slot_playbook_hits(
    league_dir: &Path,
    data_dir: Option<&Path>,
    slot_key: &str,
) -> Vec<BriefPlaybookHit> {
    let candidate_league = league_dir.join(crate::paths::PLAYBOOK_FILENAME);
    let pb_path = if candidate_league.is_file() {
        Some(candidate_league)
    } else if let Some(dd) = data_dir {
        let fallback = dd.join(crate::paths::PLAYBOOK_FILENAME);
        fallback.is_file().then_some(fallback)
    } else {
        // Also check parent/leagues fallback only if explicitly under league_dir
        let _ = playbook_path;
        None
    };

    let Some(path) = pb_path else {
        return Vec::new();
    };
    let Ok(pb) = CraftPlaybook::load(&path) else {
        return Vec::new();
    };

    let mut matching: Vec<&PlaybookStrategy> = pb
        .strategies
        .iter()
        .filter(|s| matches!(s.parsed_verdict(), StrategyVerdict::Go | StrategyVerdict::Trap))
        .filter(|s| slot_matches(&s.slot, slot_key))
        .collect();

    // Put TRAP warnings and high-EV GO strategies first
    matching.sort_by(|a, b| {
        let a_trap = a.is_trap();
        let b_trap = b.is_trap();
        b_trap
            .cmp(&a_trap)
            .then_with(|| b.ev_div_or_zero().total_cmp(&a.ev_div_or_zero()))
    });

    matching
        .into_iter()
        .take(MAX_BRIEF_PLAYBOOK_HITS)
        .map(|s| BriefPlaybookHit {
            verdict: s.parsed_verdict().as_str().to_string(),
            title: s.title.clone(),
            cost_per_attempt: s.cost_per_attempt.clone(),
            exit_summary: s.exit_summary.clone(),
            note: s.trap_note().to_string(),
        })
        .collect()
}

pub fn slot_matches(filter_slot: &str, item_slot_key: &str) -> bool {
    let f = filter_slot.trim().to_ascii_lowercase();
    if f.is_empty() || f == "all" || f == "*" || f == "global" {
        return true;
    }
    let item_low = item_slot_key.trim().to_ascii_lowercase();
    if f == item_low {
        return true;
    }
    let f_short = slot_key_to_short(filter_slot);
    let item_short = slot_key_to_short(item_slot_key);
    // Avoid false positives when slot_key_to_short defaults unrecognized strings to "boots"
    if f_short == item_short {
        if f_short == "boots" {
            return f.contains("boot")
                || f.contains("sandal")
                || f.contains("greave")
                || f.contains("shoe")
                || f.contains("slipper")
                || f.contains("sabaton")
                || f.contains("legging");
        }
        return true;
    }
    false
}

fn trade_item_matches_slot(item_name: &str, slot_short: &str, base_low: &str) -> bool {
    let low = item_name.to_ascii_lowercase();
    if !base_low.is_empty() && low.contains(base_low) {
        return true;
    }
    let keywords: &[&str] = match slot_short {
        "boots" => &["sandals", "boots", "greaves", "shoes", "slippers", "sabatons", "leggings"],
        "gloves" => &["gloves", "gauntlets", "mitts", "wraps", "bracers", "cuffs"],
        "helmet" => &["tiara", "circlet", "helm", "crown", "hood", "mask", "cap", "visage", "coif"],
        "focus" => &["focus", "foci"],
        "body" => &["robe", "vestment", "regalia", "armour", "jacket", "coat", "plate", "mail", "garb", "mantle", "tunic", "cuirass", "raiment"],
        "shield" => &["shield", "buckler", "targe", "aegis"],
        "ring" => &["ring"],
        "amulet" => &["amulet"],
        "belt" => &["belt", "sash"],
        "quiver" => &["quiver"],
        "wand" => &["wand"],
        "sceptre" => &["sceptre"],
        "staff" => &["staff"],
        "quarterstaff" => &["quarterstaff", "talisman"],
        "bow" => &["bow"],
        "crossbow" => &["crossbow"],
        "spear" => &["spear"],
        "mace" => &["mace", "maul", "hammer", "flail"],
        "sword" => &["sword", "blade", "axe", "dagger", "claw"],
        "jewel" => &["jewel"],
        _ => &[],
    };
    keywords.iter().any(|kw| low.contains(kw))
}

fn format_age_label(indexed_utc: &str, now: DateTime<Utc>) -> String {
    let Ok(dt) = DateTime::parse_from_rfc3339(indexed_utc.trim()) else {
        return String::new();
    };
    let secs = (now - dt.with_timezone(&Utc)).num_seconds().max(0);
    if secs < 3600 {
        format!("{}m", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

pub(super) fn summarize_live_comps(
    label: &str,
    move_tested: Option<String>,
    res: &LiveCompsResult,
    now: DateTime<Utc>,
) -> BriefCompSummary {
    let listings = res
        .listings
        .iter()
        .take(MAX_PROMPT_COMP_LISTINGS)
        .map(|l| BriefCompListing {
            price_label: l.price_label.clone(),
            price_div: l.price_div,
            age_label: format_age_label(&l.indexed_utc, now),
            base_type: l.base_type.clone(),
            ilvl: l.ilvl,
            key_stats: l.key_stats.clone(),
        })
        .collect();
    BriefCompSummary {
        label: label.to_string(),
        move_tested,
        query_summary: res.filter_summary.clone(),
        total_matches: res.total_matches,
        comp_count: res.comp_count,
        floor_div: res.floor_div,
        median_div: res.median_div,
        from_cache: res.from_cache,
        stale: res.stale,
        trade_url: res.trade_url.clone(),
        listings,
    }
}

/// Build a [`LiveCompQueryInput`] from a parsed PoE2 item, using Q20+Greater Iron Rune projected
/// defences / weapon DPS for uncorrupted items (and exact observed values for corrupted items).
pub fn live_comp_input_from_parsed(parsed: &ParsedItem, league: &str) -> LiveCompQueryInput {
    let (root, meta) = state_from_parsed(parsed);
    let (proj_a, proj_b, proj_c) = projected_defences(&root, &meta, false);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (es, ev, ar, total_dps, phys_dps) = if parsed.corrupted {
        (
            parsed.energy_shield.max(0) as f64,
            parsed.evasion.max(0) as f64,
            parsed.armour.max(0) as f64,
            parsed.total_dps,
            parsed.phys_dps,
        )
    } else if is_atk_weapon {
        (
            0.0,
            0.0,
            0.0,
            (proj_a.max(0) as f64).max(parsed.total_dps),
            (proj_b.max(0) as f64).max(parsed.phys_dps),
        )
    } else {
        (
            proj_a.max(parsed.energy_shield).max(0) as f64,
            proj_b.max(parsed.evasion).max(0) as f64,
            proj_c.max(parsed.armour).max(0) as f64,
            parsed.total_dps,
            parsed.phys_dps,
        )
    };

    let mut mods: Vec<String> = parsed
        .mods
        .iter()
        .filter(|m| !m.text.trim().is_empty())
        .map(|m| {
            let scaled = if m.quality_inc_pct > 0 {
                scale_mod_numbers_for_quality(&m.text, m.quality_inc_pct)
            } else {
                m.text.clone()
            };
            if m.desecrated && !scaled.to_ascii_lowercase().contains("(desecrated)") {
                format!("{scaled} (desecrated)")
            } else {
                scaled
            }
        })
        .collect();
    for imp in &parsed.implicits {
        let trimmed = imp.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.to_ascii_lowercase().contains("(implicit)") {
            mods.push(trimmed.to_string());
        } else {
            mods.push(format!("{trimmed} (implicit)"));
        }
    }

    let min_quality = if parsed.quality >= 50 {
        Some(50u8)
    } else if parsed.quality >= 34 {
        Some(parsed.quality.min(40))
    } else {
        None
    };
    let cat = poe2_craft_solver::slot_category(meta.slot_id);
    let min_sockets = if parsed.sockets >= 2
        && !matches!(
            cat,
            poe2_craft_solver::CAT_JEWELLERY
                | poe2_craft_solver::CAT_QUIVER
                | poe2_craft_solver::CAT_JEWEL
        ) {
        Some(parsed.sockets)
    } else {
        None
    };
    let is_exceptional_armour_base = !parsed.corrupted
        && cat == poe2_craft_solver::CAT_ARMOUR
        && ((meta.slot_id == poe2_craft_solver::state::SLOT_BODY && parsed.sockets >= 3)
            || (meta.slot_id != poe2_craft_solver::state::SLOT_BODY && parsed.sockets >= 2))
        && poe2_craft_solver::is_top_tier_base(&meta);
    let exact_base_type = crate::live_comps::CHASE_IMPLICIT_BASES
        .iter()
        .copied()
        .find(|b| b.eq_ignore_ascii_case(parsed.base_type.trim()))
        .map(String::from)
        .or_else(|| {
            is_exceptional_armour_base
                .then(|| parsed.base_type.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let is_desecrated = parsed.mods.iter().any(|m| m.desecrated);
    let has_horror = root.has_horror()
        || parsed
            .mods
            .iter()
            .any(|m| m.text.to_ascii_lowercase().contains("effect of socketed augment"));
    let has_max_quality_20 = root.has_crafted_chase()
        || parsed
            .mods
            .iter()
            .any(|m| m.text.to_ascii_lowercase().contains("to maximum quality"));

    let is_sanctified = parsed
        .lock_reason
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("SANCTIFIED"));
    let is_corrupted = parsed.corrupted && !is_sanctified;

    LiveCompQueryInput {
        league: league.to_string(),
        slot_key: parsed.slot_key.clone(),
        base_type: parsed.base_type.clone(),
        ilvl: parsed.ilvl,
        corrupted: is_corrupted,
        is_sanctified,
        es,
        ev,
        ar,
        total_dps,
        phys_dps,
        mods,
        mod_factors: Vec::new(),
        min_quality,
        min_sockets,
        exact_base_type,
        is_desecrated,
        has_horror,
        has_max_quality_20,
    }
}

fn scale_mod_numbers_for_quality(line: &str, quality_inc_pct: u8) -> String {
    let mult = 1.0 + (quality_inc_pct as f64) * 0.01;
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n && (bytes[i].is_ascii_digit() || (!has_dot && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    has_dot = true;
                }
                i += 1;
            }
            let num_str = &line[start..i];
            if let Ok(v) = num_str.parse::<f64>() {
                let sv = (v * mult).floor() as i64;
                out.push_str(&sv.to_string());
                if i < n
                    && bytes[i] == b'('
                    && let Some(rel_end) = line[i..].find(')')
                {
                    i += rel_end + 1;
                }
            } else {
                out.push_str(num_str);
            }
        } else {
            let Some(ch) = line[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::{Poe2Db, parse_poe2_item};

    #[test]
    fn exceptional_top_tier_armour_pins_exact_base_type_unless_corrupted_or_normal_sockets() {
        let pdb = Poe2Db::default();
        let vile_3s = "Item Class: Body Armours\nRarity: Rare\nRift Cloak\nVile Robe\n--------\nEnergy Shield: 484 (augmented)\n--------\nSockets: S S S\n--------\nItem Level: 80\n--------\n+95 to maximum Energy Shield\n";
        let vile_2s = vile_3s.replace("Sockets: S S S", "Sockets: S S");
        let vile_3s_corrupted = format!("{vile_3s}--------\nCorrupted\n");
        let gloves_top_2s = "Item Class: Gloves\nRarity: Rare\nGlyph Hold\nSirenscale Gloves\n--------\nEnergy Shield: 240 (augmented)\n--------\nSockets: S S\n--------\nItem Level: 80\n--------\n+40 to maximum Energy Shield\n";
        let gloves_top_1s = gloves_top_2s.replace("Sockets: S S", "Sockets: S");
        let gloves_mid_2s = gloves_top_2s.replace("Sirenscale Gloves", "Adorned Gloves");

        let p_vile_3s = parse_poe2_item(vile_3s, &pdb).expect("parse 3S Vile Robe");
        let p_vile_2s = parse_poe2_item(&vile_2s, &pdb).expect("parse 2S Vile Robe");
        let p_vile_corr = parse_poe2_item(&vile_3s_corrupted, &pdb).expect("parse corrupted 3S Vile Robe");
        let p_gloves_top_2s = parse_poe2_item(gloves_top_2s, &pdb).expect("parse 2S Sirenscale Gloves");
        let p_gloves_top_1s = parse_poe2_item(&gloves_top_1s, &pdb).expect("parse 1S Sirenscale Gloves");
        let p_gloves_mid_2s = parse_poe2_item(&gloves_mid_2s, &pdb).expect("parse 2S Adorned Gloves");

        assert_eq!(
            live_comp_input_from_parsed(&p_vile_3s, "Standard").exact_base_type.as_deref(),
            Some("Vile Robe"),
            "clean 3S top-tier Body Armour should pin exact_base_type"
        );
        assert_eq!(
            live_comp_input_from_parsed(&p_vile_2s, "Standard").exact_base_type,
            None,
            "normal 2S Body Armour should not pin exact_base_type"
        );
        assert_eq!(
            live_comp_input_from_parsed(&p_vile_corr, "Standard").exact_base_type,
            None,
            "corrupted 3S Body Armour should not pin exact_base_type"
        );
        assert_eq!(
            live_comp_input_from_parsed(&p_gloves_top_2s, "Standard").exact_base_type.as_deref(),
            Some("Sirenscale Gloves"),
            "clean 2S top-tier Gloves should pin exact_base_type"
        );
        assert_eq!(
            live_comp_input_from_parsed(&p_gloves_top_1s, "Standard").exact_base_type,
            None,
            "normal 1S Gloves should not pin exact_base_type"
        );
        assert_eq!(
            live_comp_input_from_parsed(&p_gloves_mid_2s, "Standard").exact_base_type,
            None,
            "non-top-tier 2S Gloves should not pin exact_base_type"
        );
    }

    #[test]
    fn live_comp_input_includes_implicits_sanctified_and_phys_dps() {
        let pdb = Poe2Db::default();

        // 1. Gold Amulet with implicit + explicit Rarity -> implicit included in mods + Rarity weight group
        let gold_amu = "Item Class: Amulets\nRarity: Rare\nDoom Collar\nGold Amulet\n--------\nItem Level: 82\n--------\n18% increased Rarity of Items found (implicit)\n--------\n22% increased Rarity of Items found\n+75 to maximum Life\n";
        let p_gold = parse_poe2_item(gold_amu, &pdb).expect("parse Gold Amulet");
        assert!(!p_gold.implicits.is_empty(), "parser must capture implicit");
        let inp_gold = live_comp_input_from_parsed(&p_gold, "Conquerors of Wraeclast");
        assert!(
            inp_gold
                .mods
                .iter()
                .any(|m| m.contains("Rarity of Items found") && m.contains("(implicit)")),
            "live_comp_input_from_parsed must append parsed.implicits: {:?}",
            inp_gold.mods
        );
        let q_gold = crate::live_comps::build_live_comp_search_query(&inp_gold);
        let stats_arr = q_gold.query_body["query"]["stats"].as_array().unwrap();
        assert!(
            stats_arr
                .iter()
                .any(|g| g["type"] == "weight" && g["value"]["min"] == 34),
            "expected weight sum for 18% implicit + 22% explicit rarity (40*0.85=34): {stats_arr:?}"
        );

        // 2. Solar Amulet with implicit +15 Spirit + explicit +45 Spirit -> Spirit weight sum (min 60), NOT impossible explicit>=60
        let solar_amu = "Item Class: Amulets\nRarity: Rare\nSun Pendant\nSolar Amulet\n--------\nItem Level: 82\n--------\n+15 to Spirit (implicit)\n--------\n+45 to Spirit\n+30% to Fire Resistance\n";
        let p_solar = parse_poe2_item(solar_amu, &pdb).expect("parse Solar Amulet");
        let inp_solar = live_comp_input_from_parsed(&p_solar, "Conquerors of Wraeclast");
        assert!(
            inp_solar
                .mods
                .iter()
                .any(|m| m.contains("to Spirit") && m.contains("(implicit)")),
            "Solar Amulet Spirit implicit must be appended: {:?}",
            inp_solar.mods
        );
        let q_solar = crate::live_comps::build_live_comp_search_query(&inp_solar);
        let solar_stats = q_solar.query_body["query"]["stats"].as_array().unwrap();
        assert!(
            solar_stats
                .iter()
                .any(|g| g["type"] == "weight" && g["value"]["min"] == 60),
            "Solar Amulet must emit implicit+explicit Spirit weight sum >=60: {solar_stats:?}"
        );

        // 3. Sanctified Helmet -> is_sanctified=true, corrupted=false, query emits sanctified=true (not corrupted=true)
        let sanc_helm = "Item Class: Helmets\nRarity: Rare\nWoe Crown\nKamasan Tiara\n--------\nEnergy Shield: 350 (augmented)\n--------\nItem Level: 82\n--------\n+80 to maximum Energy Shield\n+35% to Fire Resistance\n--------\nSanctified\n";
        let p_sanc = parse_poe2_item(sanc_helm, &pdb).expect("parse Sanctified Helmet");
        let inp_sanc = live_comp_input_from_parsed(&p_sanc, "Conquerors of Wraeclast");
        assert!(inp_sanc.is_sanctified, "Sanctified item must set is_sanctified");
        assert!(!inp_sanc.corrupted, "Sanctified item must not set corrupted=true");
        let q_sanc = crate::live_comps::build_live_comp_search_query(&inp_sanc);
        let sanc_misc = &q_sanc.query_body["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(sanc_misc["sanctified"]["option"], "true");
        assert!(sanc_misc.get("corrupted").is_none());
    }
}
