//! Visual crafting plan builder, target-mod highlighter, concise action labels, and item warnings.

use super::*;

// ---------------------------------------------------------------------------
// Visual Plan & Warnings Builder (exact parity with craft_search.py)
// ---------------------------------------------------------------------------

pub fn short_mod_text(text: &str) -> String {
    let cleaned = strip_poe2_markup_cow(text);
    let mut s = strip_paren_ranges(&cleaned);
    // Strip "— Unscalable Value" case-insensitively
    if let Some(pos) = s.to_ascii_lowercase().find("unscalable value") {
        let mut start = pos;
        let bytes = s.as_bytes();
        while start > 0 && (bytes[start - 1].is_ascii_whitespace() || bytes[start - 1] == b'-') {
            start -= 1;
        }
        // Also strip preceding em-dash if present
        let prefix = s[..start].trim_end_matches(['—', '–', '-', ' ']);
        s = prefix.to_string();
    }
    let replacements = [
        ("increased Energy Shield Recharge Rate", "ES Recharge"),
        ("to maximum Energy Shield", "Max ES"),
        ("increased Energy Shield", "ES"),
        ("increased Cast Speed", "Cast Speed"),
        ("increased Attack Speed", "Attack Speed"),
        ("to Level of all Minion Skills", "Minion Skills"),
        ("to Level of all Spell Skills", "Spell Skills"),
        ("to Level of all Projectile Skills", "Proj Skills"),
        ("to Level of all Melee Skills", "Melee Skills"),
        ("to Level of all Attack Skills", "Attack Skills"),
        ("increased Armour", "Armour"),
        ("increased Evasion Rating", "Evasion"),
        ("increased Movement Speed", "Move Speed"),
        ("to maximum Life", "Max Life"),
        ("to maximum Mana", "Max Mana"),
        ("Life Regeneration per second", "Life Regen/s"),
        ("to Fire Resistance", "Fire Res"),
        ("to Cold Resistance", "Cold Res"),
        ("to Lightning Resistance", "Light Res"),
        ("to Chaos Resistance", "Chaos Res"),
        ("to all Elemental Resistances", "All Ele Res"),
        ("to Intelligence", "Int"),
        ("to Strength", "Str"),
        ("to Dexterity", "Dex"),
        (
            "increased effect of Socketed Augment Items",
            "Socket Effect (Horror)",
        ),
        ("increased Rarity of Items found", "Rarity"),
        ("to Stun Threshold", "Stun Thresh"),
    ];
    for (from, to) in replacements {
        s = s.replace(from, to);
    }
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() > 46 {
        let trunc: String = chars[..46].iter().collect();
        format!("{trunc}…")
    } else {
        collapsed
    }
}

fn pick_by_keyword<T: Copy>(low: &str, rules: &[(&str, T)], default: T) -> T {
    rules
        .iter()
        .find(|&&(kw, _)| low.contains(kw))
        .map_or(default, |&(_, val)| val)
}

/// Extract the full PoE2 Catalyst name (e.g. `"Flesh Catalyst"`, `"Chayula's Catalyst"`)
/// from a solver `CATALYSE_P`/`CATALYSE_S` action label.
pub fn extract_catalyst_name_from_action(raw_label: &str) -> Option<&str> {
    for marker in ["20x ", "20× ", "20X "] {
        if let Some((_, rest)) = raw_label.split_once(marker) {
            let head = rest
                .split(" + ")
                .next()
                .unwrap_or(rest)
                .split("->")
                .next()
                .unwrap_or(rest)
                .trim();
            if !head.is_empty() && head.to_ascii_lowercase().contains("catalyst") {
                return Some(head);
            }
        }
    }
    if let Some((_, after)) = raw_label.split_once('(')
        && let Some((inside, _)) = after.split_once(')')
    {
        let trimmed = inside.trim();
        if trimmed.to_ascii_lowercase().contains("catalyst") {
            return Some(trimmed);
        }
    }
    None
}

