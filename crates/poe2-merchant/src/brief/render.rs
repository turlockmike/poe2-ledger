//! Turning a brief into text for the terminal or a chat.

use super::*;

pub(super) fn format_finishing_summary(fc: &poe2_craft_solver::FinishingCost, cpd: f64) -> String {
    let mut parts = Vec::new();
    if fc.missing_quality > 0 {
        let curr = fc.quality_currency.as_deref().unwrap_or("Quality");
        parts.push(format!("+{}% Q ({curr})", fc.missing_quality));
    }
    if fc.missing_sockets > 0 {
        parts.push(format!("+{}S Artificer", fc.missing_sockets));
    }
    if fc.missing_iron_runes > 0 {
        parts.push(format!("+{} Iron Rune", fc.missing_iron_runes));
    }
    if parts.is_empty() {
        "Finished (Q20+Runes)".to_string()
    } else {
        format!("{} = {}", parts.join(" + "), fmt_cost(fc.total_div, cpd))
    }
}

pub(super) fn effective_cpd(cpd: f64) -> f64 {
    if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 }
}

fn fmt_cost(val_d: f64, cpd: f64) -> String {
    let eff_cpd = effective_cpd(cpd);
    if !val_d.is_finite() || val_d <= 1e-6 {
        return "0c".to_string();
    }
    if val_d < 0.85 {
        let c = val_d * eff_cpd;
        if c < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else {
        format!("{val_d:.2}d")
    }
}

fn fmt_opt_cost(opt: Option<f64>, cpd: f64) -> String {
    opt.map_or_else(|| "none".to_string(), |d| fmt_cost(d, cpd))
}

impl CraftBrief {
    /// Render a compact, zero-bloat deterministic context pack (~35–60 lines) for `pcb brief`.
    pub fn to_compact_prompt(&self) -> String {
        let mut out = String::with_capacity(2048);
        let cpd = effective_cpd(self.chaos_per_div);
        let it = &self.item;
        let title = if it.name.is_empty() {
            it.base_type.clone()
        } else {
            format!("{} ({})", it.name, it.base_type)
        };

        let _ = writeln!(
            out,
            "POE2 1.0 CRAFT BRIEF | League: {} | 1d = {:.1}c / {:.0}ex | Hash: {}",
            self.league, cpd, self.ex_per_div, self.item_hash
        );
        let _ = writeln!(
            out,
            "ITEM: {} | {} | Slot: {} | iLvl {} | Q{}% | {}S | P={}/{} S={}/{}",
            title,
            it.rarity,
            it.slot_key,
            it.ilvl,
            it.quality,
            it.sockets,
            it.prefixes,
            it.max_prefixes,
            it.suffixes,
            it.max_suffixes
        );
        let _ = writeln!(
            out,
            "FLAGS: crafted={} (cap {}) | fractured={} | desecrated={} | corrupted={}",
            it.flags.crafted,
            it.flags.crafted_mod_cap,
            it.flags.fractured,
            it.flags.desecrated,
            it.flags.corrupted
        );

        let is_atk_weapon = is_attack_weapon_slot(poe2_craft_solver::slot_key_to_id(&it.slot_key));
        let mut stat_bits = Vec::new();
        if is_atk_weapon {
            if it.total_dps > 0.0 || it.projected_dps_q20_iron > 0 {
                stat_bits.push(format!(
                    "DPS {:.0} (phys {:.0} / ele {:.0}, Q20+Iron proj {})",
                    it.total_dps, it.phys_dps, it.ele_dps, it.projected_dps_q20_iron
                ));
            }
        } else {
            if it.current_es > 0 || it.projected_es_q20_iron > 0 {
                stat_bits.push(format!(
                    "ES {} (Q20+Iron proj {})",
                    it.current_es, it.projected_es_q20_iron
                ));
            }
            if it.current_ev > 0 || it.projected_ev_q20_iron > 0 {
                stat_bits.push(format!(
                    "EV {} (proj {})",
                    it.current_ev, it.projected_ev_q20_iron
                ));
            }
            if it.current_ar > 0 || it.projected_ar_q20_iron > 0 {
                stat_bits.push(format!(
                    "AR {} (proj {})",
                    it.current_ar, it.projected_ar_q20_iron
                ));
            }
            if it.total_dps > 0.0 {
                stat_bits.push(format!(
                    "DPS {:.0} (phys {:.0} / ele {:.0}, Q20+Iron proj {})",
                    it.total_dps, it.phys_dps, it.ele_dps, it.projected_dps_q20_iron
                ));
            }
        }
        stat_bits.push(format!("Finish: {}", it.finishing_summary));
        let _ = writeln!(out, "STATS: {}", stat_bits.join(" | "));

        if !it.implicits.is_empty() {
            let _ = writeln!(out, "IMPLICITS: {}", it.implicits.join(" ; "));
        }
        if !it.runes.is_empty() {
            let _ = writeln!(out, "RUNES: {}", it.runes.join(" ; "));
        }

        let _ = writeln!(out, "MODS:");
        if it.mods.is_empty() {
            let _ = writeln!(out, "  (none)");
        } else {
            for m in &it.mods {
                let _ = writeln!(out, "  - {}", m.compact_label());
            }
        }

        // PoE Overlay II price & per-mod multiplier signal (when cached or fetched)
        if let Some(ref p2p) = self.poe2price {
            out.push_str(&p2p.format_compact_block());
        }

        // Live Trade2 Comps (As-Is + Outcome)
        let _ = writeln!(out, "LIVE TRADE2 COMPS:");
        if let Some(ref c) = self.as_is_comps {
            write_comp_block(&mut out, c, cpd);
        } else if let Some(ref note) = self.comps_note {
            let _ = writeln!(out, "  As-Is: {note}");
        } else {
            let _ = writeln!(out, "  As-Is: none fetched");
        }
        if let Some(ref oc) = self.outcome_comps {
            write_comp_block(&mut out, oc, cpd);
        }

        // Deterministic Legal Moves (family-diverse selection + Catalysing Exaltation collapse)
        let (selected_moves, collapsed_catalyse) = select_prompt_legal_moves(&self.legal_moves);
        let _ = writeln!(out, "LEGAL MOVES ({} total):", self.legal_moves.len());
        for mv in &selected_moves {
            let omen_part = if mv.omen.is_empty() || mv.omen.starts_with("NONE") {
                String::new()
            } else {
                format!(" [Omen: {}]", mv.omen)
            };
            let _ = writeln!(
                out,
                "  - {} | Cost {}{} -> {}",
                mv.compact_label(),
                fmt_cost(mv.step_cost_d, cpd),
                omen_part,
                mv.outcome_summary
            );
        }
        let omitted = self.legal_moves.len().saturating_sub(selected_moves.len());
        if omitted > 0 {
            if collapsed_catalyse > 0 {
                let _ = writeln!(
                    out,
                    "  (+{omitted} more legal moves omitted, incl. {collapsed_catalyse} Catalysing Exaltation variants)"
                );
            } else {
                let _ = writeln!(out, "  (+{omitted} more legal moves omitted)");
            }
        }

        if !self.illegal_reasons.is_empty() {
            let _ = writeln!(out, "BLOCKED / ILLEGAL (NEVER RECOMMEND):");
            for r in &self.illegal_reasons {
                let _ = writeln!(out, "  - {}: {}", r.category, r.reason);
            }
        }

        // In-Context Memory
        if !self.recent_sales.is_empty() {
            let _ = writeln!(out, "RECENT SLOT SALES (trades.jsonl):");
            for s in &self.recent_sales {
                let date = s.ts_utc.get(..10).unwrap_or(&s.ts_utc);
                let _ = writeln!(out, "  - {date}: {} sold {}", s.item_name, s.price_label);
            }
        }
        if !self.slot_lessons.is_empty() {
            let _ = writeln!(out, "ACTIVE SLOT LESSONS (craft_lessons.json):");
            for l in &self.slot_lessons {
                let _ = writeln!(out, "  - [{}] {}", l.slot, l.lesson);
            }
        }
        if !self.playbook_hits.is_empty() {
            let _ = writeln!(out, "PLAYBOOK ({}):", self.item.slot_key);
            for p in &self.playbook_hits {
                let extra = if !p.note.is_empty() {
                    &p.note
                } else {
                    &p.exit_summary
                };
                let _ = writeln!(out, "  - [{}] {}: {}", p.verdict, p.title, extra);
            }
        }

        out
    }
}

pub(super) fn move_action_family(kind: &str) -> &'static str {
    match kind {
        "STOP" => "STOP",
        "WHITTLE" | "WHITTLE_P" | "WHITTLE_G" | "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
            "WHITTLE"
        }
        "CHAOS_1C" | "CHAOS_LOOP" | "ERASURE_P" | "ERASURE_S" => "CHAOS",
        "ANNUL" | "ANNUL_P" | "ANNUL_S" => "ANNUL",
        "VOID_FLUX" | "BLAZING_FLUX" | "CHILLING_FLUX" | "CRACKLING_FLUX" => "FLUX",
        "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" | "GNAWED_RIB_P"
        | "GNAWED_RIB_S" | "LORD_DESEC" | "UNVEIL_NO_ECHO" | "UNVEIL_ECHO" | "OMEN_LIGHT" => {
            "DESEC"
        }
        "EXALT_P" | "EXALT_S" | "EXALT_P2" | "EXALT_S2" | "CATALYSE_P" | "CATALYSE_S" => "EXALT",
        "HIDE_1" | "HIDE_35" | "HIDE_50" | "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50"
        | "HIDE_2X_P" | "HIDE_2X_S" | "ELDRA" | "UPGRADE_FM" | "UNVEIL_FM" => "FORGEMARK",
        "FRACTURE" => "FRACTURE",
        "ESSENCE_RARE"
        | "ESSENCE_RARE_CROSS_P"
        | "ESSENCE_RARE_CROSS_S"
        | "G_ESSENCE"
        | "HORROR"
        | "PE_BATTLE"
        | "PE_SORCERY"
        | "SOV_ALLOY" => "ESSENCE",
        "SOCKET_ASTRID" => "SOCKET",
        "TRANSMUTE" | "AUGMENT" | "REGAL" | "ALCHEMY" => "UPGRADE",
        _ => "OTHER",
    }
}

