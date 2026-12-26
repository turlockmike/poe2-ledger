//! Universal 54-slot mod classifier (`classify_universal_mod`) and `ParsedItem -> (CraftState, ItemMeta)` builder.

use super::*;

// ---------------------------------------------------------------------------
// Universal 54-slot mod classifier (exact parity with craft_search.py)
// ---------------------------------------------------------------------------

pub(super) fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

fn is_spell_skills_line(low: &str) -> bool {
    contains_any(
        low,
        &[
            "to level of all spell skills",
            "to level of all fire spell skills",
            "to level of all cold spell skills",
            "to level of all lightning spell skills",
            "to level of all chaos spell skills",
            "to level of all physical spell skills",
        ],
    )
}

fn is_non_chaos_spell_skills_line(low: &str) -> bool {
    contains_any(
        low,
        &[
            "to level of all spell skills",
            "to level of all fire spell skills",
            "to level of all cold spell skills",
            "to level of all lightning spell skills",
            "to level of all physical spell skills",
        ],
    )
}

fn is_spell_ele_dmg_line(low: &str) -> bool {
    if low.contains("attack") {
        return false;
    }
    contains_any(
        low,
        &[
            "increased spell damage",
            "more spell damage",
            "increased fire damage",
            "more fire damage",
            "increased cold damage",
            "more cold damage",
            "increased lightning damage",
            "more lightning damage",
            "increased chaos damage",
            "more chaos damage",
            "increased elemental damage",
            "more elemental damage",
        ],
    )
}

fn is_bow_proj_minion_dmg_line(low: &str) -> bool {
    if low.contains("while on low life") || low.contains("when on low life") {
        return false;
    }
    if low.contains("allies in your presence deal") && low.contains("increased damage") {
        return true;
    }
    contains_any(
        low,
        &[
            "increased damage with bow",
            "increased projectile damage",
            "increased attack damage",
            "increased elemental damage with attacks",
            "increased grenade damage",
            "increased trap damage",
            "increased minion damage",
            "minions deal",
            "companions deal",
            "increased melee damage",
            "increased damage while shapeshifted",
            "increased damage with swords",
            "increased damage with spears",
            "increased damage with maces",
            "increased damage with axes",
            "increased damage with daggers",
            "increased damage with claws",
            "increased damage with crossbows",
            "increased damage with quarterstaves",
            "increased damage with hits against rare",
        ],
    )
}

fn is_minion_util_line(low: &str) -> bool {
    low.contains("minions have ")
        && low.contains("increased ")
        && contains_any(
            low,
            &[
                "maximum life",
                "area of effect",
                "immobilisation buildup",
                "movement speed",
            ],
        )
}

fn skip_req_ws(s: &str) -> Option<&str> {
    let trimmed = s.trim_start();
    if trimmed.len() < s.len() {
        Some(trimmed)
    } else {
        None
    }
}

fn parse_leading_uint(s: &str) -> Option<(u32, &str)> {
    let end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if end == 0 {
        return None;
    }
    let n = s[..end].parse::<u32>().ok()?;
    Some((n, &s[end..]))
}

fn parse_trailing_uint(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    let mut i = b.len();
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == b.len() {
        return None;
    }
    s[i..].parse::<u32>().ok()
}

/// Exact zero-regex mirror of `eval_model.py` Quiver Projectile/Arrow Speed regex:
/// `(\d+)%\s+increased\s+(?:projectile|arrow)\s+speed` (plus `poe2db` range templates via `fallback_val`).
fn parse_quiver_proj_arrow_speed(low: &str, fallback_val: u16) -> Option<f64> {
    let clean = strip_paren_ranges(low);
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find('%') {
        let pct = search_from + rel;
        let before = &clean[..pct];
        let after = &clean[pct + 1..];
        if let Some(rest) = skip_req_ws(after)
            && let Some(rest) = rest.strip_prefix("increased")
            && let Some(rest) = skip_req_ws(rest)
            && let Some(rest) = rest
                .strip_prefix("projectile")
                .or_else(|| rest.strip_prefix("arrow"))
            && let Some(rest) = skip_req_ws(rest)
            && rest.starts_with("speed")
        {
            if let Some(v) = parse_trailing_uint(before) {
                return Some(v as f64);
            }
            if fallback_val > 0 && low.contains(")%") {
                return Some(fallback_val as f64);
            }
        }
        search_from = pct + 1;
    }
    None
}

/// Exact zero-regex mirror of `eval_model.py` Quiver Pierce regex:
/// `(?:\+?(\d+)%\s+(?:surpassing\s+)?chance\s+to\s+pierce|projectiles\s+pierce\s+(?:an|(\d+))\s+additional)`.
fn parse_quiver_pierce(low: &str, fallback_val: u16) -> Option<f64> {
    let clean = strip_paren_ranges(low);
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find('%') {
        let pct = search_from + rel;
        let before = &clean[..pct];
        let after = &clean[pct + 1..];
        if let Some(mut rest) = skip_req_ws(after) {
            if let Some(after_surp) = rest.strip_prefix("surpassing")
                && let Some(r2) = skip_req_ws(after_surp)
            {
                rest = r2;
            }
            if let Some(rest) = rest.strip_prefix("chance")
                && let Some(rest) = skip_req_ws(rest)
                && let Some(rest) = rest.strip_prefix("to")
                && let Some(rest) = skip_req_ws(rest)
                && rest.starts_with("pierce")
            {
                if let Some(v) = parse_trailing_uint(before) {
                    return Some(v as f64);
                }
                if fallback_val > 0 && low.contains(")%") {
                    return Some(fallback_val as f64);
                }
            }
        }
        search_from = pct + 1;
    }
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find("projectiles") {
        let pos = search_from + rel;
        let after = &clean[pos + "projectiles".len()..];
        if let Some(rest) = skip_req_ws(after)
            && let Some(rest) = rest.strip_prefix("pierce")
            && let Some(rest) = skip_req_ws(rest)
        {
            if let Some(r_an) = rest.strip_prefix("an")
                && let Some(r_ws) = skip_req_ws(r_an)
                && r_ws.starts_with("additional")
            {
                return Some(100.0);
            }
            if let Some((n, r_num)) = parse_leading_uint(rest)
                && let Some(r_ws) = skip_req_ws(r_num)
                && r_ws.starts_with("additional")
            {
                return Some(100.0 * (n as f64));
            }
        }
        search_from = pos + "projectiles".len();
    }
    None
}

/// Exact zero-regex mirror of `eval_model.py` Quiver Additional Arrow/Projectile regex:
/// `(?:bow\s+attacks\s+fire\s+(?:an|\d+)\s+additional\s+(?:arrow|projectile)|fire\s+(?:an|two|\d+)\s+additional\s+(?:arrow|projectile))`.
pub(super) fn matches_quiver_additional_proj(low: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(rel) = low[search_from..].find("fire") {
        let pos = search_from + rel;
        let after = &low[pos + "fire".len()..];
        if let Some(rest) = skip_req_ws(after) {
            let after_cnt = if let Some(r) = rest.strip_prefix("an") {
                Some(r)
            } else if let Some(r) = rest.strip_prefix("two") {
                Some(r)
            } else {
                parse_leading_uint(rest).map(|(_, r)| r)
            };
            if let Some(r1) = after_cnt
                && let Some(r2) = skip_req_ws(r1)
                && let Some(r3) = r2.strip_prefix("additional")
                && let Some(r4) = skip_req_ws(r3)
                && (r4.starts_with("arrow") || r4.starts_with("projectile"))
            {
                return true;
            }
        }
        search_from = pos + "fire".len();
    }
    false
}

fn is_quiver_ulaman_proj_speed_bow_dmg(low: &str) -> bool {
    low.contains("increases and reductions to projectile speed also apply to damage with bows")
}

/// `(needle, exclude_minion, canonical_family, feature_idx)` shared by Shield classification & extra-line accumulation.
const SHIELD_PATTERNS: &[(&str, bool, &str, usize)] = &[
    ("additional physical damage reduction", true, "PhysPct", 19),
    ("of armour also applies to elemental damage", false, "SpellDmg", 18),
    ("of armour also applies to chaos damage", false, "SpellDmg", 18),
    ("increased block", false, "BowProjDmg", 21),
];

const JEWEL_PHYS_AILMENT_NEEDLES: &[&str] = &[
    "impale magnitude",
    "ailment magnitude",
    "bleed magnitude",
    "poison magnitude",
    "magnitude of ",
    "armour break",
    "global physical damage",
    "damaging ailments deal damage",
    "extract an additional impale",
];

const JEWEL_PHYS_AILMENT_GUARD: &[&str] = &[
    "impale",
    "ailment",
    "bleed",
    "poison",
    "armour break",
    "break ",
    "global physical",
];

/// `(needles, canonical_family, feature_idx)` shared by Jewel classification & extra-line accumulation.
const JEWEL_PATTERNS: &[(&[&str], &str, usize)] = &[
    (
        &[
            "curse magnitude",
            "curse duration",
            "area of effect of curses",
            "faster curse activation",
        ],
        "Good_ChaosRes",
        10,
    ),
    (
        &[
            "shock duration",
            "shock magnitude",
            "magnitude of shock",
            "chance to shock",
            "chance to ignite",
            "chance to inflict ailments",
            "ignite duration",
            "ignite magnitude",
            "flammability",
            "damage penetrates",
        ],
        "Good_Spirit",
        5,
    ),
    (
        &[
            "faster start of energy shield recharge",
            "increased energy shield recharge rate",
            "of maximum energy shield to your stun",
            "of maximum energy shield to your ailment",
            "taken recouped as",
            "taken from mana before life",
            "increased life regeneration rate",
        ],
        "FlatEV",
        1,
    ),
    (
        &[
            "increased projectile speed",
            "chance to pierce",
            "mark skills have",
        ],
        "ProjSkills",
        16,
    ),
    (
        &[
            "totem life",
            "totem damage",
            "totem placement speed",
            "totems have",
            "totems deal",
            "warcry",
            "presence area of effect",
            "from equipped shield",
            "banner skills have",
            "rage on melee hit",
        ],
        "FlatAR",
        2,
    ),
    (
        &[
            "increased block",
            "increased global defences",
            "increased global armour, evasion and energy shield",
        ],
        "BaseLocalDefences",
        0,
    ),
];

const MAX_SINGLE_RES_NEEDLES: &[&str] = &[
    "to maximum fire resistance",
    "to maximum cold resistance",
    "to maximum lightning resistance",
    "to maximum chaos resistance",
];

const SINGLE_ATTR_NEEDLES: &[&str] = &["to intelligence", "to strength", "to dexterity"];

const CRIT_MULTI_NEEDLES: &[&str] = &[
    "critical damage bonus",
    "critical spell damage bonus",
    "critical strike multiplier",
];

const INC_CRIT_CHANCE_NEEDLES: &[&str] = &[
    "increased critical hit chance",
    "increased critical strike chance",
];

fn is_jewel_generic_aoe(low: &str) -> bool {
    low.contains("increased area of effect")
        && !contains_any(low, &["curse", "presence", "warcry", "minion"])
}

fn is_jewel_phys_ailment_line(low: &str, include_inc_armour: bool) -> bool {
    (contains_any(low, JEWEL_PHYS_AILMENT_NEEDLES)
        || (include_inc_armour && low.contains("increased armour")))
        && contains_any(low, JEWEL_PHYS_AILMENT_GUARD)
}

fn mana_regen_mult(slot_id: u8) -> f64 {
    if matches!(slot_id, SLOT_WAND | SLOT_STAFF) {
        0.20
    } else if slot_id == SLOT_RING {
        0.35
    } else {
        1.0
    }
}

fn extract_skill_level_val(low: &str, fallback_val: u16) -> u16 {
    if let Some(pos) = low.find("to level of") {
        let prefix = &low[..pos];
        if let Some(plus_idx) = prefix.rfind('+') {
            let v = extract_midpoint_int(&prefix[plus_idx..]);
            if v > 0 {
                return v;
            }
        }
        let tail = prefix.trim_end();
        let start = tail
            .rfind(|c: char| !c.is_ascii_digit() && !matches!(c, '(' | ')' | '-' | '–' | '—' | '+'))
            .map_or(0, |i| i + 1);
        let v = extract_midpoint_int(&tail[start..]);
        if v > 0 {
            return v;
        }
    }
    fallback_val.max(1)
}