pub fn short_action_name(kind: &str, raw_label: &str) -> (String, String) {
    let k = kind.to_ascii_uppercase();
    let low = raw_label.to_ascii_lowercase();
    let is_perfect = low.contains("perfect");
    match k.as_str() {
        "STOP" => {
            if low.starts_with("stop & catalyse:") {
                ("Catalyse & List".into(), "CATALYSE".into())
            } else {
                ("Sell As-Is".into(), "DONE".into())
            }
        }
        "PE_BATTLE" => ("Perfect Essence of Battle".into(), "+2/+3 ATTACK".into()),
        "PE_SORCERY" => ("Perfect Essence of Sorcery".into(), "+2/+3 SPELL".into()),
        "SOV_ALLOY" => ("Sovereign Alloy".into(), "ALLOY".into()),
        "VOID_FLUX" => ("Void Flux".into(), "→ CHAOS RES".into()),
        "BLAZING_FLUX" => ("Blazing Flux".into(), "→ FIRE RES".into()),
        "CHILLING_FLUX" => ("Chilling Flux".into(), "→ COLD RES".into()),
        "CRACKLING_FLUX" => ("Crackling Flux".into(), "→ LIGHT RES".into()),
        "ANNUL_P" => ("Sinistral Annul".into(), "PREFIX".into()),
        "ANNUL_S" => ("Dextral Annul".into(), "SUFFIX".into()),
        "OMEN_LIGHT" => ("Omen of Light + Annul".into(), "SAFE STRIP".into()),
        "ANNUL" => ("Orb of Annulment".into(), "RANDOM".into()),
        "FRACTURE" => ("Fracturing Orb".into(), "1/4 LOCK".into()),
        "CHAOS_LOOP" => ("Chaos Spam (35% MS)".into(), "LOOP".into()),
        "ALCHEMY" => ("Orb of Alchemy".into(), "TO RARE".into()),
        "ELDRA" => {
            let (nm, badge) = pick_by_keyword(
                &low,
                &[
                    ("bloodstone of sevira", ("Bloodstone of Sevira", "0% BRICK")),
                    ("rithva", ("Bloodvial of Rithva", "0% BRICK")),
                    ("sevira", ("Bloodvial of Sevira", "0% BRICK")),
                    ("komaki", ("Bloodvial of Komaki", "0% BRICK")),
                ],
                ("Bloodvial of Eldra", "0% BRICK"),
            );
            (nm.into(), badge.into())
        }
        "HIDE_1" | "HIDE_S_1" => (
            pick_by_keyword(
                &low,
                &[
                    ("vermilion", "Vermilion Gold"),
                    ("crimson", "Crimson Iron"),
                    ("bloodstone", "Raw Bloodstone"),
                ],
                "Scarlet Hide",
            )
            .into(),
            "VEIL i1".into(),
        ),
        "HIDE_35" | "HIDE_S_35" => (
            pick_by_keyword(
                &low,
                &[
                    ("auric", "Auric Gold"),
                    ("sanguine", "Sanguine Iron"),
                    ("bloodstone", "Raw Bloodstone"),
                ],
                "Incurable Hide",
            )
            .into(),
            "VEIL".into(),
        ),
        "HIDE_50" | "HIDE_S_50" => (
            pick_by_keyword(
                &low,
                &[("eternal", "Eternal Gold"), ("sovereign", "Sovereign Iron")],
                "Undying Hide",
            )
            .into(),
            "VEIL i50".into(),
        ),
        "HIDE_2X_P" | "HIDE_2X_S" => {
            let is_i50 = low.contains("i50")
                || low.contains("sovereign")
                || low.contains("undying")
                || low.contains("eternal");
            let nm = pick_by_keyword(
                &low,
                &[
                    ("sovereign", "2x Sovereign Iron"),
                    ("sanguine", "2x Sanguine Iron"),
                    ("eternal", "2x Eternal Gold"),
                    ("auric", "2x Auric Gold"),
                    ("undying", "2x Undying Hide"),
                    ("bloodstone", "2x Raw Bloodstone"),
                ],
                "2x Incurable Hide",
            );
            (nm.into(), if is_i50 { "2x VEIL i50" } else { "2x VEIL" }.into())
        }
        "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => {
            let is_p = k == "ESSENCE_DESEC_CYCLE_P";
            let necro_abbr = if is_p { "S.Necro" } else { "D.Necro" };
            let ess_raw = if let Some((_, tail)) = raw_label.split_once("repeat w/ ") {
                tail.split([',', ')']).next().unwrap_or(tail).trim()
            } else if let Some((_, tail)) = raw_label.split_once(": ") {
                tail.split(" -> ")
                    .next()
                    .unwrap_or(tail)
                    .split('(')
                    .next()
                    .unwrap_or(tail)
                    .trim()
            } else {
                ""
            };
            let ess_short = if ess_raw.is_empty() {
                "Perf. Ess".to_string()
            } else {
                crate::solver::abbreviate_cycle_essence(ess_raw)
            };
            let lord_short = if low.contains("omen of the liege") {
                " + Liege"
            } else if low.contains("omen of the sovereign") {
                " + Sovereign"
            } else if low.contains("omen of the blackblooded") {
                " + Kurgal"
            } else {
                ""
            };
            (
                format!("Cycle: {ess_short} + {necro_abbr}{lord_short}"),
                if is_p { "PREFIX LOOP" } else { "SUFFIX LOOP" }.into(),
            )
        }
        "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S" => {
            let core = strip_bracket_tags(raw_label);
            let after_plus = core.rsplit(" + ").next().unwrap_or(&core);
            let name = after_plus.split('(').next().unwrap_or(after_plus).trim();
            let badge = pick_by_keyword(
                &low,
                &[
                    ("dextral crystallisation", "+DEXTRAL"),
                    ("sinistral crystallisation", "+SINISTRAL"),
                    ("no omen", "NO OMEN"),
                    ("alloy", "ALLOY"),
                ],
                "ESSENCE",
            );
            (
                if name.is_empty() { "Essence / Alloy" } else { name }.into(),
                badge.into(),
            )
        }
        "SOCKET_ASTRID" => ("Socket Astrid's Creativity".into(), "2ND CRAFT".into()),
        "HORROR" => (
            "Essence of Horror".into(),
            if low.contains("no omen") { "NO OMEN" } else { "+DEXTRAL" }.into(),
        ),
        "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" | "GNAWED_RIB_P" | "GNAWED_RIB_S" => {
            let tier = if k.starts_with("ANCIENT_") || low.contains("ancient") {
                "Ancient"
            } else if k.starts_with("GNAWED_") || low.contains("gnawed") {
                "Gnawed"
            } else {
                "Preserved"
            };
            let bone_part = pick_by_keyword(
                &low,
                &[
                    ("collarbone", "Collarbone"),
                    ("jawbone", "Jawbone"),
                    ("cranium", "Cranium"),
                ],
                "Rib",
            );
            let badge = if low.contains("no omen") {
                "NO OMEN"
            } else if k.ends_with("_P") {
                "SINISTRAL"
            } else {
                "DEXTRAL"
            };
            (format!("{tier} {bone_part}"), badge.into())
        }
        "LORD_DESEC" => {
            let lord_nm = pick_by_keyword(
                &low,
                &[
                    ("sovereign", "Omen of the Sovereign"),
                    ("liege", "Omen of the Liege"),
                ],
                "Omen of the Blackblooded",
            );
            let is_sin = low.contains("sinistral necromancy") || low.contains("sinistral necro");
            let is_dex = low.contains("dextral necromancy") || low.contains("dextral necro");
            let nm = if is_sin {
                format!("S.Necro + {lord_nm}")
            } else if is_dex {
                format!("D.Necro + {lord_nm}")
            } else {
                lord_nm.to_string()
            };
            let badge = if is_sin {
                "S.NECRO + LORD"
            } else if is_dex {
                "D.NECRO + LORD"
            } else {
                "ABYSS LORD"
            };
            (nm, badge.into())
        }
        "EXALT_P" | "EXALT_S" | "EXALT_P2" | "EXALT_S2" => {
            let grade = if is_perfect { "Perfect" } else { "Greater" };
            let nm = if k.contains('2') {
                format!("2× {grade} Exalt")
            } else {
                format!("{grade} Exalt")
            };
            let badge = if low.contains("no omen") {
                "NO OMEN"
            } else if k.contains('P') {
                "+PREFIX"
            } else {
                "+SUFFIX"
            };
            (nm, badge.into())
        }
        "CATALYSE_P" | "CATALYSE_S" => {
            let nm = if let Some(cat_full) = extract_catalyst_name_from_action(raw_label) {
                let short_cat = cat_full
                    .strip_suffix(" Catalyst")
                    .or_else(|| cat_full.strip_suffix(" catalyst"))
                    .unwrap_or(cat_full)
                    .trim();
                if is_perfect {
                    format!("{short_cat} Catalysing Perf Exalt")
                } else {
                    format!("{short_cat} Catalysing Exalt")
                }
            } else if is_perfect {
                "Catalysing Perfect Exalt".to_string()
            } else {
                "Catalysing Exalt".to_string()
            };
            let badge = if low.contains("no omen") {
                "NO SIDE OMEN"
            } else if k.contains('P') {
                "+PREFIX"
            } else {
                "+SUFFIX"
            };
            (nm, badge.into())
        }
        "UNVEIL_FM" => ("Reveal Forgemark".into(), "LOCKS FRAC".into()),
        "UNVEIL_NO_ECHO" => ("Unveil (No Echo)".into(), "CHOOSE 1/3".into()),
        "UNVEIL_ECHO" => ("Abyssal Echoes -> Unveil".into(), "OMEN BEFORE WELL".into()),
        "WHITTLE" | "WHITTLE_G" | "WHITTLE_P" => (
            if k == "WHITTLE_P" || is_perfect {
                "Whittling + Perfect Chaos"
            } else if low.contains("greater") {
                "Whittling + Greater Chaos"
            } else {
                "Whittling + Chaos"
            }
            .into(),
            "LOWEST iLVL".into(),
        ),
        "UPGRADE_FM" => (
            pick_by_keyword(
                &low,
                &[
                    ("oil", "Sanguar Oil"),
                    ("silver", "Sanguar Oil"),
                    ("resin", "Sanguar Resin"),
                    ("copper", "Sanguar Resin"),
                ],
                "Sanguar Thread",
            )
            .into(),
            "+1 TIER".into(),
        ),
        "ERASURE_P" | "ERASURE_S" => {
            let dir = if k == "ERASURE_P" { "Sinistral" } else { "Dextral" };
            let nm = if is_perfect {
                format!("{dir} Erasure + Perfect Chaos")
            } else if low.contains("greater") {
                format!("{dir} Erasure + Greater Chaos")
            } else {
                format!("{dir} Erasure + Chaos")
            };
            (nm, "STRIP".into())
        }
        "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
            let dir = if k == "WHITTLE_ERASURE_P" { "Sinistral" } else { "Dextral" };
            let grade = if is_perfect {
                "Perfect Chaos"
            } else if low.contains("greater") {
                "Greater Chaos"
            } else {
                "Chaos"
            };
            (format!("Whittling + {dir} Erasure + {grade}"), "SNIPE SIDE".into())
        }
        "CHAOS_1C" => (
            if is_perfect {
                "Perfect Chaos (i50+)"
            } else if low.contains("greater") {
                "Greater Chaos (i35+)"
            } else {
                "Chaos Orb (1c)"
            }
            .into(),
            "REROLL".into(),
        ),
        "G_ESSENCE" => {
            let head = raw_label.split('(').next().unwrap_or(raw_label).trim();
            let preset = pick_by_keyword(
                &low,
                &[
                    ("opulence", "Greater Opulence"),
                    ("haste", "Greater Haste"),
                    ("alacrity", "Greater Alacrity"),
                ],
                "",
            );
            let nm = if !preset.is_empty() {
                preset.to_string()
            } else if !head.is_empty() {
                head.replace("Greater Essence of the ", "Greater ")
                    .replace("Greater Essence of ", "Greater ")
            } else {
                "Greater Essence".to_string()
            };
            (nm, "UPGRADE".into())
        }
        "TRANSMUTE" | "AUGMENT" => {
            let (g, badge) = if is_perfect { ("Perfect", "i70+") } else { ("Greater", "i44+") };
            let verb = if k == "TRANSMUTE" { "Transmute" } else { "Augment" };
            (format!("{g} {verb}"), badge.into())
        }
        "REGAL" => (
            if is_perfect { "Perfect Regal" } else { "Greater Regal" }.into(),
            "TO RARE".into(),
        ),
        _ => {
            let head = raw_label.split('(').next().unwrap_or(raw_label).trim();
            (head.chars().take(32).collect(), k)
        }
    }
}

