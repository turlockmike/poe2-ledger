//! Passive Well of Souls Unveil Advisor (`poe2-craft-solver::unveil`).
//!
//! Pure, headless, zero-UI/zero-OS evaluator that takes a PoE2 item text (stripping any
//! `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` placeholder) plus 2–3 candidate
//! unveiled mod blocks, evaluates each resulting item through `eval_gbdt` + `eval_terminal_net`
//! in `<1ms`, and returns a ranked `UnveilReport` (`#1 TAKE`, `#2`, `#3`) with integer listable
//! buyout prices and delta vs #2.
//!
//! Also includes a pure OCR parser [`parse_well_of_souls_ocr`] that extracts the 3 unveil mod
//! choice blocks from WinRT OCR lines captured while `"THE WELL OF SOULS"` is on screen.

use crate::gbdt::GbdtBank;
use crate::parser::{parse_poe2_item, state_from_parsed};
use crate::poe2db::Poe2Db;
use crate::solver::{SolverPrices, eval_terminal_net};
use crate::state::{is_attack_weapon_slot, projected_es};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// One ranked Well of Souls unveil choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnveilChoiceRank {
    /// Original 0-based index in the input `choices` slice.
    pub index: usize,
    /// 1-based rank (`1` = `#1 TAKE`).
    pub rank: usize,
    /// `true` iff `rank == 1`.
    pub is_best: bool,
    /// Candidate unveiled mod line(s) (normalized `\n` joined).
    pub mod_text: String,
    /// Net median expected value in Divines (`q50` after finishing cost).
    pub ev_div: f64,
    /// Conservative floor value in Divines (`q30` after finishing cost).
    pub floor_q30_div: f64,
    /// Raw GBDT median value in Divines (`q50` before finishing cost).
    pub median_q50_div: f64,
    /// Strictly integer listable Trade2 buyout (e.g. `"3d"`, `"14c"`).
    pub list_price: String,
    /// For `#1`: positive edge over `#2` (`ev_div - second.ev_div`).
    /// For `#2`/`#3`: negative loss vs `#1` (`ev_div - best.ev_div`).
    pub delta_vs_second_div: f64,
    /// Projected Q20 Energy Shield (0 for attack weapons).
    pub projected_es: i32,
    /// Total weapon DPS (0.0 for non-weapons).
    pub total_dps: f64,
}

/// Complete Well of Souls unveil ranking report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnveilReport {
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub ilvl: u8,
    pub chaos_per_div: f64,
    /// Ranked choices sorted best-first (`choices[0]` is `#1 TAKE`).
    pub choices: Vec<UnveilChoiceRank>,
    pub elapsed_ms: f64,
}

/// Format a Divine value into a strictly integer Trade2-listable buyout string (`"3d"`, `"14c"`).
pub fn format_listable_price_div(val_d: f64, chaos_per_div: f64) -> String {
    if !val_d.is_finite() || val_d <= 0.0 {
        return "1c".to_string();
    }
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        22.5
    };
    if val_d >= 0.90 {
        let d = val_d.round().max(1.0) as u64;
        format!("{d}d")
    } else {
        let c = (val_d * cpd).round().max(1.0) as u64;
        format!("{c}c")
    }
}

/// Returns `true` if a line is an unrevealed veiled / desecrated placeholder that should be
/// stripped before appending a candidate unveiled mod.
fn is_veiled_placeholder_line(line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    if matches!(
        low.as_str(),
        "desecrated prefix"
            | "desecrated suffix"
            | "desecrated modifier"
            | "veiled prefix"
            | "veiled suffix"
            | "veiled modifier"
            | "unrevealed desecrated prefix"
            | "unrevealed desecrated suffix"
    ) {
        return true;
    }
    if (low.starts_with("desecrated ") || low.starts_with("veiled "))
        && (low.contains("prefix") || low.contains("suffix") || low.contains("modifier"))
        && !low.chars().any(|c| c.is_ascii_digit())
    {
        return true;
    }
    if low.contains("unrevealed") && (low.contains("desecrated") || low.contains("veiled")) {
        return true;
    }
    false
}