/// Extract the rolled value or `(lo—hi)` midpoint immediately preceding `needle` in `low`
/// (handling multi-line / zero-separator PoE2 1.0 Alloys like
/// `"+(327—427) to accuracy rating(5—8)% increased critical hit chance"` and
/// `"gain (7—11)% of elemental damage as extra cold damage(26—31)% increased cast speed"`).
fn extract_number_before(low: &str, needle: &str, fallback: u16) -> u16 {
    let Some(pos) = low.find(needle) else {
        return fallback;
    };
    let mut before = low[..pos].trim_end();
    if let Some(stripped) = before.strip_suffix("to")
        && (stripped.is_empty()
            || stripped
                .as_bytes()
                .last()
                .is_some_and(|&b| b.is_ascii_whitespace() || b == b'%'))
    {
        before = stripped.trim_end();
    }
    before = before.trim_end_matches('%').trim_end();
    let bytes = before.as_bytes();
    let mut start = bytes.len();
    if start > 0
        && bytes[start - 1] == b')'
        && let Some(open) = before[..start].rfind('(')
    {
        start = open;
    }
    while start > 0 && bytes[start - 1].is_ascii_whitespace() {
        start -= 1;
    }
    let num_end = start;
    while start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.') {
        start -= 1;
    }
    let slice = before[start..].trim();
    if slice.is_empty() || (start == num_end && !slice.starts_with('(')) {
        return fallback;
    }
    let v = extract_midpoint_int(slice);
    if v > 0 { v } else { fallback }
}

fn classify_skill_level_mod(low: &str, val: u16, slot_id: u8) -> Option<(&'static str, u16)> {
    let lvl = extract_skill_level_val(low, val);
    if low.contains("to level of all minion skills")
        || (low.contains("minion skills") && low.contains('+'))
    {
        return Some(("MinionSkills", lvl));
    }
    if is_spell_skills_line(low) || low.contains("to level of all trap skills") {
        return Some(("SpellSkills", lvl));
    }
    if low.contains("to level of all projectile skills") {
        return Some(("ProjSkills", lvl));
    }
    if low.contains("to level of all attack skills") {
        let fam = if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW) {
            "ProjSkills"
        } else {
            "MeleeSkills"
        };
        return Some((fam, lvl));
    }
    if low.contains("to level of all melee skills") {
        return Some(("MeleeSkills", lvl));
    }
    None
}

fn classify_spell_ele_dmg(low: &str, val: u16, slot_id: u8) -> (&'static str, u16) {
    if low.contains("more ") {
        if slot_id == SLOT_STAFF {
            return ("PhysPct", val);
        }
        if slot_id == SLOT_WAND {
            return ("SpellDmg", ((val as f64) * 1.5).round() as u16);
        }
    }
    ("SpellDmg", val)
}