fn parse_tier_num(tier_str: &str, default_val: u8) -> u8 {
    tier_str
        .strip_prefix('T')
        .and_then(|rest| rest.parse::<u8>().ok())
        .filter(|&t| t > 0)
        .unwrap_or(default_val)
}

fn strip_bracket_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// Attach exact visual P1-P3 / S1-S3 mod slots + per-move target annotations and `< 2c` Vendor verdict.
pub fn build_visual_plan(
    parsed: &ParsedItem,
    meta: &ItemMeta,
    raw_lines: &[RawRankedLine],
    cpd: f64,
    vendor_min_c: f64,
) -> (VisualSlots, Vec<RankedMove>) {
    let (max_p, max_s) = parsed.max_prefix_suffix_caps();
    let mut extra_fams: HashMap<String, u8> = HashMap::new();

    let mut build_side = |prefix_ch: &str, mods: Vec<&ParsedMod>, cap: u8| -> Vec<VisualModSlot> {
        let mut out = Vec::with_capacity(cap as usize);
        for (i, pm) in mods.into_iter().take(cap as usize).enumerate() {
            let tok = parsed_mod_to_token(pm, &parsed.slot_key, &mut extra_fams);
            let is_veiled = tok.is_veiled() || tok.is_fm_veiled();
            let is_good =
                meta.is_good_mod(tok.pack()) || is_good_parsed_mod(&pm.side, &pm.text, pm.tier);
            let status = if pm.fractured {
                "fractured"
            } else if is_veiled {
                "veiled"
            } else if pm.crafted {
                "crafted"
            } else if pm.desecrated {
                "desecrated"
            } else if is_good {
                "keep"
            } else {
                "dead"
            };
            out.push(VisualModSlot {
                id: format!("{prefix_ch}{i}"),
                side: prefix_ch.to_string(),
                slot_num: (i + 1) as u8,
                empty: false,
                text: short_mod_text(&pm.text),
                full_text: pm.text.clone(),
                tier: if pm.tier > 0 {
                    format!("T{}", pm.tier)
                } else {
                    String::new()
                },
                ilvl: if tok.ilvl > 0 { tok.ilvl } else { pm.ilvl },
                val: tok.val,
                status: status.to_string(),
                keep: is_good || pm.fractured || pm.crafted,
                fractured: pm.fractured,
                crafted: pm.crafted,
                desecrated: pm.desecrated,
                veiled: is_veiled,
            });
        }
        while out.len() < cap as usize {
            let idx = out.len();
            out.push(VisualModSlot {
                id: format!("{prefix_ch}{idx}"),
                side: prefix_ch.to_string(),
                slot_num: (idx + 1) as u8,
                empty: true,
                text: "Open Slot".to_string(),
                full_text: String::new(),
                tier: String::new(),
                ilvl: 0,
                val: 0,
                status: "open".to_string(),
                keep: false,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            });
        }
        out
    };

    let p_slots = build_side("P", parsed.prefixes(), max_p);
    let s_slots = build_side("S", parsed.suffixes(), max_s);

    // Map each packed ModToken (matching `state_from_parsed` order) to the pasted item's real short text
    // AND to its exact `(p_slots / s_slots)` index so targeted actions (`HIDE_2X_P/S`, Forgemarks,
    // Bloodvials, Upgrades, Cycles) highlight the EXACT solver-evaluated slot(s) with zero desync!
    let mut tok_extra_fams: HashMap<String, u8> = HashMap::new();
    let mut p_slot_toks: Vec<Option<u64>> = vec![None; p_slots.len()];
    let mut s_slot_toks: Vec<Option<u64>> = vec![None; s_slots.len()];
    let mut p_seen = 0usize;
    let mut s_seen = 0usize;
    let tok_real_texts: Vec<(u64, String, String)> = parsed
        .mods
        .iter()
        .take(6)
        .map(|pm| {
            let tok = parsed_mod_to_token(pm, &parsed.slot_key, &mut tok_extra_fams);
            let packed = tok.pack();
            if pm.side == "prefix" {
                if p_seen < p_slot_toks.len() {
                    p_slot_toks[p_seen] = Some(packed);
                }
                p_seen += 1;
            } else {
                if s_seen < s_slot_toks.len() {
                    s_slot_toks[s_seen] = Some(packed);
                }
                s_seen += 1;
            }
            (
                packed,
                short_mod_text(&pm.text),
                crate::solver::describe_mod_token_for_meta(packed, meta),
            )
        })
        .collect();

    fn resolve_target_slots<'a>(
        side_slots: &'a [VisualModSlot],
        side_toks: &[Option<u64>],
        targets: &[u64],
    ) -> Vec<&'a VisualModSlot> {
        let mut used = [false; 6];
        let mut out: Vec<&'a VisualModSlot> = Vec::with_capacity(targets.len());
        for &tok in targets {
            let exact = side_toks
                .iter()
                .enumerate()
                .find(|&(i, t)| !used[i] && *t == Some(tok))
                .map(|(i, _)| i);
            let matched = exact.or_else(|| {
                let s = mod_side(tok);
                let f = mod_fam(tok);
                let flg = mod_flags(tok);
                let v = mod_val(tok);
                let tr = mod_tier(tok);
                side_toks
                    .iter()
                    .enumerate()
                    .find(|&(i, t)| {
                        !used[i]
                            && t.is_some_and(|cand| {
                                mod_side(cand) == s
                                    && mod_fam(cand) == f
                                    && mod_flags(cand) == flg
                                    && mod_val(cand) == v
                                    && mod_tier(cand) == tr
                            })
                    })
                    .map(|(i, _)| i)
            });
            if let Some(i) = matched
                && i < side_slots.len()
            {
                used[i] = true;
                out.push(&side_slots[i]);
            }
        }
        out.sort_by_key(|s| s.slot_num);
        out
    }

    fn resolve_real_mod_text(tok: u64, tok_texts: &[(u64, String, String)]) -> Option<&str> {
        if let Some((_, txt, _)) = tok_texts.iter().find(|(t, _, _)| *t == tok) {
            return Some(txt.as_str());
        }
        let s = mod_side(tok);
        let f = mod_fam(tok);
        let v = mod_val(tok);
        let flg = mod_flags(tok);
        if let Some((_, txt, _)) = tok_texts.iter().find(|(t, _, _)| {
            mod_side(*t) == s && mod_fam(*t) == f && mod_flags(*t) == flg && mod_val(*t) == v
        }) {
            return Some(txt.as_str());
        }
        tok_texts
            .iter()
            .find(|(t, _, _)| mod_side(*t) == s && mod_fam(*t) == f && mod_flags(*t) == flg)
            .map(|(_, txt, _)| txt.as_str())
    }

    fn enrich_outcome_labels(
        outcomes: &[ActionOutcome],
        tok_texts: &[(u64, String, String)],
    ) -> Vec<ActionOutcome> {
        outcomes
            .iter()
            .map(|o| {
                let mut out = o.clone();
                if let Some(rem) = out.removed_mod
                    && let Some(real_txt) = resolve_real_mod_text(rem, tok_texts)
                {
                    let prefixes = [
                        "Removes ",
                        "Fractures ",
                        "Rerolls ",
                        "Converts ",
                        "Upgrades ",
                        "Veils ",
                    ];
                    for verb in prefixes {
                        if out.label.starts_with(verb) {
                            if let Some(arrow_pos) = out.label.find(" -> ") {
                                let rhs = &out.label[arrow_pos..];
                                out.label = format!("{verb}{real_txt}{rhs}");
                            } else {
                                out.label = format!("{verb}{real_txt}");
                            }
                            break;
                        }
                    }
                }
                let removed_pos = out.removed_mod.and_then(|rem| {
                    tok_texts.iter().position(|(t, _, _)| *t == rem).or_else(|| {
                        let (s, f, v, flg) =
                            (mod_side(rem), mod_fam(rem), mod_val(rem), mod_flags(rem));
                        tok_texts.iter().position(|(t, _, _)| {
                            mod_side(*t) == s
                                && mod_fam(*t) == f
                                && mod_flags(*t) == flg
                                && mod_val(*t) == v
                        })
                    })
                });
                let rem_is_dead_reroll = out
                    .removed_mod
                    .is_some_and(|rem| matches!(mod_fam(rem), FAM_DEAD_P | FAM_DEAD_S))
                    && out
                        .added_mod
                        .is_none_or(|add| matches!(mod_fam(add), FAM_DEAD_P | FAM_DEAD_S));
                for step in &mut out.next_steps {
                    if let (Some(open), Some(close)) = (step.rfind(" ("), step.rfind(')'))
                        && close > open + 2
                    {
                        let inner = &step[(open + 2)..close];
                        let is_generic_dead_label = matches!(
                            inner,
                            "Low-tier Suffix"
                                | "Low-tier Prefix"
                                | "Off-stat Suffix"
                                | "Off-stat Prefix"
                        );
                        if is_generic_dead_label && rem_is_dead_reroll {
                            continue;
                        }
                        if let Some((_, (_, real_txt, _))) = tok_texts
                            .iter()
                            .enumerate()
                            .find(|(idx, (_, _, desc))| Some(*idx) != removed_pos && desc == inner)
                        {
                            *step = format!("{} ({real_txt})", &step[..open]);
                        }
                    }
                }
                out
            })
            .collect()
    }
    let all_filled: Vec<&VisualModSlot> = p_slots
        .iter()
        .chain(s_slots.iter())
        .filter(|x| !x.empty)
        .collect();

    fn visual_dead_rank(slot: &VisualModSlot) -> u8 {
        if slot.keep {
            return 10;
        }
        let low = slot.full_text.to_ascii_lowercase();
        if low.contains("life regeneration")
            || low.contains("stun threshold")
            || low.contains("reduced chill")
            || low.contains("reduced shock")
            || low.contains("reduced ignite")
            || low.contains("reduced freeze")
            || low.contains("ailment duration")
            || low.contains("attribute requirements")
            || low.contains("light radius")
            || low.contains("thorns")
        {
            return 0;
        }
        if low.contains("resistance") {
            return 5;
        }
        2
    }

    fn sorted_worst(side_slots: &[VisualModSlot]) -> Vec<&VisualModSlot> {
        let mut cands: Vec<&VisualModSlot> = side_slots
            .iter()
            .filter(|x| !x.empty && !x.fractured && !x.desecrated && !x.veiled)
            .collect();
        cands.sort_by_key(|x| {
            let tier_neg = -(parse_tier_num(&x.tier, 9) as i16);
            // Only protect ilvl<=1 crafted chase mods (e.g. Essence of Horror), NOT weak T5 crafted resists
            // like +9% Chaos Res (i30) — matching `orbs::emit_forgemarks` which picks lowest tier (`tier >= 4`).
            let protect_crafted_chase = u8::from(x.crafted && x.ilvl <= 1);
            if x.keep {
                (1u8, 10u8, protect_crafted_chase, tier_neg, x.val)
            } else {
                (
                    0u8,
                    visual_dead_rank(x),
                    protect_crafted_chase,
                    x.val as i16,
                    parse_tier_num(&x.tier, 9) as u16,
                )
            }
        });
        cands
    }

    fn pick_worst(side_slots: &[VisualModSlot]) -> Option<&VisualModSlot> {
        sorted_worst(side_slots).first().copied()
    }

    fn fmt_visual_target(tgt: &VisualModSlot) -> String {
        if tgt.tier.is_empty() {
            tgt.text.clone()
        } else {
            format!("{} ({})", tgt.text, tgt.tier)
        }
    }

    let pick_whittle = || -> Option<&VisualModSlot> {
        let mut cands: Vec<&VisualModSlot> = all_filled
            .iter()
            .copied()
            .filter(|x| !x.fractured && !x.veiled && x.ilvl > 0)
            .collect();
        cands.sort_by_key(|x| (x.ilvl, u8::from(x.keep)));
        cands.first().copied()
    };

    let pick_upgrade = || -> Option<&VisualModSlot> {
        let mut cands: Vec<&VisualModSlot> = all_filled
            .iter()
            .copied()
            .filter(|x| {
                !x.fractured
                    && !x.desecrated
                    && !x.veiled
                    && x.keep
                    && parse_tier_num(&x.tier, 1) >= 2
            })
            .collect();
        cands.sort_by_key(|x| -(parse_tier_num(&x.tier, 1) as i16));
        cands.first().copied()
    };

    let eff_cpd = if cpd > 0.0 { cpd } else { 22.0 };
    let mut enriched = Vec::with_capacity(raw_lines.len());

    for ln in raw_lines {
        let k = ln.kind.as_str();
        let (mut short_nm, mut badge) = short_action_name(k, &ln.action);
        let mut t_id = String::new();
        let mut t_txt = String::new();
        let mut t_mode = "remove".to_string();

        match k {
            "HIDE_1" | "HIDE_35" | "HIDE_50" => {
                let exact = resolve_target_slots(&p_slots, &p_slot_toks, &ln.target_mods);
                if let Some(tgt) = exact.first().copied().or_else(|| pick_worst(&p_slots)) {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                }
            }
            "ELDRA" | "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50" => {
                let exact = resolve_target_slots(&s_slots, &s_slot_toks, &ln.target_mods);
                if let Some(tgt) = exact.first().copied().or_else(|| pick_worst(&s_slots)) {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                }
            }
            "HIDE_2X_P" | "HIDE_2X_S" => {
                let (side_slice, side_toks) = if k == "HIDE_2X_P" {
                    (&p_slots, &p_slot_toks)
                } else {
                    (&s_slots, &s_slot_toks)
                };
                let exact = resolve_target_slots(side_slice, side_toks, &ln.target_mods);
                let chosen = if exact.len() >= 2 {
                    exact
                } else {
                    sorted_worst(side_slice)
                };
                if chosen.len() >= 2 {
                    t_id = format!("{}+{}", chosen[0].id, chosen[1].id);
                    t_txt = format!(
                        "{} + {}",
                        fmt_visual_target(chosen[0]),
                        fmt_visual_target(chosen[1])
                    );
                } else if let Some(tgt) = chosen.first() {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                }
            }
            "WHITTLE" | "WHITTLE_G" | "WHITTLE_P" => {
                if let Some(tgt) = pick_whittle() {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} (i{})", tgt.text, tgt.ilvl);
                }
            }
            "WHITTLE_ERASURE_P" | "WHITTLE_ERASURE_S" => {
                let want_p = k == "WHITTLE_ERASURE_P";
                let side_slice = if want_p { &p_slots } else { &s_slots };
                if let Some(tgt) = side_slice
                    .iter()
                    .filter(|s| !s.empty && !s.fractured && !s.veiled && s.ilvl > 0)
                    .min_by_key(|s| s.ilvl)
                {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} (i{})", tgt.text, tgt.ilvl);
                }
            }
            "UPGRADE_FM" => {
                let exact_p = resolve_target_slots(&p_slots, &p_slot_toks, &ln.target_mods);
                let exact_s = resolve_target_slots(&s_slots, &s_slot_toks, &ln.target_mods);
                if let Some(tgt) = exact_p
                    .first()
                    .copied()
                    .or_else(|| exact_s.first().copied())
                    .or_else(pick_upgrade)
                {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} ({}→+1)", tgt.text, tgt.tier);
                    t_mode = "add".to_string();
                }
            }
            "OMEN_LIGHT" => {
                if let Some(tgt) = all_filled
                    .iter()
                    .copied()
                    .find(|x| (x.desecrated || x.veiled) && !x.fractured)
                {
                    t_id = tgt.id.clone();
                    t_txt = format!("{} (Desecrated)", tgt.text);
                }
            }
            "ERASURE_P" | "ERASURE_S" | "ANNUL_P" | "ANNUL_S" => {
                t_mode = "random".to_string();
                let is_p = k == "ERASURE_P" || k == "ANNUL_P";
                t_id = if is_p { "RAND_P" } else { "RAND_S" }.to_string();
                t_txt = if is_p {
                    "1 random Prefix"
                } else {
                    "1 random Suffix"
                }
                .to_string();
            }
            "VOID_FLUX" | "BLAZING_FLUX" | "CHILLING_FLUX" | "CRACKLING_FLUX" => {
                t_mode = "random".to_string();
                t_id = "RAND_S".to_string();
                t_txt = match k {
                    "VOID_FLUX" => "1 explicit Ele Res → Chaos Res (same tier)".to_string(),
                    "BLAZING_FLUX" => "1 other Ele Res → Fire Res (same tier)".to_string(),
                    "CHILLING_FLUX" => "1 other Ele Res → Cold Res (same tier)".to_string(),
                    _ => "1 other Ele Res → Lightning Res (same tier)".to_string(),
                };
            }
            "EXALT_P" | "EXALT_P2" | "CATALYSE_P" | "RIB_P" | "ANCIENT_RIB_P" | "GNAWED_RIB_P" => {
                if let Some(open_p) = p_slots.iter().find(|x| x.empty) {
                    t_id = open_p.id.clone();
                    t_txt = "Open Prefix Slot".to_string();
                    t_mode = "add".to_string();
                } else {
                    let unfrac_p: Vec<&VisualModSlot> = p_slots
                        .iter()
                        .filter(|x| !x.empty && !x.fractured)
                        .collect();
                    if unfrac_p.len() == 1 {
                        t_id = unfrac_p[0].id.clone();
                        t_txt = fmt_visual_target(unfrac_p[0]);
                        t_mode = "remove".to_string();
                    } else {
                        t_id = "RAND_P".to_string();
                        t_txt = format!("1 random Prefix ({max_p}/{max_p} full)");
                        t_mode = "random".to_string();
                    }
                }
            }
            "EXALT_S" | "EXALT_S2" | "CATALYSE_S" | "RIB_S" | "ANCIENT_RIB_S" | "GNAWED_RIB_S" => {
                if let Some(open_s) = s_slots.iter().find(|x| x.empty) {
                    t_id = open_s.id.clone();
                    t_txt = "Open Suffix Slot".to_string();
                    t_mode = "add".to_string();
                } else {
                    let unfrac_s: Vec<&VisualModSlot> = s_slots
                        .iter()
                        .filter(|x| !x.empty && !x.fractured)
                        .collect();
                    if unfrac_s.len() == 1 {
                        t_id = unfrac_s[0].id.clone();
                        t_txt = fmt_visual_target(unfrac_s[0]);
                        t_mode = "remove".to_string();
                    } else {
                        t_id = "RAND_S".to_string();
                        t_txt = format!("1 random Suffix ({max_s}/{max_s} full)");
                        t_mode = "random".to_string();
                    }
                }
            }
            "LORD_DESEC" => {
                if ln.action.to_ascii_lowercase().contains("prefix desecration") {
                    if let Some(open_p) = p_slots.iter().find(|x| x.empty) {
                        t_id = open_p.id.clone();
                        t_txt = "Open Prefix Slot".to_string();
                        t_mode = "add".to_string();
                    } else {
                        t_id = "RAND_P".to_string();
                        t_txt = format!("1 random Prefix ({max_p}/{max_p} full)");
                        t_mode = "random".to_string();
                    }
                } else if let Some(open_s) = s_slots.iter().find(|x| x.empty) {
                    t_id = open_s.id.clone();
                    t_txt = "Open Suffix Slot".to_string();
                    t_mode = "add".to_string();
                } else {
                    t_id = "RAND_S".to_string();
                    t_txt = format!("1 random Suffix ({max_s}/{max_s} full)");
                    t_mode = "random".to_string();
                }
            }
            "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => {
                let (side_slots, side_toks) = if k == "ESSENCE_DESEC_CYCLE_P" {
                    (&p_slots, &p_slot_toks)
                } else {
                    (&s_slots, &s_slot_toks)
                };
                let exact = resolve_target_slots(side_slots, side_toks, &ln.target_mods);
                if let Some(tgt) = exact
                    .first()
                    .copied()
                    .or_else(|| side_slots.iter().find(|s| !s.empty && !s.fractured))
                {
                    t_id = tgt.id.clone();
                    t_txt = fmt_visual_target(tgt);
                    t_mode = "remove".to_string();
                }
            }
            "ESSENCE_RARE"
            | "ESSENCE_RARE_CROSS_P"
            | "ESSENCE_RARE_CROSS_S"
            | "HORROR"
            | "PE_BATTLE"
            | "PE_SORCERY"
            | "SOV_ALLOY" => {
                let act_low = ln.action.to_ascii_lowercase();
                let p_full_tag = format!("{max_p}/{max_p} p full");
                let is_prefix = k == "ESSENCE_RARE_CROSS_P"
                    || (k != "ESSENCE_RARE_CROSS_S"
                        && (k == "PE_SORCERY"
                            || act_low.contains("sinistral crystallisation")
                            || act_low.contains(&p_full_tag)
                            || act_low.contains("3/3 p full")
                            || act_low.ends_with("(p)")));
                let side_slots = if is_prefix { &p_slots } else { &s_slots };
                let unfrac: Vec<&VisualModSlot> = side_slots
                    .iter()
                    .filter(|s| !s.empty && !s.fractured)
                    .collect();
                if unfrac.len() == 1 {
                    t_id = unfrac[0].id.clone();
                    t_mode = "remove".to_string();
                    t_txt = fmt_visual_target(unfrac[0]);
                } else {
                    t_id = if is_prefix { "RAND_P" } else { "RAND_S" }.to_string();
                    t_mode = "random".to_string();
                    t_txt = if is_prefix {
                        "Replaces 1 random Prefix"
                    } else {
                        "Replaces 1 random Suffix"
                    }
                    .to_string();
                }
            }
            "SOCKET_ASTRID" => {
                t_id = "SOCKET".to_string();
                t_mode = "add".to_string();
                t_txt = "1 Rune Socket (Crafted cap 1 -> 2)".to_string();
            }
            "UNVEIL_FM" | "UNVEIL_NO_ECHO" | "UNVEIL_ECHO" => {
                if k == "UNVEIL_FM" {
                    let veiled_ids: Vec<&str> = all_filled
                        .iter()
                        .copied()
                        .filter(|x| x.veiled)
                        .map(|x| x.id.as_str())
                        .collect();
                    if !veiled_ids.is_empty() {
                        t_id = veiled_ids.join("+");
                    }
                } else if let Some(v_slot) = all_filled.iter().copied().find(|x| x.veiled) {
                    t_id = v_slot.id.clone();
                }
                t_txt = if k == "UNVEIL_FM" {
                    "All pending veiled mods"
                } else {
                    "Desecrated mod (pick 1 of 3)"
                }
                .to_string();
                t_mode = "unveil".to_string();
            }
            "ANNUL" | "FRACTURE" | "CHAOS_1C" => {
                t_mode = "random".to_string();
                t_txt = format!("1 random mod of {}", all_filled.len());
            }
            "AUGMENT" => {
                let p_cnt = p_slots.iter().filter(|x| !x.empty).count();
                let s_cnt = s_slots.iter().filter(|x| !x.empty).count();
                if p_cnt == 0 {
                    t_id = "P0".to_string();
                } else if s_cnt == 0 {
                    t_id = "S0".to_string();
                } else if let Some(open_any) = p_slots.iter().chain(s_slots.iter()).find(|x| x.empty) {
                    t_id = open_any.id.clone();
                }
                t_mode = "add".to_string();
                t_txt = "Add 2nd Magic Mod".to_string();
            }
            "G_ESSENCE" | "REGAL" | "TRANSMUTE" | "ALCHEMY" => {
                if k == "G_ESSENCE" {
                    if let Some(open_s) = s_slots.iter().chain(p_slots.iter()).find(|x| x.empty) {
                        t_id = open_s.id.clone();
                    }
                } else if let Some(open_any) = p_slots.iter().chain(s_slots.iter()).find(|x| x.empty) {
                    t_id = open_any.id.clone();
                }
                t_mode = "add".to_string();
                t_txt = match k {
                    "G_ESSENCE" => "Upgrade Magic → Rare (+Guaranteed Mod)",
                    "TRANSMUTE" => "Upgrade Normal → Magic (+1 Mod)",
                    "ALCHEMY" => "Upgrade Normal → 4-mod Rare",
                    _ => "Upgrade Magic → Rare (+1 Mod)",
                }
                .to_string();
            }
            "STOP" => {
                let val_c = ln.ev_d * eff_cpd;
                if val_c < vendor_min_c {
                    short_nm = "Vendor for Gold".to_string();
                    badge = "< 2c".to_string();
                    t_mode = "vendor".to_string();
                    t_txt = format!("Worth ~{val_c:.1}c — sell to NPC for Gold (no Q20/Runes)");
                } else {
                    t_mode = "none".to_string();
                    let uses_iron = ln.action.contains("Greater Iron");
                    t_txt = if let Some(cat_step) = ln.action.strip_prefix("STOP & CATALYSE: ") {
                        cat_step.replace("(->", "->").replace("),", ",")
                    } else if ln.ev_d < 0.85 {
                        if uses_iron {
                            format!("List ~{val_c:.0}c (Q20 + cheap Greater Iron <1c)")
                        } else {
                            format!("List ~{val_c:.0}c as-is")
                        }
                    } else if uses_iron {
                        "List after Q20 + cheap Greater Iron (<1c; skip Perfect unless warned)"
                            .to_string()
                    } else {
                        "Ready to list as-is".to_string()
                    };
                }
            }
            _ => {}
        }

        let next_step_short = if k != "STOP"
            && let Some(top_o) = ln
                .outcomes
                .iter()
                .max_by(|a, b| a.prob.total_cmp(&b.prob))
        {
            let nxt_raw = top_o.next_best.as_str();
            let nxt_low = nxt_raw.to_ascii_lowercase();
            if nxt_low.contains("incurable") {
                "Incurable Hide".to_string()
            } else if nxt_low.contains("eldra") {
                "Bloodvial of Eldra".to_string()
            } else if nxt_low.contains("unveil") {
                "Unveil".to_string()
            } else if nxt_low.contains("horror") {
                "Essence of Horror".to_string()
            } else if nxt_low.contains("rib") || nxt_low.contains("collarbone") {
                "Desecrate".to_string()
            } else {
                let nxt_clean = strip_bracket_tags(nxt_raw);
                if nxt_clean.eq_ignore_ascii_case("STOP") {
                    "Sell".to_string()
                } else {
                    short_action_name("", &nxt_clean).0
                }
            }
        } else {
            String::new()
        };

        let mut action_str = ln.action.clone();
        if k == "STOP" && t_mode == "vendor" {
            action_str = "Vendor for Gold (<2c — no Q20/Runes)".to_string();
        }
        let enriched_outcomes = enrich_outcome_labels(&ln.outcomes, &tok_real_texts);
        enriched.push(RankedMove {
            action: action_str,
            kind: ln.kind.clone(),
            short_name: short_nm,
            badge,
            cost_d: ln.cost_d,
            ev_d: ln.ev_d,
            floor_ev_d: ln.floor_ev_d,
            gain_d: ln.gain_d,
            exp_total_spend_d: ln.exp_total_spend_d,
            std_d: ln.std_d,
            target_slot_id: t_id,
            target_mod_text: t_txt,
            target_mode: t_mode,
            next_step_short,
            outcomes: enriched_outcomes,
            unveil_picks: ln.unveil_picks.clone(),
            unveil_pick_hint: ln.unveil_pick_hint.clone(),
        });
    }

    (
        VisualSlots {
            prefixes: p_slots,
            suffixes: s_slots,
            max_p,
            max_s,
        },
        enriched,
    )
}