/// Select up to [`MAX_PROMPT_LEGAL_MOVES`] legal moves while:
/// 1. Collapsing repeated `Omen of Catalysing Exaltation` (`CATALYSE_P`/`CATALYSE_S`) variants
///    to at most 1 per side so they never flood the prompt.
/// 2. Guaranteeing representation from every distinct PoE2 1.0 action family present
///    (`STOP`, `WHITTLE` incl. `WHITTLE_ERASURE_P/S`, `CHAOS` incl. Greater/Perfect Chaos,
///    `FLUX`, `DESEC` incl. `LORD_DESEC`, `ANNUL`, `EXALT`, `FORGEMARK`, `FRACTURE`, `ESSENCE`,
///    `UPGRADE`) before filling remaining slots by ascending step cost.
pub(super) fn select_prompt_legal_moves(moves: &[BriefLegalMove]) -> (Vec<&BriefLegalMove>, usize) {
    let mut filtered: Vec<&BriefLegalMove> = Vec::with_capacity(moves.len());
    let mut seen_cat_p = false;
    let mut seen_cat_s = false;
    let mut collapsed_catalyse = 0usize;

    for mv in moves {
        if mv.kind == "CATALYSE_P" {
            if seen_cat_p {
                collapsed_catalyse += 1;
                continue;
            }
            seen_cat_p = true;
        } else if mv.kind == "CATALYSE_S" {
            if seen_cat_s {
                collapsed_catalyse += 1;
                continue;
            }
            seen_cat_s = true;
        }
        filtered.push(mv);
    }

    if filtered.len() <= MAX_PROMPT_LEGAL_MOVES {
        return (filtered, collapsed_catalyse);
    }

    let mut picked_idx: Vec<usize> = Vec::with_capacity(MAX_PROMPT_LEGAL_MOVES);
    let mut picked_flags = vec![false; filtered.len()];
    let mut pick_first = |pred: &dyn Fn(&BriefLegalMove) -> bool| -> bool {
        if picked_idx.len() >= MAX_PROMPT_LEGAL_MOVES {
            return false;
        }
        if let Some((idx, _)) = filtered
            .iter()
            .enumerate()
            .find(|&(i, m)| !picked_flags[i] && pred(m))
        {
            picked_flags[idx] = true;
            picked_idx.push(idx);
            true
        } else {
            false
        }
    };

    // Pass 1: reserve core 1.0 action families (incl. WHITTLE_P/G/ERASURE_P/S, Greater/Perfect
    // Chaos, Void Flux, Abyssal Lord Desecration, Annul) BEFORE multiple Essences fill the 14 slots!
    pick_first(&|m| m.kind == "STOP");
    for kind in [
        "WHITTLE_P",
        "WHITTLE_G",
        "WHITTLE_ERASURE_P",
        "WHITTLE_ERASURE_S",
    ] {
        pick_first(&|m| m.kind == kind);
    }
    pick_first(&|m| m.kind == "CHAOS_1C" && m.name.to_ascii_lowercase().contains("greater"));
    pick_first(&|m| m.kind == "CHAOS_1C" && m.name.to_ascii_lowercase().contains("perfect"));
    pick_first(&|m| move_action_family(&m.kind) == "CHAOS");
    if !pick_first(&|m| m.kind == "VOID_FLUX") {
        pick_first(&|m| move_action_family(&m.kind) == "FLUX");
    }
    pick_first(&|m| m.kind == "LORD_DESEC");
    for fam in [
        "DESEC", "ANNUL", "EXALT", "FORGEMARK", "FRACTURE", "ESSENCE", "SOCKET", "UPGRADE",
    ] {
        pick_first(&|m| move_action_family(&m.kind) == fam);
    }

    // Pass 2a: fill non-Essence moves first (and at most 3 total ESSENCE_RARE* moves) so high-leverage
    // non-Essence moves (Annul, Erasure, Forgemark, Desecrate) aren't crowded out by 4+ Essences.
    let mut essence_picked = picked_idx
        .iter()
        .filter(|&&i| {
            matches!(
                filtered[i].kind.as_str(),
                "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
            )
        })
        .count();
    for (idx, mv) in filtered.iter().enumerate() {
        if picked_idx.len() >= MAX_PROMPT_LEGAL_MOVES {
            break;
        }
        if picked_flags[idx] {
            continue;
        }
        if matches!(
            mv.kind.as_str(),
            "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
        ) {
            if essence_picked >= 3 {
                continue;
            }
            essence_picked += 1;
        }
        picked_flags[idx] = true;
        picked_idx.push(idx);
    }

    // Pass 2b: if slots remain, fill any remaining moves in ascending cost order
    for (idx, _) in filtered.iter().enumerate() {
        if picked_idx.len() >= MAX_PROMPT_LEGAL_MOVES {
            break;
        }
        if !picked_flags[idx] {
            picked_flags[idx] = true;
            picked_idx.push(idx);
        }
    }

    // Preserve deterministic display order (STOP first, then ascending cost)
    picked_idx.sort_unstable();
    let out = picked_idx.into_iter().map(|i| filtered[i]).collect();
    (out, collapsed_catalyse)
}