/// Map ANY PoE2 1.0 mod text across all 54 slots to `(canonical_family_name, effective_val)`.
pub fn classify_universal_mod(
    side: u8,
    low: &str,
    raw_fam: &str,
    tier: u8,
    val: u16,
    slot_key: &str,
) -> (&'static str, u16) {
    let stripped_low = strip_poe2_markup_cow(low);
    let low: &str = if matches!(stripped_low, std::borrow::Cow::Owned(_)) {
        // Lowercase display text extracted from `[Keyword|Display Text]` if caller passed mixed case.
        // Zero allocation when `low` had no `[` markup.
        &stripped_low
    } else {
        low
    };
    let lower_owned;
    let low: &str = if low.bytes().any(|b| b.is_ascii_uppercase()) {
        lower_owned = low.to_ascii_lowercase();
        &lower_owned
    } else {
        low
    };
    let slot_id = slot_key_to_id(slot_key);
    let cat = slot_category(slot_id);

    // Shield-native PoE2 1.0 defensive affixes (28-feature parity with eval_model.py)
    if slot_id == SLOT_SHIELD {
        for &(needle, excl_minion, fam, _) in SHIELD_PATTERNS {
            if low.contains(needle) && (!excl_minion || !low.contains("minion")) {
                return (fam, val);
            }
        }
        if low.contains("maximum block chance") {
            return ("BowProjDmg", val.saturating_mul(10));
        }
    }

    // Jewel-native & cross-side PoE2 1.0 affixes (28-feature parity with eval_model.py)
    if low.contains("increased effect of prefixes") || low.contains("increased effect of suffixes") {
        return ("Desec_CB", val);
    }
    if low.contains("aura skills have") && low.contains("increased magnitude") {
        // Route Aura Magnitude (`Perfect Essence of Command` / Amulet & Jewel Desecrated) to a
        // non-CB family so it never spoofs `FAM_DESEC_CB` or triggers Chronal Sceptre hallucinations.
        return if matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
            ("BowProjDmg", ((val as f64) * 0.5).round().max(1.0) as u16)
        } else {
            ("SpellDmg", val.max(1))
        };
    }
    // Merged Trade2 secondary mod placeholder: preserve its poe2db family with val=0 so p/s counts
    // stay exact without double-counting the already-summed stat line above.
    if low.contains("merged modifier") && !raw_fam.is_empty() {
        let mapped = match raw_fam {
            "BaseLocalDefencesAndDefencePercent" => "BaseLocalDefencesAndDefencePercent",
            "DefencesPercentAndStunThreshold" => "DefencesPercentAndStunThreshold",
            "BaseLocalDefencesAndLife" => "BaseLocalDefencesAndLife",
            "BaseLocalDefencesAndMana" => "BaseLocalDefencesAndMana",
            "DefencesPercent" | "EnergyShieldPercent" => "DefencesPercent",
            "BaseLocalDefences" | "IncreasedEnergyShield" => "BaseLocalDefences",
            "IncreasedMana" => "Good_Mana",
            "IncreasedLife" => "Good_Life",
            _ => if side == 0 { "Dead_P" } else { "Dead_S" },
        };
        return (mapped, 0);
    }
    if slot_id == SLOT_JEWEL && low.contains("to maximum rage") {
        return ("MeleeSkills", val.max(1));
    }
    if !low.contains("minion") && low.contains("to all maximum resistances") {
        return ("Good_Res_T1", val.saturating_mul(60));
    }
    if !low.contains("minion") && low.contains("to all maximum elemental resistances") {
        return ("Good_Res_T1", val.saturating_mul(45));
    }
    if !low.contains("minion") && contains_any(low, MAX_SINGLE_RES_NEEDLES) {
        return ("Good_Res_T1", val.saturating_mul(15));
    }
    if low.contains("recover ") && low.contains("on kill") {
        return if slot_id == SLOT_JEWEL {
            ("CharmSlots", val.max(1))
        } else {
            ("Good_Life", val.saturating_mul(12))
        };
    }
    if slot_id == SLOT_JEWEL {
        // Route jewel Minions Crit/AS/Dmg/Util mods strictly into MinionSkills (idx 14),
        // never leaking into player crit_multi / crit_chance / attack_speed / bow_proj_dmg.
        if low.contains("minions have ") && low.contains("increased attack and cast speed") {
            return ("MinionSkills", val.saturating_mul(3));
        }
        if (low.contains("minions have ")
            && (contains_any(low, INC_CRIT_CHANCE_NEEDLES)
                || low.contains("increased critical damage bonus")))
            || low.contains("minions deal")
            || low.contains("increased minion damage")
        {
            return ("MinionSkills", val);
        }
        if is_minion_util_line(low) {
            return ("MinionSkills", (val / 2).max(1));
        }
        if low.contains("increased movement speed") && !low.contains("minion") {
            return ("MovementVelocity", val.max(1));
        }
        if is_jewel_generic_aoe(low) {
            return ("SpellDmg", val);
        }
        if is_jewel_phys_ailment_line(low, true) {
            return ("PhysPct", val);
        }
        for &(needles, fam, _) in JEWEL_PATTERNS {
            if contains_any(low, needles) {
                return (fam, val);
            }
        }
    }

    // Quiver-native PoE2 1.0 affixes (Cycle #22 28-feature parity with eval_model.py)
    if slot_id == SLOT_QUIVER {
        if let Some(qv) = parse_quiver_proj_arrow_speed(low, val) {
            return ("MovementVelocity", qv.round() as u16);
        }
        if let Some(pv) = parse_quiver_pierce(low, val) {
            return ("PhysPct", pv.round() as u16);
        }
        if matches_quiver_additional_proj(low) {
            return ("Eldra_S", 1);
        }
        if is_quiver_ulaman_proj_speed_bow_dmg(low) {
            return ("Desec_CB", 1);
        }
    }

    if side == 0 {
        if (low.contains("movement speed") && !low.contains("penalty") && !low.contains("reduced"))
            || raw_fam == "MovementVelocity"
        {
            let v = if val > 0 {
                val
            } else if tier == 1 {
                35
            } else if tier == 2 {
                30
            } else {
                25
            };
            return ("MovementVelocity", v);
        }
        if let Some(res) = classify_skill_level_mod(low, val, slot_id) {
            return res;
        }
        if is_spell_ele_dmg_line(low) && (low.contains("energy shield") || low.contains("more ")) {
            return classify_spell_ele_dmg(low, val, slot_id);
        }
        let primary = low.split(" + ").next().unwrap_or(low);
        if primary.contains("increased global armour, evasion and energy shield")
            || primary.contains("increased global defences")
        {
            return ("PctAREVES", val);
        }
        // Route hybrid local-defence prefixes across ALL CAT_ARMOUR slots (INT, DEX, STR,
        // EV/ES, AR/ES, AR/EV) so they never collapse onto `DefencesPercent` or `FlatEV`/`FlatAR`.
        if cat == CAT_ARMOUR
            && !contains_any(
                primary,
                &[
                    "recharge",
                    "spell damage",
                    "damage while",
                    "armour break",
                    "applies to",
                    "from equipped",
                ],
            )
        {
            let has_def_inc = low.contains("increased")
                && (low.contains("energy shield")
                    || low.contains("evasion")
                    || low.contains("armour"));
            if raw_fam == "BaseLocalDefencesAndDefencePercent"
                || ((low.contains("to maximum energy shield")
                    || low.contains("to evasion")
                    || low.contains("to armour"))
                    && (low.contains("increased energy shield")
                        || low.contains("increased evasion")
                        || low.contains("increased armour")))
            {
                // If PoE2 merged the `% increased ES/EV/AR` half into another prefix above this
                // mod, leaving ONLY `+flat ES/EV/AR`, do NOT stuff flat defence into `%ES`!
                let pct_val = if has_def_inc {
                    crate::poe2db::extract_pct_before_increased(low)
                        .or_else(|| {
                            low.split(" + ")
                                .find(|s| {
                                    s.contains("increased energy shield")
                                        || s.contains("increased evasion")
                                        || s.contains("increased armour")
                                })
                                .map(extract_midpoint_int)
                                .filter(|&v| v > 0)
                        })
                        .unwrap_or(0)
                } else {
                    0
                };
                return ("BaseLocalDefencesAndDefencePercent", pct_val);
            }
            let def_inc_val = if has_def_inc {
                crate::poe2db::extract_pct_before_increased(low)
                    .or_else(|| {
                        low.split(" + ")
                            .find(|s| {
                                s.contains("increased energy shield")
                                    || s.contains("increased evasion")
                                    || s.contains("increased armour")
                            })
                            .map(extract_midpoint_int)
                            .filter(|&v| v > 0)
                    })
                    .unwrap_or(val)
            } else {
                // When PoE2 merges a hybrid `%ES + Life/Mana/Stun` mod (e.g. `Pope's`) with a
                // pure `%ES` mod above it, its remaining line is ONLY `+154 to maximum Life`.
                // Returning `val = 0` prevents `projected_defences` from adding `+154% ES`!
                0
            };
            if raw_fam == "DefencesPercentAndStunThreshold"
                || (has_def_inc && low.contains("stun threshold"))
            {
                return ("DefencesPercentAndStunThreshold", def_inc_val);
            }
            if raw_fam == "BaseLocalDefencesAndLife"
                || (has_def_inc && low.contains("maximum life"))
            {
                return ("BaseLocalDefencesAndLife", def_inc_val);
            }
            if raw_fam == "BaseLocalDefencesAndMana"
                || (has_def_inc && low.contains("maximum mana"))
            {
                return ("BaseLocalDefencesAndMana", def_inc_val);
            }
        }
        if cat == CAT_ARMOUR
            && primary.contains("increased")
            && !contains_any(
                primary,
                &[
                    "recharge",
                    "spell damage",
                    "damage while",
                    "armour break",
                    "applies to",
                    "from equipped",
                ],
            )
        {
            match (
                primary.contains("armour"),
                primary.contains("evasion"),
                primary.contains("energy shield"),
            ) {
                (true, true, true) => return ("PctAREVES", val),
                (true, false, true) => return ("PctARES", val),
                (false, true, true) => return ("PctEVES", val),
                (true, true, false) => return ("PctAREV", val),
                _ => {}
            }
        }
        if primary.contains("energy shield")
            && !contains_any(primary, &["recharge", "spell damage", "damage while"])
        {
            if cat == CAT_ARMOUR {
                if raw_fam == "BaseLocalDefencesAndDefencePercent"
                    || (low.contains("to maximum energy shield")
                        && low.contains("increased energy shield"))
                {
                    let pct_val = crate::poe2db::extract_pct_before_increased(low)
                        .or_else(|| {
                            low.split(" + ")
                                .find(|s| s.contains("increased energy shield"))
                                .map(extract_midpoint_int)
                                .filter(|&v| v > 0)
                        })
                        .unwrap_or(val);
                    return ("BaseLocalDefencesAndDefencePercent", pct_val);
                }
                if low.contains("stun threshold") {
                    return ("DefencesPercentAndStunThreshold", val);
                }
                if low.contains("maximum life") && primary.contains("increased") {
                    return ("BaseLocalDefencesAndLife", val);
                }
                if low.contains("maximum mana") && primary.contains("increased") {
                    return ("BaseLocalDefencesAndMana", val);
                }
                if primary.contains("increased") {
                    return ("DefencesPercent", val);
                }
                if primary.contains("to maximum energy shield") {
                    return ("BaseLocalDefences", val);
                }
            } else if primary.contains("increased maximum energy shield") {
                return ("DefencesPercent", val);
            } else if primary.contains("increased energy shield from equipped body armour")
                || raw_fam == "MaximumEnergyShieldFromBodyArmour"
            {
                // Kurgal's Amulet Desecrated Prefix: (35-50)% increased Energy Shield from Equipped
                // Body Armour (~0.65x global % max ES equivalent since Body Armour supplies ~60% of ES).
                return (
                    "DefencesPercent",
                    (((val as f64) * 0.65).round() as u16).max(1),
                );
            } else if primary.contains("to maximum energy shield") {
                return ("BaseLocalDefences", val);
            }
        }
        if cat != CAT_ARMOUR {
            if primary.contains("increased evasion rating from equipped body armour")
                || raw_fam == "EvasionRatingFromBodyArmour"
            {
                return (
                    "PctEV",
                    (((val as f64) * 0.65).round() as u16).max(1),
                );
            }
            if primary.contains("increased armour from equipped body armour")
                || raw_fam == "BodyArmourFromBodyArmour"
            {
                return (
                    "PctAR",
                    (((val as f64) * 0.65).round() as u16).max(1),
                );
            }
        }
        if cat == CAT_ARMOUR && primary.contains("evasion") && !primary.contains("from equipped") {
            if primary.contains("increased") {
                return ("PctEV", val);
            }
            if primary.contains("to evasion") {
                return ("FlatEV", val);
            }
        }
        if cat == CAT_ARMOUR
            && (primary.contains("to armour") || primary.contains("increased armour"))
            && !contains_any(primary, &["armour break", "applies to", "from equipped"])
        {
            return if primary.contains("increased") {
                ("PctAR", val)
            } else {
                ("FlatAR", val)
            };
        }
        if !low.contains("reservation") {
            if low.contains("increased spirit") {
                return ("Good_Spirit", ((val as f64) * 1.2).round() as u16);
            }
            if low.contains("to spirit") {
                return ("Good_Spirit", val);
            }
        }
        if low.contains("to maximum life")
            && !low.contains("regen")
            && !low.contains("leech")
            && ((tier > 0 && tier <= 4) || val >= 60)
        {
            return ("Good_Life", val);
        }
        if low.contains("to maximum mana") && !low.contains("regen") && !low.contains("leech") {
            return ("Good_Mana", val);
        }
        if low.contains("increased mana regeneration rate") {
            return (
                "Good_Mana",
                ((val as f64) * mana_regen_mult(slot_id)).round() as u16,
            );
        }
        if low.contains("increased physical damage") {
            return (
                "PhysPct",
                extract_number_before(low, "increased physical damage", val),
            );
        }
        if !low.contains("minion") && !contains_any(low, &["against you", "reduced critical"]) {
            if low.contains("critical hit chance") {
                return (
                    "CritChance",
                    extract_number_before(low, "increased critical hit chance", extract_number_before(low, "critical hit chance", val)),
                );
            }
            if low.contains("critical strike chance") {
                return (
                    "CritChance",
                    extract_number_before(low, "increased critical strike chance", extract_number_before(low, "critical strike chance", val)),
                );
            }
        }
        if (low.contains("adds ")
            && low.contains("damage")
            && contains_any(low, &["physical", "fire", "cold", "lightning"]))
            || (low.contains("allies in your presence deal") && low.contains("added"))
        {
            if is_attack_weapon_slot(slot_id)
                && contains_any(low, &["fire", "cold", "lightning"])
            {
                return ("FlatEleDmg", val);
            }
            return ("FlatAtkDmg", val);
        }
        if low.contains("increased maximum mana") {
            return if slot_id == SLOT_RING {
                ("Desec_CB", val)
            } else {
                ("Desec_CB", (val.saturating_mul(25)).max(1))
            };
        }
        if low.contains("mana cost efficiency") && !low.contains("reduced") {
            return if slot_id == SLOT_RING {
                ("Eldra_S", val)
            } else {
                ("SpellDmg", ((val as f64) * 1.2).round() as u16)
            };
        }
        if slot_id == SLOT_RING
            && low.contains("increased area of effect")
            && !low.contains("minion")
        {
            return ("SpellSkills", val);
        }
        if low.contains("spell skills have ") && low.contains("increased area of effect") {
            return ("SpellDmg", val);
        }
        if is_spell_ele_dmg_line(low) {
            return ("SpellDmg", val);
        }
        if low.contains("gain ") && low.contains("damage as extra") && !low.contains("runic ward") {
            return ("SpellDmg", ((val as f64) * 1.5).round() as u16);
        }
        if is_bow_proj_minion_dmg_line(low) {
            if slot_id == SLOT_RING && low.contains("minions deal") {
                return ("BowProjDmg", (((val as f64) * 0.35).round() as u16).max(1));
            }
            return ("BowProjDmg", val);
        }
        // Crossbow & Attack-Weapon Abyssal Lord / Desecrated Prefix modifiers
        if low.contains("grenade skills have") && low.contains("cooldown use") {
            return ("BowProjDmg", val.max(1).saturating_mul(60));
        }
        if low.contains("projectiles deal") && low.contains("increased damage") {
            return ("BowProjDmg", val);
        }
        if low.contains("penetrate") && low.contains("resistance") {
            return ("BowProjDmg", val.saturating_mul(2));
        }
        if low.contains("ballista totem")
            || (is_attack_weapon_slot(slot_id)
                && low.contains("to maximum number of summoned totems"))
        {
            return ("BowProjDmg", val.max(1).saturating_mul(50));
        }
        if low.contains("increased bonuses gained from equipped quiver") {
            return ("BowProjDmg", val.saturating_mul(2));
        }
        if low.contains("chain") && low.contains("additional time") {
            return ("BowProjDmg", if val <= 5 { val.max(1).saturating_mul(45) } else { val });
        }
        if is_attack_weapon_slot(slot_id)
            && contains_any(
                low,
                &[
                    "channelling skills deal",
                    "empowered attacks deal",
                    "buried blades are in your presence",
                    "from ready stance",
                    "while you have a totem",
                    "against enemies with fully broken armour",
                ],
            )
            && low.contains("increased damage")
        {
            return ("BowProjDmg", val);
        }
        if is_minion_util_line(low) && matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
            return ("BowProjDmg", (((val as f64) * 0.5).round() as u16).max(1));
        }
        if low.contains("increased rarity of items") && ((tier > 0 && tier <= 3) || val >= 15) {
            return ("Good_Rarity", val);
        }
        return ("Dead_P", 0);
    }

    // Suffixes
    if let Some(res) = classify_skill_level_mod(low, val, slot_id) {
        return res;
    }
    // 1.0.1 Sceptre Puppet Master & Komaki bloodmark/alloy modifiers + Sanguar/Bloodbound Corrupted Essences
    if low.contains("effect of puppet master") {
        let v = extract_number_before(low, "increased effect of puppet master", val);
        return ("BowProjDmg", v.max(1));
    }
    if low.contains("maximum stacks of puppet master") {
        let v = extract_number_before(low, "maximum stacks of puppet master", val);
        return ("BowProjDmg", v.max(1).saturating_mul(10));
    }
    if low.contains("puppet master stack") || low.contains("gain a puppet master") {
        return ("BowProjDmg", val.max(1));
    }
    if low.contains("empowered spells") && low.contains("corrupted blood") {
        // 1.0.1 Essence of the Sanguar (Wand/Staff Suffix, ilvl 63) — NEVER spoof FAM_DESEC_CB!
        return ("SpellDmg", val.max(1));
    }
    if (low.contains("inflicts corrupted blood") || low.contains("inflict corrupted blood"))
        && low.contains("damage dealt")
    {
        // 1.0.1 Bloodbound Essence (Attack Weapon / Trap Suffix, ilvl 63) — NEVER spoof FAM_DESEC_CB!
        return ("BowProjDmg", val.max(1));
    }
    if low.contains("increased cooldown recovery rate for throwing traps") {
        return ("BowProjDmg", val.max(1));
    }
    if low.contains("regenerate ") && low.contains("rage per second") {
        let v = extract_number_before(low, "rage per second", val);
        return ("BowProjDmg", v.max(1).saturating_mul(12));
    }
    if !low.contains("reservation") {
        if low.contains("increased spirit") {
            let v = extract_number_before(low, "increased spirit", val);
            return ("Good_Spirit", ((v as f64) * 1.2).round() as u16);
        }
        if low.contains("to spirit") {
            return ("Good_Spirit", extract_number_before(low, "to spirit", val));
        }
    }
    if low.contains("minions have ") {
        let is_ring = slot_id == SLOT_RING;
        if low.contains("increased attack and cast speed") {
            let mult = if is_ring { 0.2 } else { 1.0 };
            return ("AttackSpeed", (((val as f64) * mult).round() as u16).max(1));
        }
        if contains_any(low, INC_CRIT_CHANCE_NEEDLES) {
            let mult = if is_ring { 0.2 } else { 0.7 };
            return ("CritChance", (((val as f64) * mult).round() as u16).max(1));
        }
        if low.contains("increased critical damage bonus") {
            let mult = if is_ring { 0.2 } else { 0.8 };
            return ("CritMulti", (((val as f64) * mult).round() as u16).max(1));
        }
    }
    if low.contains("mana cost efficiency") && !low.contains("reduced") {
        // Mana Cost Efficiency (`Perfect Essence of Alacrity` / Kurgal Desecrated) is a utility
        // mana-cost stat — NEVER `More Spell Damage` on Focus/Wand (which inflated `Woe Emblem`)!
        return if slot_id == SLOT_RING {
            ("Eldra_S", val)
        } else {
            ("Good_Mana", ((val as f64) * 1.5).round() as u16)
        };
    }
    if slot_id == SLOT_RING
        && low.contains("increased area of effect")
        && !low.contains("minion")
    {
        return ("SpellSkills", val);
    }
    if low.contains("increased mana regeneration rate") {
        return (
            "Good_Mana",
            ((val as f64) * mana_regen_mult(slot_id)).round() as u16,
        );
    }
    if is_minion_util_line(low) && matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
        return ("BowProjDmg", (((val as f64) * 0.5).round() as u16).max(1));
    }
    if low.contains("charm slot") {
        return ("CharmSlots", val.max(1));
    }
    if low.contains("increased cast speed") {
        return (
            "CastSpeed",
            extract_number_before(low, "increased cast speed", val),
        );
    }
    if low.contains("increased trap throwing speed") {
        return (
            "CastSpeed",
            extract_number_before(low, "increased trap throwing speed", val),
        );
    }
    let first_part = low.split(" + ").next().unwrap_or(low);
    if first_part.contains("increased attack speed")
        && !contains_any(first_part, &["companion", "runic ward"])
    {
        return ("AttackSpeed", val);
    }
    if !low.contains("minion") && !contains_any(low, &["against you", "reduced critical"]) {
        if low.contains("critical hit chance") {
            return (
                "CritChance",
                extract_number_before(
                    low,
                    "increased critical hit chance",
                    extract_number_before(low, "critical hit chance", val),
                ),
            );
        }
        if low.contains("critical strike chance") {
            return (
                "CritChance",
                extract_number_before(
                    low,
                    "increased critical strike chance",
                    extract_number_before(low, "critical strike chance", val),
                ),
            );
        }
        if contains_any(low, CRIT_MULTI_NEEDLES) {
            return ("CritMulti", val);
        }
    }
    if low.contains("increased physical damage")
        && !low.contains("take ")
        && !low.contains("taken")
    {
        return (
            "PhysPct",
            extract_number_before(low, "increased physical damage", val),
        );
    }
    if !contains_any(low, &["minion", "enemies", "penetrates"]) {
        if contains_any(
            low,
            &[
                "fire and chaos resistance",
                "cold and chaos resistance",
                "lightning and chaos resistance",
            ],
        ) {
            return ("Desec_S", if val > 0 { val } else { 15 });
        }
        if low.contains("all elemental resistances") {
            let v3 = val.saturating_mul(3);
            if (tier > 0 && tier <= 4) || val >= 12 {
                return ("AllEleRes", v3);
            }
            return ("Dead_S", 0);
        }
        if contains_any(
            low,
            &["fire resistance", "cold resistance", "lightning resistance"],
        ) {
            if low.contains("and chaos resistance") {
                return ("Desec_S", if val > 0 { val } else { 15 });
            }
            if (tier > 0 && tier <= 2) || val >= 36 {
                return ("Good_Res_T1", if val > 0 { val } else { 40 });
            }
            if (tier > 0 && tier <= 6) || val >= 15 {
                return ("Good_Res", if val > 0 { val } else { 25 });
            }
            return ("Dead_S", 0);
        }
        if low.contains("chaos resistance") {
            if (tier > 0 && tier <= 4) || val >= 15 {
                return ("Good_ChaosRes", val);
            }
            return ("Dead_S", 0);
        }
    }
    if low.contains("to all attributes") {
        return if (tier > 0 && tier <= 3) || val >= 12 {
            ("Good_Int", ((val as f64) * 2.5).round() as u16)
        } else {
            ("Dead_S", 0)
        };
    }
    if contains_any(low, SINGLE_ATTR_NEEDLES) {
        return if (tier > 0 && tier <= 3) || val >= 22 {
            ("Good_Int", if val > 0 { val } else { 28 })
        } else {
            ("Dead_S", 0)
        };
    }
    if low.contains("increased rarity of items") && ((tier > 0 && tier <= 3) || val >= 15) {
        return ("Good_Rarity", val);
    }
    if low.contains("increased energy shield recharge rate")
        || low.contains("faster start of energy shield recharge")
    {
        return ("ESRecharge", val);
    }
    if is_spell_ele_dmg_line(low) {
        return classify_spell_ele_dmg(low, val, slot_id);
    }
    if is_bow_proj_minion_dmg_line(low) {
        return ("BowProjDmg", val);
    }
    // Crossbow & Attack-Weapon Abyssal Lord / Desecrated Suffix modifiers
    if low.contains("grenades have") && low.contains("activate a second time") {
        return ("BowProjDmg", val.saturating_mul(3));
    }
    if low.contains("increased reload speed")
        || (low.contains("reload") && low.contains("immediate"))
    {
        return ("BowProjDmg", val);
    }
    if low.contains("attacks chain") || (low.contains("chain") && low.contains("additional time")) {
        return ("BowProjDmg", if val <= 5 { val.max(1).saturating_mul(45) } else { val });
    }
    if low.contains("fire") && low.contains("additional projectile") {
        return ("BowProjDmg", val.saturating_mul(3));
    }
    if is_attack_weapon_slot(slot_id) && low.contains("chance to pierce") {
        return ("BowProjDmg", val);
    }
    ("Dead_S", 0)
}