/// Strip any unrevealed `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` placeholder
/// lines (and any immediately preceding `{ Desecrated ... }` advanced mod header) from `item_text`.
pub fn strip_veiled_placeholder(item_text: &str) -> String {
    let raw_lines: Vec<&str> = item_text.lines().collect();
    let mut skip = vec![false; raw_lines.len()];
    for (i, ln) in raw_lines.iter().enumerate() {
        if is_veiled_placeholder_line(ln) {
            skip[i] = true;
            if i > 0 {
                let prev = raw_lines[i - 1].trim();
                let prev_low = prev.to_ascii_lowercase();
                if prev.starts_with('{')
                    && prev.ends_with('}')
                    && (prev_low.contains("desecrated") || prev_low.contains("veiled"))
                {
                    skip[i - 1] = true;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(raw_lines.len());
    for (i, ln) in raw_lines.into_iter().enumerate() {
        if !skip[i] {
            out.push(ln);
        }
    }
    out.join("\n")
}

/// Append a candidate unveiled mod block into the explicit-mod section of a stripped PoE2 item
/// (just before any trailing `Corrupted` / `Note:` / `Mirrored` footer section).
fn append_unveil_choice(stripped_item: &str, choice: &str) -> String {
    let choice_lines: Vec<&str> = choice
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if choice_lines.is_empty() {
        return stripped_item.to_string();
    }

    let sections: Vec<&str> = stripped_item.split("\n--------\n").collect();
    if sections.len() <= 1 {
        let mut s = stripped_item.trim_end().to_string();
        for cl in choice_lines {
            s.push('\n');
            s.push_str(cl);
        }
        return s;
    }

    // Find the last section that is NOT a trailing footer (`Note:`, `Corrupted`, `Mirrored`,
    // `Split`, `Unmodifiable`, `Price:`).
    let mut target_idx = sections.len() - 1;
    while target_idx > 0 {
        let first_line = sections[target_idx]
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_footer = first_line.starts_with("note:")
            || first_line == "corrupted"
            || first_line == "mirrored"
            || first_line == "split"
            || first_line == "unmodifiable"
            || first_line.starts_with("price:");
        if is_footer {
            target_idx -= 1;
        } else {
            break;
        }
    }

    let mut rebuilt: Vec<String> = sections.into_iter().map(str::to_string).collect();
    for cl in choice_lines {
        if !rebuilt[target_idx].ends_with('\n') && !rebuilt[target_idx].is_empty() {
            rebuilt[target_idx].push('\n');
        }
        rebuilt[target_idx].push_str(cl);
    }
    rebuilt.join("\n--------\n")
}

/// Evaluate and rank candidate Well of Souls unveil choices against `base_item_text`.
///
/// Strips any `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` placeholder from
/// `base_item_text`, appends each candidate choice, evaluates via `eval_terminal_net` + GBDT
/// (or deterministic heuristic score if no GBDT bank is loaded), and returns choices ranked
/// best-first (`#1 TAKE`).
pub fn rank_unveil_choices(
    base_item_text: &str,
    choices: &[String],
    gbdt: Option<&GbdtBank>,
    poe2db: &Poe2Db,
    prices: &SolverPrices,
) -> Result<UnveilReport, String> {
    rank_unveil_choices_with_valuator(base_item_text, choices, gbdt, None, poe2db, prices)
}

/// Evaluate and rank candidate Well of Souls unveil choices against `base_item_text` using
/// a custom pluggable [`crate::LeafValuator`] (e.g. a warm Live Trade2 Slot Surface) when
/// available, falling back to the offline GBDT bank.
pub fn rank_unveil_choices_with_valuator(
    base_item_text: &str,
    choices: &[String],
    gbdt: Option<&GbdtBank>,
    valuator: Option<&dyn crate::LeafValuator>,
    poe2db: &Poe2Db,
    prices: &SolverPrices,
) -> Result<UnveilReport, String> {
    let t0 = Instant::now();
    if choices.is_empty() {
        return Err("At least one unveil choice is required".to_string());
    }

    let stripped = strip_veiled_placeholder(base_item_text);
    let base_parsed = parse_poe2_item(&stripped, poe2db)?;
    let cpd = if prices.cpd.is_finite() && prices.cpd > 0.0 {
        prices.cpd
    } else {
        22.5
    };

    let mut ranked: Vec<UnveilChoiceRank> = Vec::with_capacity(choices.len());
    for (idx, raw_choice) in choices.iter().enumerate() {
        let clean_choice = raw_choice
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let candidate_text = append_unveil_choice(&stripped, &clean_choice);
        let parsed = parse_poe2_item(&candidate_text, poe2db)?;
        let (st, meta) = state_from_parsed(&parsed);

        let (q30_net, q50_net, raw_q50, has_model) = if let Some(val) = valuator {
            let (q30, q50) = crate::eval_terminal_net_with_valuator(&st, &meta, val, prices);
            let (_, rq50) = val.eval_state(&st, &meta);
            (q30, q50, rq50, true)
        } else {
            let (q30, q50) = eval_terminal_net(&st, &meta, gbdt, prices);
            let (_, rq50) = crate::state::eval_gbdt(&st, &meta, gbdt);
            (q30, q50, rq50, gbdt.is_some())
        };
        let proj_es = if is_attack_weapon_slot(meta.slot_id) {
            0
        } else {
            projected_es(&st, &meta, false)
        };

        // When no live surface or GBDT bank is loaded, provide a deterministic heuristic
        // tie-breaker so ranking remains sensible. Otherwise use exact model `q50_net`.
        let ev_div = if has_model {
            q50_net
        } else {
            heuristic_unveil_fallback_div(&clean_choice, proj_es, parsed.total_dps)
        };

        let list_price = format_listable_price_div(ev_div, cpd);
        ranked.push(UnveilChoiceRank {
            index: idx,
            rank: 0,
            is_best: false,
            mod_text: clean_choice,
            ev_div: (ev_div * 100.0).round() * 0.01,
            floor_q30_div: (q30_net * 100.0).round() * 0.01,
            median_q50_div: (raw_q50 * 100.0).round() * 0.01,
            list_price,
            delta_vs_second_div: 0.0,
            projected_es: proj_es,
            total_dps: parsed.total_dps,
        });
    }

    ranked.sort_by(|a, b| {
        b.ev_div
            .total_cmp(&a.ev_div)
            .then_with(|| b.floor_q30_div.total_cmp(&a.floor_q30_div))
            .then_with(|| b.projected_es.cmp(&a.projected_es))
            .then_with(|| a.index.cmp(&b.index))
    });

    let best_ev = ranked.first().map(|c| c.ev_div).unwrap_or(0.0);
    let second_ev = ranked.get(1).map(|c| c.ev_div).unwrap_or(best_ev);

    for (pos, c) in ranked.iter_mut().enumerate() {
        c.rank = pos + 1;
        c.is_best = pos == 0;
        let delta = if pos == 0 {
            best_ev - second_ev
        } else {
            c.ev_div - best_ev
        };
        c.delta_vs_second_div = (delta * 100.0).round() * 0.01;
    }

    Ok(UnveilReport {
        item_name: base_parsed.name,
        base_type: base_parsed.base_type,
        slot_key: base_parsed.slot_key,
        ilvl: base_parsed.ilvl,
        chaos_per_div: (cpd * 100.0).round() * 0.01,
        choices: ranked,
        elapsed_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01,
    })
}

/// Deterministic fallback scorer used only when no `eval_trees_1_0.bin` GBDT bank is loaded.
fn heuristic_unveil_fallback_div(mod_text: &str, proj_es: i32, total_dps: f64) -> f64 {
    let low = mod_text.to_ascii_lowercase();
    let mut score = (proj_es as f64) * 0.001 + total_dps * 0.0005;
    if low.contains("to level of all minion skills")
        || low.contains("to level of all spell skills")
        || low.contains("to level of all projectile skills")
        || low.contains("to level of all melee skills")
        || low.contains("to level of all lightning spell")
        || low.contains("to level of all fire spell")
        || low.contains("to level of all cold spell")
        || low.contains("to level of all chaos spell")
    {
        score += 2.50;
    } else if low.contains("to spirit") {
        score += 1.20;
    } else if low.contains("increased movement speed") {
        score += 1.00;
    } else if low.contains("increased energy shield") && low.contains("maximum mana") {
        score += 0.35;
    } else if low.contains("increased energy shield") {
        score += 0.20;
    } else if low.contains("critical") || low.contains("cast speed") || low.contains("attack speed")
    {
        score += 0.45;
    }
    (score * 100.0).round() * 0.01
}

/// Parse 2–3 Well of Souls unveil mod choice blocks from WinRT OCR lines.
///
/// Returns `None` if the OCR lines do not appear to come from the Well of Souls unveil UI
/// or if fewer than 2 mod-like choices can be extracted.
pub fn parse_well_of_souls_ocr(lines: &[String]) -> Option<Vec<String>> {
    let has_header = lines.iter().any(|l| {
        let up = l.to_ascii_uppercase();
        up.contains("WELL OF SOULS")
            || (up.contains("UNVEIL") && lines.iter().any(|x| x.to_ascii_uppercase().contains("DESECRAT")))
    });
    if !has_header {
        return None;
    }

    // Collect mod-like lines appearing after the Well of Souls header and before UI footer buttons.
    let mut mod_lines: Vec<String> = Vec::new();
    let mut past_header = false;
    for raw in lines {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let up = t.to_ascii_uppercase();
        if up.contains("WELL OF SOULS") {
            past_header = true;
            continue;
        }
        if !past_header {
            continue;
        }
        // Stop or skip UI button / chrome lines
        if matches!(
            up.as_str(),
            "UNVEIL"
                | "REVEAL"
                | "CLOSE"
                | "CANCEL"
                | "CONFIRM"
                | "SELECT A MODIFIER"
                | "CHOOSE A MODIFIER"
        ) || up.starts_with("SELECT ")
            || up.starts_with("CHOOSE ")
            || up.contains("CLICK TO")
        {
            continue;
        }
        // Keep lines that look like PoE2 mod text (contain a digit, '%', '+', or known stat keywords)
        if looks_like_poe2_mod_line(t) {
            mod_lines.push(t.to_string());
        }
    }

    if mod_lines.len() < 2 {
        return None;
    }

    // If we have 2 or 3 lines, each line is a distinct choice.
    if mod_lines.len() <= 3 {
        return Some(mod_lines);
    }

    // If we have >3 lines (e.g. 4–6 lines because 1+ choices are 2-line hybrid mods such as
    // "37% increased Energy Shield" + "+32 to maximum Mana"), merge hybrid companion lines
    // into their preceding choice until we have 3 choices.
    let mut grouped: Vec<String> = Vec::new();
    for line in mod_lines {
        if let Some(prev) = grouped.last_mut()
            && is_hybrid_companion_line(prev, &line)
        {
            prev.push('\n');
            prev.push_str(&line);
            continue;
        }
        grouped.push(line);
    }

    // Truncate to at most 3 choices if stray lines slipped through
    if grouped.len() > 3 {
        grouped.truncate(3);
    }
    if grouped.len() >= 2 {
        Some(grouped)
    } else {
        None
    }
}

fn looks_like_poe2_mod_line(line: &str) -> bool {
    if line.len() < 5 {
        return false;
    }
    let has_num = line.chars().any(|c| c.is_ascii_digit());
    let low = line.to_ascii_lowercase();
    let has_stat_kw = low.contains("increased")
        || low.contains("reduced")
        || low.contains("maximum")
        || low.contains("minimum")
        || low.contains("level of")
        || low.contains("resistance")
        || low.contains("damage")
        || low.contains("speed")
        || low.contains("critical")
        || low.contains("spirit")
        || low.contains("energy shield")
        || low.contains("armour")
        || low.contains("evasion")
        || low.contains("life")
        || low.contains("mana")
        || low.contains("skills")
        || low.contains("adds ")
        || low.contains("gain ");
    has_num && has_stat_kw
}

/// Returns `true` when `next` is a known PoE2 hybrid mod second line paired with `prev`
/// (e.g., `% increased Energy Shield` + `+N to maximum Mana`, or `% increased Physical Damage` + `+N to Accuracy Rating`).
fn is_hybrid_companion_line(prev: &str, next: &str) -> bool {
    if prev.contains('\n') {
        return false;
    }
    let p = prev.to_ascii_lowercase();
    let n = next.to_ascii_lowercase();
    let es_mana = p.contains("increased energy shield") && n.contains("to maximum mana");
    let def_life = (p.contains("increased energy shield")
        || p.contains("increased armour")
        || p.contains("increased evasion"))
        && (n.contains("to maximum life") || n.contains("stun threshold"));
    let phys_acc = p.contains("increased physical damage") && n.contains("to accuracy rating");
    let spell_mana = p.contains("increased spell damage") && n.contains("to maximum mana");
    let light_mana = p.contains("increased") && n.contains("mana regeneration");
    es_mana || def_life || phys_acc || spell_mana || light_mana
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const MAELSTROM_PITH_FOCUS: &str = "\
Item Class: Foci
Rarity: Rare
Maelström Pith
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 365 (augmented)
--------
Requirements:
Level: 72
Int: 122
--------
Sockets: S
--------
Item Level: 81
--------
+44 to maximum Energy Shield
85% increased Energy Shield
+29% to Cold Resistance
+31% to Lightning Resistance
+26% to Fire Resistance
Desecrated Prefix
";

    #[test]
    fn strip_veiled_placeholder_removes_desecrated_prefix_line() {
        let stripped = strip_veiled_placeholder(MAELSTROM_PITH_FOCUS);
        assert!(!stripped.contains("Desecrated Prefix"));
        assert!(stripped.contains("+44 to maximum Energy Shield"));
        assert!(stripped.contains("85% increased Energy Shield"));
    }

    #[test]
    fn maelstrom_pith_ranks_plus_one_minion_skills_number_one() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let poe2db_path = root.join("data").join("poe2db_1_0.json");
        let gbdt_path = root.join("data").join("eval_trees_1_0.bin");

        let poe2db = if poe2db_path.is_file() {
            Poe2Db::load_from_file(&poe2db_path).expect("poe2db_1_0.json should load")
        } else {
            Poe2Db::empty()
        };
        let gbdt = if gbdt_path.is_file() {
            GbdtBank::load_from_file(&gbdt_path).ok()
        } else {
            None
        };
        let prices = SolverPrices::from_currency_rates(20.0, 280.0);

        let choices = vec![
            "37% increased Energy Shield\n+32 to maximum Mana".to_string(),
            "+1 to Level of all Minion Skills".to_string(),
            "19% increased Energy Shield".to_string(),
        ];

        let report = rank_unveil_choices(
            MAELSTROM_PITH_FOCUS,
            &choices,
            gbdt.as_ref(),
            &poe2db,
            &prices,
        )
        .expect("rank_unveil_choices should succeed");

        assert_eq!(report.choices.len(), 3);
        assert_eq!(report.item_name, "Maelström Pith");
        assert_eq!(report.base_type, "Tasalian Focus");
        assert!(report.choices[0].is_best);
        assert_eq!(report.choices[0].rank, 1);
        assert!(
            report.choices[0]
                .mod_text
                .contains("+1 to Level of all Minion Skills"),
            "expected +1 to Level of all Minion Skills to rank #1, got: {:?}",
            report.choices
        );
        assert!(
            report.choices[0].delta_vs_second_div > 0.0,
            "expected positive delta over #2, got {}",
            report.choices[0].delta_vs_second_div
        );
        assert!(
            report.choices[1].delta_vs_second_div < 0.0,
            "expected negative delta for #2, got {}",
            report.choices[1].delta_vs_second_div
        );
    }

    #[test]
    fn parse_well_of_souls_ocr_extracts_three_choices_including_hybrid() {
        let ocr_lines = vec![
            "THE WELL OF SOULS".to_string(),
            "Select a modifier".to_string(),
            "37% increased Energy Shield".to_string(),
            "+32 to maximum Mana".to_string(),
            "+1 to Level of all Minion Skills".to_string(),
            "19% increased Energy Shield".to_string(),
            "UNVEIL".to_string(),
        ];
        let parsed = parse_well_of_souls_ocr(&ocr_lines).expect("should detect Well of Souls");
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed[0],
            "37% increased Energy Shield\n+32 to maximum Mana"
        );
        assert_eq!(parsed[1], "+1 to Level of all Minion Skills");
        assert_eq!(parsed[2], "19% increased Energy Shield");
    }

    #[test]
    fn parse_well_of_souls_ocr_ignores_non_altar_screens() {
        let non_altar = vec![
            "Currency Stash".to_string(),
            "37% increased Energy Shield".to_string(),
            "+1 to Level of all Minion Skills".to_string(),
        ];
        assert!(parse_well_of_souls_ocr(&non_altar).is_none());
    }
}