fn write_comp_block(out: &mut String, c: &BriefCompSummary, cpd: f64) {
    let head = match &c.move_tested {
        Some(mv) => format!("{} ({mv})", c.label),
        None => c.label.clone(),
    };
    let floor_s = fmt_opt_cost(c.floor_div, cpd);
    let med_s = fmt_opt_cost(c.median_div, cpd);
    let cache_tag = if c.stale {
        "stale-cached"
    } else if c.from_cache {
        "cached"
    } else {
        "live"
    };
    let filters = if c.query_summary.is_empty() {
        "base".to_string()
    } else {
        c.query_summary.join(", ")
    };
    let _ = writeln!(
        out,
        "  {head}: n={} ({} fetched, {cache_tag}) | Floor {floor_s} | Med {med_s} | Filters: {filters}",
        c.total_matches, c.comp_count
    );
    for (idx, l) in c.listings.iter().take(MAX_PROMPT_COMP_LISTINGS).enumerate() {
        let _ = write!(out, "    #{}: {}", idx + 1, l.price_label);
        if !l.age_label.is_empty() {
            let _ = write!(out, " ({})", l.age_label);
        }
        let _ = writeln!(out, " | {} | {}", l.base_type, l.key_stats);
    }
    if !c.trade_url.is_empty() {
        let _ = writeln!(out, "    URL: {}", c.trade_url);
    }
}