// ---------------------------------------------------------------------------
// ParsedItem -> (CraftState, ItemMeta)
// ---------------------------------------------------------------------------

/// Convert one `ParsedMod` into its exact `ModToken` (matching `craft_search.py::_parsed_mod_to_token`).
pub fn parsed_mod_to_token(
    m: &ParsedMod,
    slot_key: &str,
    extra_fams: &mut HashMap<String, u8>,
) -> ModToken {
    let clean_text = strip_poe2_markup_cow(&m.text);
    let low = clean_text.to_ascii_lowercase();
    let side: u8 = if m.side == "prefix" { 0 } else { 1 };
    let mut val = extract_midpoint_int(&clean_text);
    let mut fm_veiled = false;
    let is_bloodmark_or_forgemark = contains_any(
        &low,
        &[
            "bloodmarked",
            "forgemark",
            "undying hide",
            "incurable hide",
            "scarlet hide",
            "eternal gold",
            "auric gold",
            "vermilion gold",
            "sovereign iron",
            "sanguine iron",
            "crimson iron",
            "raw bloodstone",
        ],
    );
    let veiled = !is_bloodmark_or_forgemark
        && ((low.contains("desecrated") && (low.contains("suffix") || low.contains("prefix")))
            || low.contains("veiled prefix")
            || low.contains("veiled suffix")
            || low.contains("veiled modifier")
            || low.contains("unrevealed")
            || m.name.eq_ignore_ascii_case("of the veil"));

    let (fam_name, ilvl): (String, u8) = if veiled {
        let name_low = m.name.to_ascii_lowercase();
        let vfam = if name_low.contains("ulaman") || low.contains("ulaman") {
            "Lord_Ulaman_Veil"
        } else if name_low.contains("amanamu") || low.contains("amanamu") {
            "Lord_Amanamu_Veil"
        } else if name_low.contains("kurgal") || low.contains("kurgal") {
            "Lord_Kurgal_Veil"
        } else if side == 0 {
            "Desec_Veil_P"
        } else {
            "Desec_Veil"
        };
        (vfam.to_string(), 65)
    } else if low.contains("bloodmarked by sevira") {
        fm_veiled = true;
        ("Sevira_Veil".to_string(), 65)
    } else if contains_any(
        &low,
        &[
            "bloodmarked by eldra",
            "bloodmarked by rithva",
            "bloodmarked by komaki",
            "bloodmarked",
        ],
    ) {
        fm_veiled = true;
        ("Eldra_Veil".to_string(), 65)
    } else if contains_any(
        &low,
        &[
            "perfect forgemark",
            "eternal gold",
            "sovereign iron",
            "undying hide",
        ],
    ) {
        fm_veiled = true;
        ("Hide50_Veil".to_string(), 50)
    } else if contains_any(
        &low,
        &["scarlet hide", "vermilion gold", "crimson iron"],
    ) {
        fm_veiled = true;
        ("Hide1_Veil".to_string(), 1)
    } else if contains_any(
        &low,
        &[
            "forgemark",
            "incurable hide",
            "auric gold",
            "sanguine iron",
            "raw bloodstone",
        ],
    ) {
        fm_veiled = true;
        ("Hide35_Veil".to_string(), 35)
    } else if low.contains("effect of socketed augment") {
        let eff_v = if val > 0 { val } else { 60 };
        val = eff_v;
        let eff_ilvl = if m.ilvl > 0 {
            m.ilvl
        } else if eff_v <= 35 {
            65
        } else {
            1
        };
        ("Horror".to_string(), eff_ilvl)
    } else if low.contains("melee splash")
        || low.contains("to maximum quality")
        || low.contains("maximum quality is 40%")
        || (slot_key_to_id(slot_key) == SLOT_STAFF && low.contains("additional crafted modifier"))
    {
        val = if low.contains("maximum quality") {
            if val > 0 { val } else { 20 }
        } else {
            1
        };
        ("CraftedChase".to_string(), 1)
    } else if low.contains("cannot be frozen") {
        val = 2;
        ("Eldra_S".to_string(), 65)
    } else if low.contains("immune to chill") {
        val = 1;
        ("Eldra_S".to_string(), 65)
    } else if low.contains("skill reservation efficiency")
        || low.contains("reservation efficiency of skills")
        || low.contains("increased bonuses gained from left equipped ring")
        || low.contains("increased bonuses gained from right equipped ring")
        || m.family.eq_ignore_ascii_case("RingBonuses")
        || low.contains("mage's legacy")
        || m.family.eq_ignore_ascii_case("MagesLegacy")
        || low.contains("critical strikes have culling strike")
        || low.contains("strikes deal splash damage")
        || low.contains("sand disks are vampiric")
        || low.contains("maximum life as extra maximum energy shield")
        || (matches!(slot_key_to_id(slot_key), SLOT_FOCUS | SLOT_SHIELD)
            && (low.contains("reduced critical damage bonus")
                || low.contains("increased cooldown recovery rate")
                || (low.contains("maximum number of summoned totems")
                    && !low.contains("which cast")
                    && !low.contains("which use"))
                || (low.contains("maximum block chance") && (!m.desecrated || m.fractured))))
    {
        val = 2;
        ("Eldra_S".to_string(), 65)
    } else if low.contains("mana cost efficiency") && !low.contains("reduced") {
        // NOTE: `(18–20)% increased Mana Cost Efficiency` on Focus / Wand / Helmet / etc. is
        // `Perfect Essence of Alacrity` (~0.1c) or a Kurgal Desecrated suffix — NEVER a
        // `Bloodvial of Eldra`! Mapping it to `Eldra_S` previously caused every 1c Focus to
        // spoof a 3d–10d Eldra Focus on `Perfect Essence of Alacrity`.
        if slot_key_to_id(slot_key) == SLOT_RING {
            ("Eldra_S".to_string(), if m.ilvl > 0 { m.ilvl } else { 65 })
        } else {
            val = ((val as f64) * 0.8).round().max(1.0) as u16;
            ("SpellDmg".to_string(), if m.ilvl > 0 { m.ilvl } else { 50 })
        }
    } else if slot_key_to_id(slot_key) == SLOT_RING
        && low.contains("increased area of effect")
        && !low.contains("minion")
    {
        ("SpellSkills".to_string(), if m.ilvl > 0 { m.ilvl } else { 50 })
    } else if low.contains("grants skill: decompose") {
        ("Eldra_Decomp".to_string(), 65)
    } else if low.contains("grants skill:") && !is_non_explicit_granted_skill(&low) {
        if slot_key_to_id(slot_key) == SLOT_BODY {
            val = 0;
            ("Eldra_Decomp".to_string(), 65)
        } else {
            val = 0;
            ("Eldra_S".to_string(), 65)
        }
    } else if low.contains("increased maximum mana") {
        ("Desec_CB".to_string(), 65)
    } else if contains_any(
        &low,
        &[
            "corrupted blood cannot be inflicted",
            "spirit reservation efficiency",
            "onslaught",
            "unholy might",
        ],
    ) {
        val = 0;
        ("Desec_CB".to_string(), 65)
    } else {
        let (cfam, cval) = classify_universal_mod(side, &low, &m.family, m.tier, val, slot_key);
        val = cval;
        let final_fam = if cfam == "Dead_P"
            && !m.family.is_empty()
            && m.family != "Dead_P"
            && m.family != "Dead_S"
            && matches!(
                slot_key,
                "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Focus"
            ) {
            m.family.clone()
        } else {
            cfam.to_string()
        };
        let eff_ilvl = if m.ilvl > 0 {
            m.ilvl
        } else if m.tier >= 8 {
            1
        } else {
            50
        };
        (final_fam, eff_ilvl)
    };

    let fam_id = if let Some(id) = family_name_to_id(&fam_name) {
        id
    } else if side == 0 {
        if let Some(&existing) = extra_fams.get(&fam_name) {
            existing
        } else {
            let next_id = 61usize + extra_fams.len();
            if next_id <= 63 {
                let id = next_id as u8;
                extra_fams.insert(fam_name, id);
                id
            } else {
                FAM_DEAD_P
            }
        }
    } else {
        FAM_DEAD_S
    };

    let mut flags = 0u8;
    if m.fractured {
        flags |= FLG_FRAC;
    }
    if m.crafted || fam_id == FAM_HORROR || fam_id == FAM_CRAFTED_CHASE {
        flags |= FLG_CRAFTED;
    }
    if m.desecrated || veiled {
        flags |= FLG_DESEC;
    }
    if veiled {
        flags |= FLG_VEILED;
    }
    if fm_veiled {
        flags |= FLG_FM_VEILED;
    }

    ModToken::new(
        side,
        fam_id,
        m.tier.min(15),
        ilvl.min(127),
        val.min(1023),
        flags,
    )
}