/// Build PoE2 1.0 crafting rule warnings for an item state (without valuation; finishing
/// profitability tips require an explicit valuation via [`build_item_warnings_with_val`]).
pub fn build_item_warnings(
    slot_key: &str,
    root: &CraftState,
    meta: &ItemMeta,
    es_g: i32,
    es_p: i32,
    prices: &SolverPrices,
    unk_weights: usize,
) -> Vec<String> {
    build_item_warnings_with_val(slot_key, root, meta, es_g, es_p, prices, unk_weights, 0.0)
}

/// Build PoE2 1.0 crafting rule warnings for an item state, gating rune arbitrage on `cur_val_d >= 5.0`.
#[allow(clippy::too_many_arguments)]
pub fn build_item_warnings_with_val(
    slot_key: &str,
    root: &CraftState,
    meta: &ItemMeta,
    es_g: i32,
    es_p: i32,
    prices: &SolverPrices,
    unk_weights: usize,
    cur_val_d: f64,
) -> Vec<String> {
    let _ = (es_g, es_p);
    let mut warnings = Vec::new();
    // Corrupted / Sanctified / Mirrored / Unmodifiable / Unique items cannot be crafted or socketed.
    if meta.corrupted || root.is_unique() {
        return warnings;
    }
    let (max_p, max_s) = root.max_ps_for(meta);
    let (open_p, open_s) = root.open_ps_for(meta);
    let cat = slot_category(meta.slot_id);
    let flg = root.flags_union();
    let crafted_cap = meta.crafted_mod_cap.max(1);
    let crafted_cnt = (0..(root.len as usize))
        .filter(|&i| (mod_flags(root.mods[i]) & FLG_CRAFTED) != 0)
        .count() as u8;
    let crafted_at_cap = crafted_cnt >= crafted_cap;
    let has_fm_veiled = (flg & FLG_FM_VEILED) != 0;

    if meta.fractured_item && (flg & FLG_FRAC) == 0 {
        warnings.push(
            "Fractured Item detected from footer without per-mod (fractured) tag — Forgemarks, Bloodvials & Fracturing Orbs are blocked; paste with Ctrl+Alt+C for exact fractured-mod targeting."
                .into(),
        );
    }
    if cat == CAT_JEWEL {
        warnings.push("Rare Jewel 4-mod cap (2 Prefixes / 2 Suffixes) — Raw Bloodstone, Bloodstone of Sevira & Preserved Cranium Desecration ARE legal; Gear Bloodvials & Fracturing Orbs are NOT legal.".into());
    }
    if crafted_at_cap {
        warnings.push(format!(
            "{crafted_cnt}/{crafted_cap} Crafted/Essence mod cap active — remove an existing Crafted mod before applying another Essence."
        ));
    }
    let unfrac_p = (0..(root.len as usize))
        .filter(|&i| {
            let m = root.mods[i];
            mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) == 0
        })
        .count() as u8;
    let unfrac_s = (0..(root.len as usize))
        .filter(|&i| {
            let m = root.mods[i];
            mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0
        })
        .count() as u8;
    if root.is_rare() {
        if open_s == 0 && open_p > 0 {
            warnings.push(format!(
                "{max_s}/{max_s} Suffixes full — NO Sinistral Omen needed for Prefix Exalt/Desecrate!"
            ));
        }
        if open_p == 0 && open_s > 0 {
            warnings.push(format!(
                "{max_p}/{max_p} Prefixes full — NO Dextral Omen needed for Suffix Exalt/Desecrate!"
            ));
        }
        if open_s == 0 && unfrac_s == 0 {
            warnings.push(format!(
                "{max_s}/{max_s} Suffixes Fractured — Essence of Horror / Suffix Essences are impossible!"
            ));
        } else if open_s == 0
            && unfrac_s > 0
            && !crafted_at_cap
            && matches!(meta.slot_id, SLOT_BOOTS | SLOT_GLOVES)
            && matches!(slot_key, "Boots (INT)" | "Gloves (INT)")
        {
            warnings.push(format!(
                "{max_s}/{max_s} Suffixes full — Essence of Horror needs NO Dextral Crystallisation!"
            ));
        }
        if open_p == 0 && unfrac_p == 0 {
            warnings.push(format!(
                "{max_p}/{max_p} Prefixes Fractured — Prefix Essences are impossible!"
            ));
        }
    }
    let is_atk_wep = is_attack_weapon_slot(meta.slot_id);
    let is_iron_armour = cat == CAT_ARMOUR
        && meta.slot_id != SLOT_FOCUS
        && (meta.base_es > 0 || meta.base_ev > 0 || meta.base_ar > 0);
    let eff_iron_socks = if meta.has_jewel_socket_rune {
        0
    } else {
        meta.sockets.saturating_sub(meta.astrids_rune_sockets)
    };
    let perf_pct = iron_rune_pct_per_socket(false, !is_atk_wep && root.has_horror(), true);
    let already_perf_runes = if is_atk_wep {
        meta.weapon_rune_phys_inc >= (eff_iron_socks as i32) * PERFECT_IRON_RUNE_PCT
    } else {
        meta.actual_rune_es_inc >= (eff_iron_socks as i32) * perf_pct
    };
    if (is_iron_armour || is_atk_wep)
        && eff_iron_socks >= 1
        && !already_perf_runes
        && cur_val_d >= 5.0
        && let (Some(gir), Some(mwr), Some(pir)) = (
            prices.price_chaos("Greater Iron Rune"),
            prices.price_chaos("Masterwork Rune"),
            prices.price_chaos("Perfect Iron Rune"),
        )
    {
        let mw_c = gir + mwr;
        let perf_c = pir;
        if perf_c - mw_c >= 3.0 {
            let save_d = (perf_c - mw_c) * (eff_iron_socks as f64) / prices.effective_cpd();
            warnings.push(format!(
                "MASTERWORK RUNE ARBITRAGE: Socket Greater Iron Rune + Masterwork Rune ({mw_c:.1}c/ea vs {perf_c:.1}c Perfect Iron) — saves ~{save_d:.2}d on {eff_iron_socks}S!"
            ));
        }
    }
    if has_fm_veiled {
        warnings.push("Pending Forgemark/Bloodmark veil — NOT fractured yet! Annul, Chaos, Essence, or 6-mod Desecrate CAN delete it; unveil at Reforging Bench first unless stacking another Forgemark.".into());
    }
    if unk_weights > 0 {
        warnings.push(format!(
            "poe2db.tw marks {unk_weights} mod tiers as weight=unknown on {slot_key} — solver uses uniform prior weights."
        ));
    }
    warnings
}