fn extract_stat_f64(text: &str) -> f64 {
    let clean = strip_paren_ranges(text);
    if let Some(v) = extract_first_f64(&clean) {
        v
    } else {
        extract_midpoint_int(text) as f64
    }
}

/// `(needle, excludes, feature_idx, mult)` for independent additive signals in [`accumulate_extra_line`].
const EXTRA_SIMPLE_RULES: &[(&str, &[&str], usize, f64)] = &[
    ("to level of all minion skills", &[], 14, 1.0),
    ("to level of all projectile skills", &[], 16, 1.0),
    ("to all attributes", &[], 11, 2.5),
    ("to maximum life", &["regen", "leech"], 3, 1.0),
    ("to maximum mana", &["regen", "leech"], 4, 1.0),
    ("to spirit", &["reservation"], 5, 1.0),
    ("increased spirit", &["reservation"], 5, 1.2),
    ("increased rarity of items", &[], 12, 1.0),
    ("increased cast speed", &[], 7, 1.0),
    ("increased attack speed", &["companion", "runic ward"], 8, 1.0),
    ("increased physical damage", &[], 19, 1.0),
    ("increased maximum energy shield", &[], 0, 1.0),
];

/// Accumulate `eval_model.py`-identical 28-feature signals from a single raw mod line
/// (implicits, non-Bonded runes, overflow >6 explicit mods, and merged 2-line hybrid secondaries).
fn accumulate_extra_line(
    line: &str,
    slot_id: u8,
    is_rune: bool,
    extra: &mut [f64; crate::gbdt::N_FEATURES],
    charm_base: &mut u8,
) {
    let clean_line = strip_poe2_markup_cow(line);
    let low = clean_line.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with("bonded:") {
        return;
    }
    let v = extract_stat_f64(&clean_line);

    if contains_any(
        &low,
        &[
            "effect of socketed augment",
            "melee splash",
            "to maximum quality",
            "maximum quality is 40%",
        ],
    ) || (slot_id == SLOT_STAFF && low.contains("additional crafted modifier"))
    {
        extra[25] = 1.0;
    }
    if (contains_any(
        &low,
        &[
            "cannot be frozen",
            "immune to chill",
            "skill reservation efficiency",
            "reservation efficiency of skills",
            "increased bonuses gained from left equipped ring",
            "increased bonuses gained from right equipped ring",
            "mage's legacy",
            "critical strikes have culling strike",
            "strikes deal splash damage",
            "sand disks are vampiric",
            "maximum life as extra maximum energy shield",
        ],
    ) || (matches!(slot_id, SLOT_FOCUS | SLOT_SHIELD)
        && (low.contains("reduced critical damage bonus")
            || low.contains("increased cooldown recovery rate")
            || (low.contains("maximum number of summoned totems") && !low.contains("which cast"))
            || low.contains("maximum block chance")))
        || (slot_id != SLOT_BODY
            && low.contains("grants skill:")
            && !is_non_explicit_granted_skill(&low)))
        && !low.contains("decompose")
    {
        extra[26] = 1.0;
    }
    if low.contains("increased global armour, evasion and energy shield")
        || low.contains("increased global defences")
    {
        extra[0] += v;
        extra[1] += v;
        extra[2] += v;
    }
    if contains_any(
        &low,
        &[
            "corrupted blood cannot be inflicted",
            "spirit reservation efficiency",
            "onslaught",
            "unholy might",
        ],
    ) {
        extra[27] = 1.0;
    }
    if low.contains("increased maximum mana") {
        if slot_id == SLOT_RING && v > 0.0 {
            extra[13] += v;
        } else {
            extra[27] = 1.0;
        }
    }
    if low.contains("mana cost efficiency") && !low.contains("reduced") && v > 0.0 {
        if slot_id == SLOT_RING {
            extra[19] += v;
        } else {
            extra[18] += 0.8 * v;
        }
    }
    if low.contains("increased mana regeneration rate") && v > 0.0 {
        extra[4] += mana_regen_mult(slot_id) * v;
    }
    if low.contains("spell skills have ") && low.contains("increased area of effect") && v > 0.0 {
        extra[if slot_id == SLOT_RING { 15 } else { 18 }] += v;
    } else if slot_id == SLOT_RING
        && !low.contains("minion")
        && low.contains("increased area of effect")
        && v > 0.0
    {
        extra[15] += v;
    }

    if v > 0.0 {
        for &(needle, excludes, feat_idx, mult) in EXTRA_SIMPLE_RULES {
            if low.contains(needle) && !contains_any(&low, excludes) {
                extra[feat_idx] += mult * v;
            }
        }
        if contains_any(&low, SINGLE_ATTR_NEEDLES) {
            extra[11] += v;
        }
        if is_spell_skills_line(&low) || low.contains("to level of all trap skills") {
            let mut lv = v;
            if matches!(slot_id, SLOT_WAND | SLOT_STAFF) && is_rune {
                lv *= 0.5;
            } else if slot_id == SLOT_STAFF && low.contains("to level of all spell skills") {
                lv += 1.5;
            }
            extra[15] += lv;
        }
        if low.contains("to level of all melee skills")
            || low.contains("to level of all attack skills")
        {
            let idx = if matches!(slot_id, SLOT_BOW | SLOT_CROSSBOW)
                && low.contains("attack skills")
            {
                16
            } else {
                17
            };
            extra[idx] += v;
        }

        // Resistances (exclude minion-only resistances)
        if !low.contains("minion") {
            if low.contains("to all maximum resistances") {
                extra[9] += 60.0 * v;
            } else if low.contains("to all maximum elemental resistances") {
                extra[9] += 45.0 * v;
            } else if contains_any(&low, MAX_SINGLE_RES_NEEDLES) {
                extra[9] += 15.0 * v;
            } else if low.contains("to all elemental resistances") {
                extra[9] += 3.0 * v;
            } else if contains_any(
                &low,
                &[
                    "to fire and chaos resistance",
                    "to cold and chaos resistance",
                    "to lightning and chaos resistance",
                ],
            ) {
                extra[9] += v;
                extra[10] += v;
            } else if contains_any(
                &low,
                &[
                    "to fire resistance",
                    "to cold resistance",
                    "to lightning resistance",
                ],
            ) {
                extra[9] += v;
            } else if low.contains("to chaos resistance") {
                extra[10] += v;
            }
        }

        // Charms & Movement Speed
        if low.contains("has ") && low.contains("charm slot") {
            let cv = (v.round() as u8).min(10);
            if cv > *charm_base {
                *charm_base = cv;
            }
        } else if low.contains("charm slot") && low.contains('+') {
            extra[13] += v;
        }
        if low.contains("increased movement speed") && !low.contains("minion") && v > extra[6] {
            extra[6] = v;
        }

        // Spell / Extra / Minion / Bow-Proj / Crit
        if is_spell_ele_dmg_line(&low) && !(matches!(slot_id, SLOT_WAND | SLOT_STAFF) && is_rune) {
            if slot_id == SLOT_STAFF && low.contains("more ") {
                extra[19] += v;
            } else if slot_id == SLOT_WAND && low.contains("more ") {
                extra[18] += 1.5 * v;
            } else {
                extra[18] += v;
            }
        }
        if low.contains("gain ")
            && low.contains("damage as extra")
            && !low.contains("runic ward")
            && !(slot_id == SLOT_STAFF && is_rune)
        {
            extra[18] += 1.5 * v;
        }
        if low.contains("minions have ") && low.contains("increased attack and cast speed") {
            if slot_id == SLOT_JEWEL {
                extra[14] += 3.0 * v;
            } else {
                extra[8] += if slot_id == SLOT_RING { 0.2 * v } else { v };
            }
        } else if low.contains("minions have ") && contains_any(&low, INC_CRIT_CHANCE_NEEDLES) {
            if slot_id == SLOT_JEWEL {
                extra[14] += v;
            } else {
                extra[22] += if slot_id == SLOT_RING { 0.2 * v } else { 0.7 * v };
            }
        } else if low.contains("minions have ") && low.contains("increased critical damage bonus") {
            if slot_id == SLOT_JEWEL {
                extra[14] += v;
            } else {
                extra[23] += if slot_id == SLOT_RING { 0.2 * v } else { 0.8 * v };
            }
        } else if low.contains("minions deal") && low.contains("increased damage") {
            if slot_id == SLOT_JEWEL {
                extra[14] += v;
            } else {
                extra[21] += if slot_id == SLOT_RING { 0.35 * v } else { v };
            }
        } else if is_minion_util_line(&low) && matches!(slot_id, SLOT_SCEPTRE | SLOT_JEWEL) {
            if slot_id == SLOT_JEWEL {
                extra[14] += ((v as i32 / 2).max(1)) as f64;
            } else {
                extra[21] += 0.5 * v;
            }
        } else if !(low.contains("allies in your presence deal") && low.contains("added"))
            && is_bow_proj_minion_dmg_line(&low)
        {
            extra[if slot_id == SLOT_JEWEL && low.contains("minion") { 14 } else { 21 }] += v;
        }
        if !low.contains("minion") && !contains_any(&low, &["against you", "reduced critical"]) {
            if contains_any(&low, INC_CRIT_CHANCE_NEEDLES) {
                extra[22] += v;
            }
            if contains_any(&low, CRIT_MULTI_NEEDLES) {
                extra[23] += v;
            }
        }

        // Cross-side / Shield / Jewel specials
        if low.contains("increased effect of prefixes")
            || low.contains("increased effect of suffixes")
        {
            extra[27] = 1.0;
            extra[18] += 0.5 * v;
        }
        if slot_id == SLOT_JEWEL && low.contains("to maximum rage") {
            extra[17] += v;
        }
        if low.contains("recover ") && low.contains("on kill") {
            if slot_id == SLOT_JEWEL {
                extra[13] += v;
            } else {
                extra[3] += 12.0 * v;
            }
        }
        if slot_id == SLOT_SHIELD {
            for &(needle, excl_minion, _, feat_idx) in SHIELD_PATTERNS {
                if low.contains(needle) && (!excl_minion || !low.contains("minion")) {
                    extra[feat_idx] += v;
                }
            }
        }
        if slot_id == SLOT_JEWEL {
            if is_jewel_generic_aoe(&low) {
                extra[18] += v;
            }
            if is_jewel_phys_ailment_line(&low, false) {
                extra[19] += v;
            }
            for &(needles, _, feat_idx) in JEWEL_PATTERNS {
                if contains_any(&low, needles) {
                    extra[feat_idx] += v;
                }
            }
        }
    }

    if let Some(mid) = extract_added_range_midpoint_f64(&low)
        && ((low.contains("adds ")
            && contains_any(&low, &["physical", "fire", "cold", "lightning"])
            && low.contains("damage"))
            || (low.contains("allies in your presence deal") && low.contains("added")))
    {
        extra[20] += mid;
    }
    if slot_id == SLOT_QUIVER {
        if let Some(qv) = parse_quiver_proj_arrow_speed(&low, 0) {
            extra[6] += qv;
        }
        if let Some(pv) = parse_quiver_pierce(&low, 0) {
            extra[19] += pv;
        }
        if matches_quiver_additional_proj(&low) {
            extra[26] = 1.0;
        }
        if is_quiver_ulaman_proj_speed_bow_dmg(&low) {
            extra[27] = 1.0;
        }
    }
}

/// Build the solver's `CraftState` and `ItemMeta` from a `ParsedItem`.
pub fn state_from_parsed(it: &ParsedItem) -> (CraftState, ItemMeta) {
    let slot_id = slot_key_to_id(&it.slot_key);
    let cat = slot_category(slot_id);
    let mut extra_fams: HashMap<String, u8> = HashMap::new();
    let kept = it.mods.len().min(6);
    let mut toks: Vec<ModToken> = Vec::with_capacity(kept);
    let mut extra_bonus = [0.0f64; crate::gbdt::N_FEATURES];
    let mut charm_slots = it.charm_slots;

    let mut parsed_es_flat = 0i32;
    let mut parsed_es_inc = 0i32;
    let mut parsed_ev_flat = 0i32;
    let mut parsed_ev_inc = 0i32;
    let mut parsed_ar_flat = 0i32;
    let mut parsed_ar_inc = 0i32;
    let mut extra_flat_es = 0i32;
    let mut extra_flat_ev = 0i32;
    let mut extra_flat_ar = 0i32;
    let mut extra_inc_es = 0i32;
    let mut extra_inc_ev = 0i32;
    let mut extra_inc_ar = 0i32;
    let mut parsed_phys_pct = 0i32;
    let mut parsed_flat_phys = 0i32;
    let mut parsed_flat_ele = 0i32;
    let mut parsed_atk_speed = 0i32;

    // Only keep up to 6 mods in CraftState AND only back-compute weapon/armour bases from kept mods
    // so dropped (>6) mods are never subtracted from base DPS/APS/defences.
    for m in it.mods.iter().take(kept) {
        let mut tok = parsed_mod_to_token(m, &it.slot_key, &mut extra_fams);
        let ml = m.text.to_ascii_lowercase();
        let first_ml = ml.split(" + ").next().unwrap_or(&ml);
        // Apply `Ctrl+Alt+C` Catalyst quality header (`— 60% Increased`) when PoE2 displays
        // unscaled base roll values on the body line (exact PoE2 floor rounding).
        if m.quality_inc_pct > 0
            && tok.val > 0
            && tok.fam != FAM_CRAFTED_CHASE
            && tok.fam != FAM_HORROR
        {
            let q_scale = 1.0 + (m.quality_inc_pct as f64) * 0.01;
            if slot_id == SLOT_RING
                && ((tok.fam == FAM_BOW_PROJ_DMG && first_ml.contains("minions deal"))
                    || (tok.fam == FAM_ATK_SPEED
                        && first_ml.contains("minions have ")
                        && first_ml.contains("attack and cast speed"))
                    || (matches!(tok.fam, FAM_CRIT_CHANCE | FAM_CRIT_MULTI)
                        && first_ml.contains("minions have ")))
            {
                let scaled_raw = (extract_stat_f64(&m.text) * q_scale).floor();
                let factor = if tok.fam == FAM_BOW_PROJ_DMG { 0.35 } else { 0.20 };
                tok.val = (scaled_raw * factor).round().clamp(1.0, 1023.0) as u16;
            } else if tok.fam == FAM_ALL_RES {
                let per_ele = ((tok.val as f64) / 3.0 * q_scale).floor();
                tok.val = (per_ele * 3.0).clamp(0.0, 1023.0) as u16;
            } else {
                tok.val = ((tok.val as f64) * q_scale).floor().clamp(0.0, 1023.0) as u16;
            }
        }
        if tok.side == 0 {
            match tok.fam {
                FAM_FLAT_ES => parsed_es_flat += tok.val as i32,
                FAM_PCT_ES => parsed_es_inc += tok.val as i32,
                FAM_HYB_STUN | FAM_HYB_LIFE | FAM_HYB_MANA => {
                    let ml = m.text.to_ascii_lowercase();
                    let has_es = ml.contains("energy shield");
                    let has_ev = ml.contains("evasion");
                    let has_ar = ml.contains("armour");
                    if tok.val > 0 {
                        if !has_es && !has_ev && !has_ar {
                            parsed_es_inc += tok.val as i32;
                        } else {
                            if has_es {
                                parsed_es_inc += tok.val as i32;
                            }
                            if has_ev {
                                parsed_ev_inc += tok.val as i32;
                            }
                            if has_ar {
                                parsed_ar_inc += tok.val as i32;
                            }
                        }
                    } else if !has_es && !has_ev && !has_ar {
                        // Merged hybrid mod whose `%ES/EV/AR` was already folded into another prefix
                        // above it: preserve its remaining `+Life` / `+Mana` stat into `extra_bonus`.
                        let sv = extract_stat_f64(&m.text);
                        if sv > 0.0 {
                            if ml.contains("to maximum life") && !ml.contains("regen") {
                                extra_bonus[3] += sv;
                            } else if ml.contains("to maximum mana") && !ml.contains("regen") {
                                extra_bonus[4] += sv;
                            }
                        }
                    }
                }
                FAM_HYB_ES_FLAT => {
                    let ml = m.text.to_ascii_lowercase();
                    let has_es = ml.contains("energy shield") || it.energy_shield > 0;
                    let has_ev = ml.contains("evasion") || it.evasion > 0;
                    let has_ar = ml.contains("armour") || it.armour > 0;
                    if has_es {
                        let obs_flat = m
                            .text
                            .split(" + ")
                            .find(|s| {
                                let sl = s.to_ascii_lowercase();
                                sl.contains("to maximum energy shield") && !sl.contains("increased")
                            })
                            .map(extract_midpoint_int)
                            .unwrap_or(0) as i32;
                        let est_flat = if has_ev || has_ar {
                            (((tok.val as u32) * 35 + 50) / 100) as i32
                        } else {
                            hybrid_es_flat_from_pct(tok.val)
                        };
                        parsed_es_inc += tok.val as i32;
                        parsed_es_flat += obs_flat;
                        extra_flat_es += obs_flat - est_flat;
                    }
                    if has_ev {
                        let obs_flat = m
                            .text
                            .split(" + ")
                            .find(|s| {
                                let sl = s.to_ascii_lowercase();
                                sl.contains("to evasion") && !sl.contains("increased")
                            })
                            .map(extract_midpoint_int)
                            .unwrap_or(0) as i32;
                        let est_flat = if has_es || has_ar {
                            (((tok.val as u32) * 110 + 50) / 100) as i32
                        } else {
                            (((tok.val as u32) * 195 + 50) / 100) as i32
                        };
                        parsed_ev_inc += tok.val as i32;
                        parsed_ev_flat += obs_flat;
                        extra_flat_ev += obs_flat - est_flat;
                    }
                    if has_ar {
                        let obs_flat = m
                            .text
                            .split(" + ")
                            .find(|s| {
                                let sl = s.to_ascii_lowercase();
                                sl.contains("to armour") && !sl.contains("increased")
                            })
                            .map(extract_midpoint_int)
                            .unwrap_or(0) as i32;
                        let est_flat = if has_es || has_ev {
                            (((tok.val as u32) * 115 + 50) / 100) as i32
                        } else {
                            (((tok.val as u32) * 210 + 50) / 100) as i32
                        };
                        parsed_ar_inc += tok.val as i32;
                        parsed_ar_flat += obs_flat;
                        extra_flat_ar += obs_flat - est_flat;
                    }
                }
                FAM_FLAT_EV => parsed_ev_flat += tok.val as i32,
                FAM_PCT_EV => parsed_ev_inc += tok.val as i32,
                FAM_FLAT_AR => parsed_ar_flat += tok.val as i32,
                FAM_PCT_AR => parsed_ar_inc += tok.val as i32,
                FAM_PCT_AR_ES => {
                    parsed_ar_inc += tok.val as i32;
                    parsed_es_inc += tok.val as i32;
                }
                FAM_PCT_EV_ES => {
                    parsed_ev_inc += tok.val as i32;
                    parsed_es_inc += tok.val as i32;
                }
                FAM_PCT_AR_EV => {
                    parsed_ar_inc += tok.val as i32;
                    parsed_ev_inc += tok.val as i32;
                }
                FAM_PCT_AR_EV_ES => {
                    parsed_ar_inc += tok.val as i32;
                    parsed_ev_inc += tok.val as i32;
                    parsed_es_inc += tok.val as i32;
                }
                FAM_PHYS_PCT => parsed_phys_pct += tok.val as i32,
                FAM_FLAT_ATK => parsed_flat_phys += tok.val as i32,
                FAM_FLAT_ELE => parsed_flat_ele += tok.val as i32,
                _ => {}
            }
        } else if tok.fam == FAM_ATK_SPEED {
            parsed_atk_speed += tok.val as i32;
        }

        // Staff/Wand/Ring/Sceptre & flat-damage exact f64 fractional adjustments on kept mods
        let scaled_stat_f64 = |txt: &str| -> f64 {
            let v = extract_stat_f64(txt);
            if m.quality_inc_pct > 0 {
                (v * (1.0 + (m.quality_inc_pct as f64) * 0.01)).floor()
            } else {
                v
            }
        };
        if slot_id == SLOT_STAFF
            && tok.fam == FAM_SPELL_LVL
            && ml.contains("to level of all spell skills")
        {
            extra_bonus[15] += 1.5;
        }
        if slot_id == SLOT_WAND
            && tok.fam == FAM_SPELL_DMG
            && ml.contains("more ")
            && is_spell_ele_dmg_line(&ml)
        {
            let raw_v = scaled_stat_f64(&m.text);
            extra_bonus[18] += 1.5 * raw_v - (tok.val as f64);
        }
        if matches!(tok.fam, FAM_FLAT_ATK | FAM_FLAT_ELE)
            && let Some(mid_f64) = extract_added_range_midpoint_f64(first_ml)
        {
            let eff_mid = if m.quality_inc_pct > 0 {
                (mid_f64 * (1.0 + (m.quality_inc_pct as f64) * 0.01)).floor()
            } else {
                mid_f64
            };
            extra_bonus[20] += eff_mid - (tok.val as f64);
        }
        if slot_id == SLOT_RING {
            if tok.fam == FAM_BOW_PROJ_DMG && first_ml.contains("minions deal") {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[21] += 0.35 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_ATK_SPEED
                && first_ml.contains("minions have ")
                && first_ml.contains("attack and cast speed")
            {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[8] += 0.20 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_CRIT_CHANCE && first_ml.contains("minions have ") {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[22] += 0.20 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_CRIT_MULTI && first_ml.contains("minions have ") {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[23] += 0.20 * raw_v - (tok.val as f64);
            }
        } else if slot_id != SLOT_JEWEL {
            if tok.fam == FAM_CRIT_CHANCE && first_ml.contains("minions have ") {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[22] += 0.70 * raw_v - (tok.val as f64);
            } else if tok.fam == FAM_CRIT_MULTI && first_ml.contains("minions have ") {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[23] += 0.80 * raw_v - (tok.val as f64);
            } else if slot_id == SLOT_SCEPTRE
                && tok.fam == FAM_BOW_PROJ_DMG
                && is_minion_util_line(first_ml)
            {
                let raw_v = scaled_stat_f64(&m.text);
                extra_bonus[21] += 0.50 * raw_v - (tok.val as f64);
            }
        }

        // Secondary lines of merged 2/3-line hybrid mods (e.g. "+40 to maximum Life", "+35 to maximum Mana",
        // flat hybrid armour/evasion/ES prefixes like "+69 to Evasion Rating + +23 to maximum Energy Shield",
        // or 3-line Body Armour hybrids like "+45 to Armour + +14 to maximum ES + 41% increased Armour and ES")
        if m.text.contains(" + ") {
            for sub in m.text.split(" + ").skip(1) {
                if cat == CAT_ARMOUR && tok.side == 0 {
                    let sl = sub.to_ascii_lowercase();
                    let valid_def = !sl.contains("recharge")
                        && !sl.contains("spell damage")
                        && !sl.contains("damage while")
                        && !sl.contains("from equipped")
                        && !sl.contains("armour break")
                        && !sl.contains("applies to");
                    if valid_def {
                        if !sl.contains("increased") {
                            if sl.contains("to maximum energy shield") && tok.fam != FAM_HYB_ES_FLAT
                            {
                                let sv = extract_midpoint_int(sub) as i32;
                                extra_flat_es += sv;
                                parsed_es_flat += sv;
                            } else if sl.contains("to evasion") && tok.fam != FAM_HYB_ES_FLAT {
                                let sv = extract_midpoint_int(sub) as i32;
                                extra_flat_ev += sv;
                                parsed_ev_flat += sv;
                            } else if sl.contains("to armour") && tok.fam != FAM_HYB_ES_FLAT {
                                let sv = extract_midpoint_int(sub) as i32;
                                extra_flat_ar += sv;
                                parsed_ar_flat += sv;
                            }
                        } else if tok.fam != FAM_HYB_ES_FLAT {
                            let sv = extract_midpoint_int(sub) as i32;
                            if sv > 0 {
                                if sl.contains("energy shield") {
                                    extra_inc_es += sv;
                                    parsed_es_inc += sv;
                                }
                                if sl.contains("evasion") {
                                    extra_inc_ev += sv;
                                    parsed_ev_inc += sv;
                                }
                                if sl.contains("armour") {
                                    extra_inc_ar += sv;
                                    parsed_ar_inc += sv;
                                }
                            }
                        }
                    }
                }
                let sl_extra = sub.to_ascii_lowercase();
                let already_primary = (tok.fam == FAM_CAST_SPEED
                    && sl_extra.contains("increased cast speed"))
                    || (tok.fam == FAM_ATK_SPEED && sl_extra.contains("increased attack speed"))
                    || (tok.fam == FAM_CRIT_CHANCE && sl_extra.contains("critical hit chance"))
                    || (tok.fam == FAM_CRIT_MULTI
                        && sl_extra.contains("critical")
                        && sl_extra.contains("bonus"));
                if !already_primary {
                    accumulate_extra_line(sub, slot_id, false, &mut extra_bonus, &mut charm_slots);
                }
            }
        }

        toks.push(tok);
    }

    // Overflow (>6) explicit modifiers (e.g., `Can have 1 additional Crafted Modifier` 7-mod items)
    let mut extra_ele_extra_dmg = 0.0f64;
    for m in it.mods.iter().skip(kept) {
        for sub in m.text.split(" + ") {
            let sl = sub.to_ascii_lowercase();
            if sl.contains("gain ")
                && sl.contains("damage as extra")
                && contains_any(&sl, &["as extra fire", "as extra cold", "as extra lightning"])
            {
                extra_ele_extra_dmg += 1.5 * extract_stat_f64(sub);
            }
            accumulate_extra_line(sub, slot_id, false, &mut extra_bonus, &mut charm_slots);
        }
    }

    // All implicit modifiers (without consuming explicit crafting slots)
    for imp in &it.implicits {
        accumulate_extra_line(imp, slot_id, false, &mut extra_bonus, &mut charm_slots);
    }

    // All non-Bonded rune modifiers on non-armour, non-attack-weapon slots (matching eval_model.py#L108-L122)
    if cat != CAT_ARMOUR && !is_attack_weapon_slot(slot_id) {
        for rn in &it.runes {
            let rl = rn.to_ascii_lowercase();
            if slot_id != SLOT_STAFF
                && rl.contains("gain ")
                && rl.contains("damage as extra")
                && contains_any(&rl, &["as extra fire", "as extra cold", "as extra lightning"])
            {
                extra_ele_extra_dmg += 1.5 * extract_stat_f64(rn);
            }
            accumulate_extra_line(rn, slot_id, true, &mut extra_bonus, &mut charm_slots);
        }
    }

    // Anti-synergy parity: Chaos-only spell wands/staves don't scale well with Extra Ele / Spell Crit
    if matches!(slot_id, SLOT_WAND | SLOT_STAFF) {
        let all_lines = it
            .mods
            .iter()
            .map(|m| m.text.as_str())
            .chain(it.implicits.iter().map(String::as_str))
            .chain(it.runes.iter().map(String::as_str));
        let mut has_chaos_sp = false;
        let mut has_other_sp = false;
        for line in all_lines {
            let low = line.to_ascii_lowercase();
            if low.contains("chaos spell") {
                has_chaos_sp = true;
            }
            if is_non_chaos_spell_skills_line(&low) {
                has_other_sp = true;
            }
        }
        if has_chaos_sp && !has_other_sp {
            for (tk, raw_m) in toks.iter_mut().zip(it.mods.iter().take(kept)) {
                let ml = raw_m.text.to_ascii_lowercase();
                if tk.fam == FAM_SPELL_LVL {
                    tk.val = (((tk.val as f64) * 0.75).round() as u16).max(1);
                } else if tk.fam == FAM_SPELL_DMG
                    && contains_any(&ml, &["as extra fire", "as extra cold", "as extra lightning"])
                {
                    tk.val = (((tk.val as f64) * 0.20).round() as u16).max(1);
                } else if tk.fam == FAM_CRIT_CHANCE {
                    tk.val = (((tk.val as f64) * 0.50).round() as u16).max(1);
                }
            }
            if extra_bonus[15] > 0.0 {
                extra_bonus[15] *= 0.75;
            }
            if extra_ele_extra_dmg > 0.0 {
                extra_bonus[18] -= 0.80 * extra_ele_extra_dmg;
            }
            if extra_bonus[22] > 0.0 {
                extra_bonus[22] *= 0.50;
            }
        }
    }

    // Attack weapon base damage/APS back-computation vs Armour base ES/EV/AR
    let base_spec = crate::base_items::lookup_base(&it.base_type);
    let mut base_phys_avg_dmg = 0.0f64;
    let mut base_ele_avg_dmg = 0.0f64;
    let mut base_aps = 0.0f64;
    let mut weapon_rune_phys_inc = 0i32;

    let (base_es, base_ev, base_ar) = if is_attack_weapon_slot(slot_id) {
        weapon_rune_phys_inc = it.rune_phys_inc;
        base_aps = if it.weapon_aps > 0.0 {
            it.weapon_aps / (1.0 + (parsed_atk_speed as f64) * 0.01)
        } else if let Some(s) = base_spec.filter(|s| s.aps > 0.0) {
            s.aps
        } else {
            0.0
        };
        let root_q_mult = 1.0 + (it.quality as f64) * 0.01;
        let root_phys_inc = parsed_phys_pct + it.rune_phys_inc;
        base_phys_avg_dmg = if it.weapon_phys_avg > 0.0 {
            let unscaled =
                it.weapon_phys_avg / (root_q_mult * (1.0 + (root_phys_inc as f64) * 0.01));
            (unscaled - (parsed_flat_phys as f64)).max(0.0)
        } else if let Some(s) = base_spec.filter(|s| s.phys_min > 0.0 || s.phys_max > 0.0) {
            0.5 * (s.phys_min + s.phys_max)
        } else {
            0.0
        };
        base_ele_avg_dmg = if it.weapon_ele_avg > 0.0 {
            (it.weapon_ele_avg - (parsed_flat_ele as f64)).max(0.0)
        } else {
            0.0
        };
        if it.total_dps > 0.0 {
            (
                it.total_dps.round() as i32,
                it.phys_dps.round() as i32,
                it.ele_dps.round() as i32,
            )
        } else {
            (0, 0, 0)
        }
    } else {
        let q_mult = 1.0 + (it.quality as f64) * 0.01;
        let total_es_inc = parsed_es_inc + it.rune_es_inc;
        let total_ev_inc = parsed_ev_inc + it.rune_ev_inc;
        let total_ar_inc = parsed_ar_inc + it.rune_ar_inc;

        let es = if let Some(b) = base_spec
            .filter(|s| s.es > 0.0)
            .map(|s| s.es.round() as i32)
        {
            b
        } else if it.energy_shield > 0
            && it.quality == 0
            && parsed_es_flat == 0
            && total_es_inc == 0
        {
            it.energy_shield
        } else if it.energy_shield > 0 {
            let est = ((it.energy_shield as f64)
                / (q_mult * (1.0 + (total_es_inc as f64) * 0.01))
                - (parsed_es_flat as f64))
                .round() as i32;
            est.max(20)
        } else {
            0
        };

        let ev = if let Some(b) = base_spec
            .filter(|s| s.ev > 0.0)
            .map(|s| s.ev.round() as i32)
        {
            b
        } else if it.evasion > 0
            && it.quality == 0
            && parsed_ev_flat == 0
            && total_ev_inc == 0
        {
            it.evasion
        } else if it.evasion > 0 {
            let est = ((it.evasion as f64) / (q_mult * (1.0 + (total_ev_inc as f64) * 0.01))
                - (parsed_ev_flat as f64))
                .round() as i32;
            est.max(20)
        } else {
            0
        };

        let ar = if let Some(b) = base_spec
            .filter(|s| s.ar > 0.0)
            .map(|s| s.ar.round() as i32)
        {
            b
        } else if it.armour > 0
            && it.quality == 0
            && parsed_ar_flat == 0
            && total_ar_inc == 0
        {
            it.armour
        } else if it.armour > 0 {
            let est = ((it.armour as f64) / (q_mult * (1.0 + (total_ar_inc as f64) * 0.01))
                - (parsed_ar_flat as f64))
                .round() as i32;
            est.max(20)
        } else {
            0
        };
        (es, ev, ar)
    };

    let (actual_es, actual_ev, actual_ar) = if is_attack_weapon_slot(slot_id) {
        if it.weapon_aps > 0.0
            && (it.weapon_phys_avg > 0.0 || it.weapon_ele_avg > 0.0 || it.weapon_chaos_avg > 0.0)
        {
            let pdps = it.weapon_phys_avg * it.weapon_aps;
            let edps = it.weapon_ele_avg * it.weapon_aps;
            let cdps = it.weapon_chaos_avg * it.weapon_aps;
            (pdps + edps + cdps, pdps, edps)
        } else {
            (it.total_dps, it.phys_dps, it.ele_dps)
        }
    } else {
        (it.energy_shield as f64, it.evasion as f64, it.armour as f64)
    };
    let actual_sockets = it.sockets;
    let actual_quality = it.quality;

    let bt_trimmed = it.base_type.trim();
    let is_breach_ring = bt_trimmed.eq_ignore_ascii_case("breach ring");
    let has_max_quality_40 = is_breach_ring
        || (slot_id == SLOT_RING
            && (it.quality >= 40
                || it.mods.iter().any(|m| {
                    let ml = m.text.to_ascii_lowercase();
                    ml.contains("to maximum quality") || ml.contains("maximum quality is 40%")
                })));
    let is_mnemonic_ring = bt_trimmed.eq_ignore_ascii_case("mnemonic ring")
        || bt_trimmed.eq_ignore_ascii_case("unset ring");

    let mut packed: Vec<u64> = toks.iter().map(|t| t.pack()).collect();
    let mut root_mod_fam_hashes = [(0u64, 0u64); 6];
    let mut root_mod_minion_scores = [(0u64, 0.0f32); 6];
    let mut root_mod_minion_stats = [(MINION_KIND_NONE, 0.0f32); 6];
    let mut has_melee_splash = false;
    let mut flask_util_score = 0.0f32;
    for (idx, (&p_tok, m)) in packed.iter().zip(it.mods.iter().take(kept)).enumerate().take(6) {
        let h = crate::state::fnv1a_lower_hash(&m.family);
        if h != 0 {
            root_mod_fam_hashes[idx] = (p_tok, h);
        }
        let ml = m.text.to_ascii_lowercase();
        let mv_raw = extract_stat_f64(&m.text);
        let mv = if m.quality_inc_pct > 0 {
            (mv_raw * (1.0 + (m.quality_inc_pct as f64) * 0.01)).floor() as f32
        } else {
            mv_raw as f32
        };
        if ml.contains("melee splash") {
            has_melee_splash = true;
            root_mod_minion_scores[idx] = (p_tok, 55.0);
            root_mod_minion_stats[idx] = (MINION_KIND_OTHER, 1.0);
        } else {
            let mscore = compute_mod_minion_score(&ml, mv);
            if mscore > 0.0 {
                root_mod_minion_scores[idx] = (p_tok, mscore);
                root_mod_minion_stats[idx] = (classify_mod_minion_kind(&ml), mv);
            }
        }
        if slot_id == SLOT_BELT {
            flask_util_score += compute_belt_flask_score(&ml, mv);
        }
    }
    if slot_id == SLOT_BELT {
        for imp in &it.implicits {
            let il = imp.to_ascii_lowercase();
            let iv = extract_stat_f64(imp) as f32;
            flask_util_score += compute_belt_flask_score(&il, iv) * 0.6;
        }
    }
    let rarity_id = match it.rarity.trim().to_ascii_lowercase().as_str() {
        "normal" => RARITY_NORMAL,
        "magic" => RARITY_MAGIC,
        "unique" => RARITY_UNIQUE,
        _ => RARITY_RARE,
    };
    // When PoE2 merges a hybrid `%ES/EV/AR + Life/Mana/Stun` prefix (e.g. `Pope's`) into a
    // pure `%ES` prefix above it (e.g. `Unassailable`), `Unassailable` displays the combined
    // `%ES` (e.g. `134%`) while `Pope's` displays only `+154 Life` (`val == 0`).
    // Split the excess back onto the hybrid token so root `projected_es` stays identical
    // (`96% + 38% = 134%`) while removing/hiding `Pope's` honestly loses its `~38%` ES!
    if slot_category(slot_id) == CAT_ARMOUR {
        let max_single_pct: u16 = if slot_id == SLOT_BODY { 110 } else { 100 };
        let pct_idx = packed
            .iter()
            .position(|&m| mod_side(m) == 0 && mod_fam(m) == FAM_PCT_ES && mod_val(m) > max_single_pct);
        let hyb_idx = packed.iter().position(|&m| {
            mod_side(m) == 0
                && matches!(mod_fam(m), FAM_HYB_LIFE | FAM_HYB_MANA | FAM_HYB_STUN)
                && mod_val(m) == 0
        });
        if let (Some(pi), Some(hi)) = (pct_idx, hyb_idx) {
            let pm = packed[pi];
            let hm = packed[hi];
            let total_pct = mod_val(pm);
            let hyb_share = total_pct
                .saturating_sub(max_single_pct)
                .clamp(24, 42)
                .min(total_pct.saturating_sub(20));
            let new_pct = total_pct.saturating_sub(hyb_share);
            packed[pi] = pack_mod(
                mod_side(pm),
                mod_fam(pm),
                mod_tier(pm),
                mod_ilvl(pm),
                new_pct,
                mod_flags(pm),
            );
            packed[hi] = pack_mod(
                mod_side(hm),
                mod_fam(hm),
                mod_tier(hm),
                mod_ilvl(hm),
                hyb_share,
                mod_flags(hm),
            );
        }
    }
    let state = CraftState::from_slice(&packed).with_rarity(rarity_id);
    let corrupted = it.corrupted || rarity_id == RARITY_UNIQUE;

    let quality = if corrupted {
        it.quality
    } else {
        it.quality.max(if has_max_quality_40 { 40 } else { 20 })
    };
    let sockets = if corrupted
        || matches!(cat, CAT_JEWELLERY | CAT_QUIVER | CAT_JEWEL)
        || slot_id == SLOT_SCEPTRE
    {
        it.sockets
    } else {
        it.sockets.max(1)
    };

    let mut dynamic_mods = [(0u16, 0.0f32); 16];
    let mut dynamic_mod_origins = [(0u8, 0u8, 0u16); 16];
    let dyn_len = if !it.dynamic_mod_entries.is_empty() {
        // Count kept root mods sharing `(side, fam)` so multi-element mods (e.g. T2 Fire + T5 Cold)
        // disambiguate cleanly by `val` when one is removed during Expectimax.
        let mut side_fam_counts: HashMap<(u8, u8), u8> = HashMap::new();
        for tk in &toks {
            *side_fam_counts.entry((tk.side, tk.fam)).or_insert(0) += 1;
        }
        let mut grouped: HashMap<((u8, u8, u16), u16), f64> = HashMap::new();
        for &(src_idx, fi, val) in &it.dynamic_mod_entries {
            if !val.is_finite() || val == 0.0 {
                continue;
            }
            let origin = if src_idx >= 0 && (src_idx as usize) < toks.len() {
                let tk = toks[src_idx as usize];
                let dup_bit = if side_fam_counts.get(&(tk.side, tk.fam)).copied().unwrap_or(0) > 1 {
                    0x8000u16
                } else {
                    0u16
                };
                (
                    if tk.side == 0 { 1u8 } else { 2u8 },
                    tk.fam,
                    (tk.val & 0x3FF) | dup_bit,
                )
            } else {
                (0u8, 0u8, 0u16)
            };
            *grouped.entry((origin, fi)).or_insert(0.0) += val as f64;
        }
        let mut rows: Vec<(u16, (u8, u8, u16), f32)> = grouped
            .into_iter()
            .filter(|(_, v)| v.is_finite() && *v != 0.0)
            .map(|((origin, fi), v)| (fi, origin, v as f32))
            .collect();
        rows.sort_by_key(|&(fi, origin, _)| (fi, origin));
        let n_take = rows.len().min(16);
        for (idx, &(fi, origin, val)) in rows.iter().take(n_take).enumerate() {
            dynamic_mods[idx] = (fi, val);
            dynamic_mod_origins[idx] = origin;
        }
        n_take
    } else {
        let n_take = it.dynamic_mods.len().min(16);
        dynamic_mods[..n_take].copy_from_slice(&it.dynamic_mods[..n_take]);
        n_take
    };

    let has_astrids_rune = it
        .runes
        .iter()
        .any(|r| r.to_ascii_lowercase().contains("additional crafted modifier"));
    let has_extra_crafted_cap = has_astrids_rune
        || it
            .mods
            .iter()
            .any(|m| m.text.to_ascii_lowercase().contains("additional crafted modifier"));
    let crafted_mod_cap = if has_extra_crafted_cap { 2 } else { 1 };
    let astrids_rune_sockets = u8::from(has_astrids_rune);

    // Parse implicit Prefix/Suffix modifier cap adjustments (e.g. Lament Amulet `-1 Prefix Modifier allowed`)
    let (def_max_p, def_max_s) = slot_max_ps(slot_id);
    let (eff_max_p, eff_max_s) = implicit_max_ps(slot_id, &it.implicits);
    let max_p_override = if eff_max_p != def_max_p { eff_max_p } else { 0 };
    let max_s_override = if eff_max_s != def_max_s { eff_max_s } else { 0 };

    // Track explicit non-crafted single-element Fire/Cold/Lightning resistances for PoE2 1.0 Fluxes:
    // bits 0..=2 = Fire/Cold/Lightning present; bits 4..=6 = unfractured Fire/Cold/Lightning present.
    let mut explicit_ele_mask = 0u8;
    for m in &it.mods {
        if m.crafted {
            continue;
        }
        let low = m.text.to_ascii_lowercase();
        if low.contains("minion") || !low.contains("resistance") || low.contains("maximum ") {
            continue;
        }
        let unfrac = !m.fractured && !m.desecrated && !low.contains("veiled");
        let is_all = low.contains("all elemental resistance");
        if is_all {
            explicit_ele_mask |= 0b0000_0111;
            continue;
        }
        let has_fire = low.contains("fire resistance") || low.contains("fire and ");
        let has_cold = low.contains("cold resistance") || low.contains("cold and ");
        let has_light = low.contains("lightning resistance") || low.contains("lightning and ");
        if has_fire {
            explicit_ele_mask |= 1 << 0;
            if unfrac && !low.contains("chaos") {
                explicit_ele_mask |= 1 << 4;
            }
        }
        if has_cold {
            explicit_ele_mask |= 1 << 1;
            if unfrac && !low.contains("chaos") {
                explicit_ele_mask |= 1 << 5;
            }
        }
        if has_light {
            explicit_ele_mask |= 1 << 2;
            if unfrac && !low.contains("chaos") {
                explicit_ele_mask |= 1 << 6;
            }
        }
    }

    let meta = ItemMeta {
        slot_id,
        base_es,
        base_ev,
        base_ar,
        ilvl: it.ilvl,
        sockets,
        quality,
        charm_slots,
        corrupted,
        is_breach_ring,
        is_mnemonic_ring,
        base_phys_avg_dmg,
        base_ele_avg_dmg,
        base_aps,
        weapon_rune_phys_inc,
        actual_es,
        actual_ev,
        actual_ar,
        actual_sockets,
        actual_quality,
        extra_bonus,
        extra_flat_es,
        extra_flat_ev,
        extra_flat_ar,
        extra_inc_es,
        extra_inc_ev,
        extra_inc_ar,
        astrids_rune_sockets,
        slot_key_idx: slot_key_to_canonical_idx(&it.slot_key),
        filled_rune_sockets: it.filled_rune_sockets,
        filled_iron_rune_sockets: it.filled_iron_rune_sockets,
        dynamic_mods,
        dynamic_mod_origins,
        dynamic_mods_len: dyn_len as u8,
        slot_n_features: it
            .slot_n_features
            .max(crate::gbdt::N_BASE_FEATURES as u16),
        fractured_item: it.fractured_item,
        crafted_mod_cap,
        explicit_ele_mask,
        actual_rune_es_inc: it.rune_es_inc,
        max_p_override,
        max_s_override,
        sceptre_base_tier: if slot_id == SLOT_SCEPTRE {
            sceptre_base_tier_from_name(bt_trimmed)
        } else {
            0
        },
        root_mod_fam_hashes,
        root_mod_minion_scores,
        root_mod_minion_stats,
        has_melee_splash,
        flask_util_score,
    };
    (state, meta)
}

/// Classify a lowercased modifier line into its `MINION_KIND_*` bucket for exact unscaled
/// root-stat preservation on [`ItemMeta::root_mod_minion_stats`].
pub fn classify_mod_minion_kind(low: &str) -> u8 {
    if low.contains("melee splash") {
        return MINION_KIND_OTHER;
    }
    if low.contains("minions have ") {
        if low.contains("critical hit chance") || low.contains("critical strike chance") {
            return MINION_KIND_CRIT_CHANCE;
        }
        if low.contains("critical damage bonus") || low.contains("critical strike multiplier") {
            return MINION_KIND_CRIT_DAMAGE;
        }
        if low.contains("attack and cast speed") {
            return MINION_KIND_SPEED;
        }
        if low.contains("maximum life") {
            return MINION_KIND_LIFE;
        }
        if low.contains("to all elemental resistances") {
            return MINION_KIND_ALL_RES;
        }
        if low.contains("area of effect") {
            return MINION_KIND_OTHER;
        }
    }
    if (low.contains("minions deal") && low.contains("increased damage"))
        || low.contains("increased minion damage")
    {
        if low.contains("if you've") || low.contains("recently") {
            return MINION_KIND_OTHER;
        }
        return MINION_KIND_DMG;
    }
    if low.contains("offering skills have ") && low.contains("duration") {
        return MINION_KIND_OTHER;
    }
    MINION_KIND_NONE
}

/// Unscaled Minion modifier score for Belt / Ring / Amulet LiveSurface stratification & valuation.
/// Must stay 1:1 with `poe2_merchant::live_surface::parse_trade2_surface_entry`.
pub fn compute_mod_minion_score(low: &str, v: f32) -> f32 {
    if low.contains("melee splash") {
        return 55.0;
    }
    if v <= 0.0 {
        return 0.0;
    }
    if low.contains("minions have ") {
        if low.contains("critical hit chance") || low.contains("critical strike chance") {
            return v * 2.2;
        }
        if low.contains("critical damage bonus") || low.contains("critical strike multiplier") {
            return v * 2.8;
        }
        if low.contains("to all elemental resistances") {
            return v * 1.6;
        }
        if low.contains("maximum life") {
            return v * 1.6;
        }
        if low.contains("area of effect") {
            return v * 1.8;
        }
        if low.contains("attack and cast speed") {
            return v * 8.5;
        }
    }
    if low.contains("offering skills have ") && low.contains("duration") {
        return v * 0.9;
    }
    if (low.contains("minions deal") && low.contains("increased damage"))
        || low.contains("increased minion damage")
    {
        if low.contains("if you've") || low.contains("recently") {
            return v * 1.2;
        }
        return v * 2.4;
    }
    0.0
}

/// Belt Flask / Charm utility score (Life/Mana recovery rate, Flask charges gained/used, Charm duration).
pub fn compute_belt_flask_score(low: &str, v: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    if (low.contains("flask")
        && (low.contains("recovery rate")
            || low.contains("charges gained")
            || low.contains("charges used")
            || low.contains("life recovery")
            || low.contains("mana recovery")))
        || (low.contains("charm") && (low.contains("duration") || low.contains("charges")))
    {
        return v * 0.6;
    }
    0.0
}

