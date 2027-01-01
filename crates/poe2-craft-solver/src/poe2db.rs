//! Pure-Rust `poe2db_1_0.json` loader, modifier metadata lookup, and exact PoE2 1.0 weighted pool builder.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::draw::shares_group;
use crate::estimates::HIDDEN_WEIGHT;
use crate::parser::{classify_universal_mod, extract_midpoint_int};
use crate::solver::{
    CAT_TAG_ATTACK, CAT_TAG_ATTR, CAT_TAG_CASTER, CAT_TAG_CHAOS, CAT_TAG_COLD, CAT_TAG_DEFENCES,
    CAT_TAG_FIRE, CAT_TAG_LIFE, CAT_TAG_LIGHTNING, CAT_TAG_MANA, CAT_TAG_MINION, CAT_TAG_PHYS,
    CAT_TAG_SPEED,
    CycleEssenceEntry, EssenceEntry, ModPools, PoolEntry, SlotCapabilities,
};
use crate::state::*;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModTier {
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default = "default_true")]
    pub weight_known: bool,
    /// Optional per-tier `Mods.datc64` `ImplicitTags` (present on multi-tag families such as
    /// Amulet `IncreaseSocketedGemLevel` and Wand/Staff elemental `+Spell`). When `Some`,
    /// overrides family-level `tags` verbatim (including `Some([])` for unscalable Projectile/Trap skills).
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(default)]
    pub name: String,
    /// Precomputed normalized template (`normalize_mod_template(&text)`), built once on load.
    #[serde(skip)]
    pub(crate) norm_text: String,
    /// Precomputed subladder tier rank (`1..=15`), built once on load.
    #[serde(skip)]
    pub(crate) tier_rank: u8,
    /// Precomputed primary `(lo, hi)` roll range (`parse_tier_first_range(&text)`), built once on load.
    #[serde(skip)]
    pub(crate) first_range: Option<(f64, f64)>,
}

impl ModTier {
    /// Precomputed subladder tier rank (`1..=15`, where `1` is T1).
    #[inline]
    pub fn tier_rank(&self) -> u8 {
        self.tier_rank
    }

    /// Precomputed primary `(lo, hi)` numeric roll range (`parse_tier_first_range(&text)`).
    #[inline]
    pub fn first_range(&self) -> Option<(f64, f64)> {
        self.first_range
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModFamily {
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tiers: Vec<ModTier>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DesecratedMod {
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub weight_known: bool,
    #[serde(default)]
    pub lord: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(default)]
    pub family: String,
    #[serde(skip)]
    pub(crate) norm_text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BloodmarkMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub weight_known: bool,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(skip)]
    pub(crate) norm_text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EssenceMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub is_alloy: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(skip)]
    pub(crate) norm_text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BreachMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub pool: String,
    #[serde(default)]
    pub family: String,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(skip)]
    pub(crate) norm_text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SlotModDb {
    #[serde(default)]
    pub prefix: Vec<ModFamily>,
    #[serde(default)]
    pub suffix: Vec<ModFamily>,
    #[serde(default)]
    pub desecrated_prefix: Vec<DesecratedMod>,
    #[serde(default)]
    pub desecrated_suffix: Vec<DesecratedMod>,
    #[serde(default)]
    pub bloodmark: Vec<BloodmarkMod>,
    #[serde(default)]
    pub essence: Vec<EssenceMod>,
    #[serde(default)]
    pub perfect_essence: Vec<EssenceMod>,
    #[serde(default)]
    pub breach: Vec<BreachMod>,
    /// Precomputed set of multi-line/hybrid normalized templates in this slot for O(1) rejection
    /// in `match_hybrid_pair_template` and `match_hybrid_triple_template`.
    #[serde(skip)]
    pub(crate) hybrid_templates: HashSet<String>,
    /// Precomputed O(1) template index mapping `norm_text -> Vec<(fam_idx, tier_idx)>` for prefix/suffix.
    #[serde(skip)]
    pub(crate) prefix_by_norm: HashMap<String, Vec<(usize, usize)>>,
    #[serde(skip)]
    pub(crate) suffix_by_norm: HashMap<String, Vec<(usize, usize)>>,
}

/// True when a raw `poe2db_1_0.json` modifier template represents >= 2 clipboard lines:
/// either explicit `\n` / `" + "` separators, or a zero-separator glued clause boundary
/// (`Shield+(33—39)`, `Mana+1`, `Cold Damage(26—31)%`, `DamageMinions`, `BlockingYou`, etc.).
fn is_multi_clause_mod_template(text: &str) -> bool {
    if text.contains('\n') || text.contains(" + ") {
        return true;
    }
    let bytes = text.as_bytes();
    for i in 1..bytes.len() {
        let prev = bytes[i - 1];
        let cur = bytes[i];
        // Glued `word+(range)` or `word+digit` (e.g. `Shield+(33—39)`, `Mana+1`)
        if prev.is_ascii_alphabetic()
            && cur == b'+'
            && bytes.get(i + 1).is_some_and(|&n| n == b'(' || n.is_ascii_digit())
        {
            return true;
        }
        // Glued `word(digit` (e.g. `Cold Damage(26—31)%`, `Accuracy Rating(5—8)%`)
        if prev.is_ascii_alphabetic()
            && cur == b'('
            && bytes.get(i + 1).is_some_and(|&n| n.is_ascii_digit())
        {
            return true;
        }
        // Glued `lowercaseUppercase` or `)/%Uppercase` (e.g. `DamageMinions`, `BlockingYou`)
        if (prev.is_ascii_lowercase() || prev == b')' || prev == b'%') && cur.is_ascii_uppercase() {
            return true;
        }
    }
    false
}

impl SlotModDb {
    /// Precompute normalized templates, tier ranks, and the multi-line hybrid template set once on
    /// load so hot-path parsing & lookup never re-allocates or re-sorts static `poe2db` tables.
    pub(crate) fn build_caches(&mut self) {
        self.hybrid_templates.clear();
        self.prefix_by_norm.clear();
        self.suffix_by_norm.clear();
        for (is_prefix, fams) in [(true, &mut self.prefix), (false, &mut self.suffix)] {
            let norm_idx = if is_prefix {
                &mut self.prefix_by_norm
            } else {
                &mut self.suffix_by_norm
            };
            for (fam_idx, fam) in fams.iter_mut().enumerate() {
                let mut subladders: BTreeMap<String, Vec<usize>> = BTreeMap::new();
                for (idx, t) in fam.tiers.iter_mut().enumerate() {
                    t.norm_text = normalize_mod_template(&t.text);
                    t.first_range = parse_tier_first_range(&t.text);
                    if !t.norm_text.is_empty() {
                        norm_idx
                            .entry(t.norm_text.clone())
                            .or_default()
                            .push((fam_idx, idx));
                        if is_multi_clause_mod_template(&t.text) {
                            self.hybrid_templates.insert(t.norm_text.clone());
                        }
                    }
                    subladders
                        .entry(mod_subladder_key(&t.text))
                        .or_default()
                        .push(idx);
                }
                for mut idxs in subladders.into_values() {
                    idxs.sort_by(|&a, &b| {
                        let ta = &fam.tiers[a];
                        let tb = &fam.tiers[b];
                        tb.ilvl
                            .cmp(&ta.ilvl)
                            .then_with(|| tb.weight.cmp(&ta.weight))
                            .then_with(|| ta.text.cmp(&tb.text))
                            .then_with(|| ta.name.cmp(&tb.name))
                    });
                    for (rank, idx) in idxs.into_iter().enumerate() {
                        fam.tiers[idx].tier_rank = (rank + 1).min(15) as u8;
                    }
                }
            }
        }
        for d in self
            .desecrated_prefix
            .iter_mut()
            .chain(self.desecrated_suffix.iter_mut())
        {
            d.norm_text = normalize_mod_template(&d.text);
            if !d.norm_text.is_empty() && is_multi_clause_mod_template(&d.text) {
                self.hybrid_templates.insert(d.norm_text.clone());
            }
        }
        for bm in &mut self.bloodmark {
            bm.norm_text = normalize_mod_template(&bm.text);
            if !bm.norm_text.is_empty() && is_multi_clause_mod_template(&bm.text) {
                self.hybrid_templates.insert(bm.norm_text.clone());
            }
        }
        for e in self.essence.iter_mut().chain(self.perfect_essence.iter_mut()) {
            e.norm_text = normalize_mod_template(&e.text);
            if !e.norm_text.is_empty() && is_multi_clause_mod_template(&e.text) {
                self.hybrid_templates.insert(e.norm_text.clone());
            }
        }
        for br in &mut self.breach {
            br.norm_text = normalize_mod_template(&br.text);
        }
    }

    /// Pure data-driven `max_tier` check when a modifier's literal template did not match a core
    /// tier template (`resolved_tier == 0`, e.g. `Lesser/Greater Essence of Enhancement`'s
    /// tri-defence wording vs single-defence `DefencesPercent`, or `Essence of the Infinite` vs
    /// `Dexterity`, or `Perfect Essence of Battle` vs `IncreaseSocketedGemLevel`).
    ///
    /// - If `family` has **no** core tiers on `side` in this slot (Essence-exclusive families such
    ///   as `SoulCore` / `Essence of Horror` or `LocalMaximumQuality` / `Essence of the Breach`),
    ///   returns `true`.
    /// - If `family` **has** core tiers on `side` with `tier_rank() <= max_tier`:
    ///   - Compares `mod_text`'s primary numeric max roll against the minimum `lo` roll across
    ///     those core tiers; returns `false` if `mod_hi < core_min_lo`.
    ///   - If `mod_text` has no numeric roll while core tiers do (or neither has a numeric roll)
    ///     and `mod_ilvl < core_min_ilvl`, returns `false`.
    pub fn tierless_mod_meets_core_max_tier(
        &self,
        side: &str,
        family: &str,
        mod_text: &str,
        mod_ilvl: u8,
        max_tier: u8,
    ) -> bool {
        if max_tier == 0 {
            return true;
        }
        let core_fams = if side.eq_ignore_ascii_case("prefix") {
            &self.prefix
        } else if side.eq_ignore_ascii_case("suffix") {
            &self.suffix
        } else {
            return false;
        };

        let mut found_core_family = false;
        let mut core_min_lo: Option<f64> = None;
        let mut core_min_ilvl: Option<u8> = None;
        for mf in core_fams {
            if !(mf.family.eq_ignore_ascii_case(family) || shares_group(&mf.family, family)) {
                continue;
            }
            found_core_family = true;
            for t in &mf.tiers {
                if t.tier_rank > 0 && t.tier_rank <= max_tier {
                    core_min_ilvl = Some(core_min_ilvl.map_or(t.ilvl, |cur| cur.min(t.ilvl)));
                    if t.text.bytes().any(|b| b.is_ascii_digit())
                        && let Some((lo, _hi)) =
                            t.first_range.or_else(|| parse_tier_first_range(&t.text))
                    {
                        core_min_lo = Some(core_min_lo.map_or(lo, |cur| cur.min(lo)));
                    }
                }
            }
        }
        if !found_core_family {
            return true;
        }
        if let Some(req_min_lo) = core_min_lo {
            if mod_text.bytes().any(|b| b.is_ascii_digit())
                && let Some((_lo, hi)) = parse_tier_first_range(mod_text)
            {
                return hi + 1e-6 >= req_min_lo;
            }
            if let Some(req_ilvl) = core_min_ilvl {
                return mod_ilvl >= req_ilvl;
            }
            return false;
        }
        if let Some(req_ilvl) = core_min_ilvl {
            return mod_ilvl >= req_ilvl;
        }
        true
    }

    /// Infer the equivalent core `tier_rank` (`1..=15`) for an Essence/Alloy modifier whose
    /// template did not literally match a core tier (e.g. `Lesser/Greater Essence of Enhancement`'s
    /// tri-defence wording vs single-defence `DefencesPercent`).
    ///
    /// - Returns `1` for Essence-exclusive families with NO core tiers in `self` on `side`
    ///   (e.g. `SoulCore` / `Essence of Horror`, `LocalMaximumQuality` / `Essence of the Breach`).
    /// - When core tiers exist, compares `mod_text`'s primary numeric roll range against core
    ///   tiers so low-tier Essences receive their true equivalent core tier instead of `T1`.
    pub fn infer_core_tier_rank(
        &self,
        side: &str,
        family: &str,
        mod_text: &str,
        mod_ilvl: u8,
    ) -> u8 {
        let core_fams = if side.eq_ignore_ascii_case("prefix") {
            &self.prefix
        } else if side.eq_ignore_ascii_case("suffix") {
            &self.suffix
        } else {
            return 1;
        };

        let mut matching_tiers: Vec<&ModTier> = Vec::new();
        for mf in core_fams {
            if mf.family.eq_ignore_ascii_case(family) || shares_group(&mf.family, family) {
                matching_tiers.extend(mf.tiers.iter().filter(|t| t.tier_rank > 0));
            }
        }
        if matching_tiers.is_empty() {
            return 1;
        }

        if mod_text.bytes().any(|b| b.is_ascii_digit())
            && let Some((mod_lo, mod_hi)) = parse_tier_first_range(mod_text)
        {
            let mod_mid = 0.5 * (mod_lo + mod_hi);
            let mut best_overlap: Option<u8> = None;
            let mut best_dist: Option<(f64, u8, f64)> = None;
            let mut max_rank: u8 = 1;
            for t in &matching_tiers {
                max_rank = max_rank.max(t.tier_rank);
                if t.text.bytes().any(|b| b.is_ascii_digit())
                    && let Some((t_lo, t_hi)) =
                        t.first_range.or_else(|| parse_tier_first_range(&t.text))
                {
                    if mod_hi >= t_lo - 1e-6 && mod_lo <= t_hi + 1e-6 {
                        best_overlap =
                            Some(best_overlap.map_or(t.tier_rank, |cur| cur.min(t.tier_rank)));
                    }
                    let dist = if mod_mid < t_lo {
                        t_lo - mod_mid
                    } else if mod_mid > t_hi {
                        mod_mid - t_hi
                    } else {
                        0.0
                    };
                    if best_dist.as_ref().is_none_or(|b| {
                        dist < b.0 - 1e-9 || ((dist - b.0).abs() <= 1e-9 && t.tier_rank < b.1)
                    }) {
                        best_dist = Some((dist, t.tier_rank, t_lo));
                    }
                }
            }
            if let Some(rank) = best_overlap {
                return rank;
            }
            if let Some((_, rank, t_lo)) = best_dist {
                if mod_hi + 1e-6 < t_lo {
                    return rank.saturating_add(1).min(15);
                }
                return rank.max(1);
            }
            return max_rank;
        }

        let mut best_rank: Option<u8> = None;
        let mut max_rank: u8 = 1;
        for t in &matching_tiers {
            max_rank = max_rank.max(t.tier_rank);
            if mod_ilvl >= t.ilvl {
                best_rank = Some(best_rank.map_or(t.tier_rank, |cur| cur.min(t.tier_rank)));
            }
        }
        best_rank.unwrap_or_else(|| max_rank.saturating_add(1).min(15))
    }
}

/// Strip trailing PoE2 modifier tags (`(implicit)`, `(crafted)`, `(fractured)`, `(desecrated)`,
/// `(rune)`, `(enchant)`, `(augmented)`, `— Unscalable Value`, `(Unscalable Value)`) from a modifier line.
pub fn strip_mod_tags(text: &str) -> &str {
    let mut s = text.trim();
    loop {
        let mut stripped = false;
        for tag in [
            "(implicit)",
            "(crafted)",
            "(fractured)",
            "(desecrated)",
            "(rune)",
            "(enchant)",
            "(augmented)",
            "(unscalable value)",
            "— unscalable value",
            "– unscalable value",
            "- unscalable value",
            "unscalable value",
        ] {
            let start = s.len().saturating_sub(tag.len());
            if s.len() >= tag.len()
                && s.is_char_boundary(start)
                && s[start..].eq_ignore_ascii_case(tag)
            {
                s = s[..start].trim_end().trim_end_matches(['—', '–', '-']).trim_end();
                stripped = true;
            }
        }
        if !stripped {
            break;
        }
    }
    s
}

/// Extract the percentage value immediately preceding `"% increased"` (e.g. `41` from
/// `"+(26—30) to maximum Energy Shield(39—42)% increased Energy Shield"` or
/// `"+28 to maximum Energy Shield + 41(39-42)% increased Energy Shield"`).
pub(crate) fn extract_pct_before_increased(text: &str) -> Option<u16> {
    let low = text.to_ascii_lowercase();
    let pct_pos = low.find("% increased")?;
    let before = &text[..pct_pos];
    let bytes = before.as_bytes();
    let mut start = bytes.len();
    // Walk backwards across optional spaces, `(...)` range, and digits/decimal
    while start > 0 && bytes[start - 1].is_ascii_whitespace() {
        start -= 1;
    }
    // Consume optional trailing parenthesized range `(a-b)` / `(a—b)`
    if start > 0
        && bytes[start - 1] == b')'
        && let Some(open) = before[..start].rfind('(')
    {
        start = open;
    }
    // Consume optional rolled number immediately before `(` or `%`
    while start > 0 && bytes[start - 1].is_ascii_whitespace() {
        start -= 1;
    }
    while start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.') {
        start -= 1;
    }
    let slice = before[start..].trim();
    if slice.is_empty() {
        return None;
    }
    let v = extract_midpoint_int(slice);
    (v > 0).then_some(v)
}

/// Normalize any PoE2 modifier text or `poe2db` range template into a canonical lookup key:
/// - strips trailing `(implicit)`/`(crafted)`/`(desecrated)`/`(fractured)`/`(rune)`/`Unscalable Value` tags,
/// - normalizes synthetic `" + "` multi-line joiners and zero-separator `poe2db` hybrid boundaries identically,
/// - replaces numeric ranges `(a—b)` / `(a-b)` / `(a–b)` and numbers (`+29`, `1.5`, `-10`) with `#`,
/// - collapses whitespace and lowercases.
pub fn normalize_mod_template(text: &str) -> String {
    let cleaned_raw = strip_mod_tags(text);
    // Replace synthetic `" + "` multi-line joiner with a single space so clipboard hybrids
    // (`"40% increased ES + +105 to Stun Threshold"`) and zero-separator JSON hybrids
    // (`"(39—42)% increased ES+(95—136) to Stun Threshold"`) normalize identically.
    let cleaned = if cleaned_raw.contains(" + ") {
        std::borrow::Cow::Owned(cleaned_raw.replace(" + ", " "))
    } else {
        std::borrow::Cow::Borrowed(cleaned_raw)
    };
    let chars: Vec<char> = cleaned.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(n + 8);
    let mut i = 0usize;
    while i < n {
        let c = chars[i];
        // Parenthesized numeric range `(a—b)` / `(a–b)` / `(a-b)` -> `#`
        if c == '(' {
            let mut j = i + 1;
            let mut saw_digit = false;
            let mut valid = true;
            while j < n && chars[j] != ')' {
                let ch = chars[j];
                if ch.is_ascii_digit() {
                    saw_digit = true;
                } else if !matches!(ch, '.' | '-' | '+' | '—' | '–' | ' ') {
                    valid = false;
                    break;
                }
                j += 1;
            }
            if valid && saw_digit && j < n && chars[j] == ')' {
                if !out.is_empty()
                    && !out.ends_with(' ')
                    && !out.ends_with('+')
                    && !out.ends_with('-')
                    && !out.ends_with('#')
                {
                    out.push(' ');
                }
                if !out.ends_with('#') {
                    out.push('#');
                }
                i = j + 1;
                continue;
            }
        }
        // Zero-separator hybrid `+` immediately before `(` (e.g. `Shield+(42—49)`)
        if c == '+'
            && i + 1 < n
            && chars[i + 1] == '('
            && !out.is_empty()
            && !out.ends_with(' ')
        {
            out.push(' ');
            out.push('+');
            i += 1;
            continue;
        }
        // Standalone number `[+-]?digits(.digits)?` -> `#`
        let is_signed_num = (c == '+' || c == '-')
            && i + 1 < n
            && chars[i + 1].is_ascii_digit()
            && (i == 0
                || !chars[i - 1].is_ascii_alphanumeric()
                || (c == '+' && chars[i - 1].is_ascii_alphabetic()));
        if c.is_ascii_digit() || is_signed_num {
            if !out.is_empty()
                && !out.ends_with(' ')
                && (c == '+'
                    || (c.is_ascii_digit()
                        && i > 0
                        && (chars[i - 1].is_ascii_alphabetic()
                            || chars[i - 1] == '%'
                            || chars[i - 1] == ')')))
            {
                out.push(' ');
            }
            if c == '+' {
                out.push('+');
                i += 1;
            } else if c == '-' {
                i += 1;
            }
            while i < n && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if !out.ends_with('#') {
                out.push('#');
            }
            continue;
        }
        if c.is_whitespace() {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            // Zero-separator hybrid word boundary (`DamageMinions`, `VampiricTrigger`, `BlockingYou`)
            if c.is_ascii_uppercase()
                && i > 0
                && chars[i - 1].is_ascii_lowercase()
                && !out.is_empty()
                && !out.ends_with(' ')
            {
                out.push(' ');
            }
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        }
        i += 1;
    }
    let norm = out.trim();
    // Canonicalize PoE2 singular-1 phrasing (`an additional time`, `an additional Rare Monster`,
    // `a buried Strongbox`, etc.) onto the plural `#` template so roll=1 matches `(1—N)` tiers.
    match norm {
        "ritual altars in map allow rerolling favours an additional time" => {
            "ritual altars in map allow rerolling favours # additional times".to_string()
        }
        "unstable breaches in map spawn an additional rare monster when stabilised" => {
            "unstable breaches in map spawn # additional rare monsters when stabilised".to_string()
        }
        "map contains an additional azmeri spirit" => {
            "map contains # additional azmeri spirits".to_string()
        }
        "map contains an additional essence" => "map contains # additional essences".to_string(),
        "map contains an additional shrine" => "map contains # additional shrines".to_string(),
        "map contains an additional strongbox" => {
            "map contains # additional strongboxes".to_string()
        }
        "expeditions contain an additional verisium sentry in map" => {
            "expeditions contain # additional verisium sentries in map".to_string()
        }
        "expeditions contain a buried strongbox in map" => {
            "expeditions contain # buried strongboxes in map".to_string()
        }
        "expeditions contain a vaal relic in map" => {
            "expeditions contain # vaal relics in map".to_string()
        }
        "the first unearthed runic monster will be a rare monster in map" => {
            "the first # unearthed runic monsters will be rare monsters in map".to_string()
        }
        _ => norm.to_string(),
    }
}

/// Extract the rolled numeric value from a PoE2 modifier line (`f64`).
/// - Handles `Ctrl+Alt+C` inline ranges like `29(27-30)%` (uses rolled `29.0`, skips `(27-30)`).
/// - Handles `Adds X to Y ... Damage` (returns `(X + Y) * 0.5`).
/// - Handles `poe2db` range templates `(27—30)%` (returns midpoint `28.5`).
/// - Returns `1.0` for boolean modifiers with no numbers (e.g. `Cannot be Frozen`).
pub fn extract_mod_rolled_value(text: &str) -> f64 {
    let cleaned = strip_mod_tags(text);
    let bytes = cleaned.as_bytes();
    let n = bytes.len();
    let mut nums: Vec<f64> = Vec::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'(' {
            // Check if this parenthesized range follows a number (Ctrl+Alt+C `29(27-30)` -> skip)
            // vs standalone template `(27—30)` (take midpoint).
            let had_prev_num = !nums.is_empty()
                && i > 0
                && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'%');
            if let Some(rel_end) = cleaned[i + 1..].find(')') {
                let inner = &cleaned[i + 1..i + 1 + rel_end];
                if !had_prev_num {
                    // Try parsing `a—b` / `a–b` / `a-b` midpoint
                    let mut parts: Vec<f64> = Vec::new();
                    let mut cur = String::new();
                    for ch in inner.chars() {
                        if ch.is_ascii_digit() || ch == '.' {
                            cur.push(ch);
                        } else if !cur.is_empty() {
                            if let Ok(v) = cur.parse::<f64>() {
                                parts.push(v);
                            }
                            cur.clear();
                        }
                    }
                    if !cur.is_empty()
                        && let Ok(v) = cur.parse::<f64>()
                    {
                        parts.push(v);
                    }
                    if parts.len() >= 2 {
                        nums.push(0.5 * (parts[0] + parts[1]));
                    } else if parts.len() == 1 {
                        nums.push(parts[0]);
                    }
                }
                i += rel_end + 2;
                continue;
            }
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = cleaned[start..i].parse::<f64>() {
                nums.push(v);
            }
            continue;
        }
        i += 1;
    }
    if nums.is_empty() {
        return 1.0;
    }
    let low = cleaned.to_ascii_lowercase();
    if nums.len() >= 2
        && low.contains(" to ")
        && (low.contains("adds ") || (low.contains("deal ") && low.contains(" added")))
    {
        return 0.5 * (nums[0] + nums[1]);
    }
    nums[0]
}

#[derive(Clone, Debug)]
pub struct PooledTier {
    pub family: String,
    pub tier: u8,
    pub ilvl: u8,
    pub weight: u32,
    pub text: String,
    pub name: String,
    pub catalyst_mask: u16,
    /// False when `weight` is a guess because the data hides it ([`crate::estimates`]).
    pub weight_known: bool,
    /// Only the Well of Souls can add it.
    pub desecrated_only: bool,
}

/// The weight a mod with a hidden weight counts as: the middle one of its pool's `known` weights.
fn hidden_weight(known: impl Iterator<Item = u32>) -> Option<u32> {
    let mut known: Vec<u32> = known.filter(|&w| w > 0).collect();
    known.sort_unstable();
    known.get(known.len() / 2).copied()
}

/// Whether an item holding mods in the groups `held` cannot also take a mod of `family`.
fn is_blocked(family: &str, held: &HashSet<String>) -> bool {
    held.iter().any(|h| shares_group(h, family))
}

/// Compute the exact PoE2 1.0.1 Catalyst tag bitmask for a single `ModTier` inside `ModFamily`.
fn tier_catalyst_mask(fam: &ModFamily, tier: &ModTier, slot_key: &str) -> u16 {
    let is_jewellery_slot = matches!(slot_key, "Ring" | "Amulet");
    let is_jewellery_gem_lvl =
        is_jewellery_slot && fam.family.eq_ignore_ascii_case("IncreaseSocketedGemLevel");
    let mut mask = if let Some(ref tt) = tier.tags {
        tags_to_catalyst_mask(tt)
    } else if is_jewellery_gem_lvl {
        // Verified in PoE2 1.0.1 Mods.datc64 `ImplicitTags`: Amulet `IncreaseSocketedGemLevel`
        // shares one family across 5 distinct skill-type mods with DIFFERENT Catalyst tags:
        // Spell=['caster','gem'], Minion=['minion','gem'], Melee=['attack'],
        // Projectile=[], Trap=[] (Projectile/Trap have NO Catalyst tag!).
        let t_low = tier.text.to_ascii_lowercase();
        if t_low.contains("minion") {
            CAT_TAG_MINION
        } else if t_low.contains("spell") {
            CAT_TAG_CASTER
        } else if t_low.contains("melee") {
            CAT_TAG_ATTACK
        } else {
            0
        }
    } else {
        tags_to_catalyst_mask(&fam.tags)
    };
    if tier.tags.is_none()
        && !is_jewellery_gem_lvl
        && is_jewellery_slot
        && tier.text.to_ascii_lowercase().contains("minion")
    {
        mask |= CAT_TAG_MINION;
    }
    mask
}

/// Map `poe2db_1_0.json` modifier tags to PoE2 1.0 Catalyst tag bitmask.
pub fn tags_to_catalyst_mask(tags: &[String]) -> u16 {
    let mut mask = 0u16;
    for tag in tags {
        match tag.as_str() {
            "life" => mask |= CAT_TAG_LIFE,
            "mana" => mask |= CAT_TAG_MANA,
            "defences" | "armour" | "evasion" | "energy_shield" => mask |= CAT_TAG_DEFENCES,
            "attack" => mask |= CAT_TAG_ATTACK,
            "caster" | "caster_damage" | "caster_speed" => mask |= CAT_TAG_CASTER,
            "speed" => mask |= CAT_TAG_SPEED,
            "attribute" => mask |= CAT_TAG_ATTR,
            "chaos" | "chaos_damage" | "chaos_resistance" => mask |= CAT_TAG_CHAOS,
            "physical" | "physical_damage" => mask |= CAT_TAG_PHYS,
            "fire" | "fire_damage" | "fire_resistance" => mask |= CAT_TAG_FIRE,
            "cold" | "cold_damage" | "cold_resistance" => mask |= CAT_TAG_COLD,
            "lightning" | "lightning_damage" | "lightning_resistance" => mask |= CAT_TAG_LIGHTNING,
            "minion" | "minion_damage" => mask |= CAT_TAG_MINION,
            _ => {}
        }
    }
    mask
}

/// Severity of a [`Poe2Db::verify_health`] schema invariant finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbHealthSeverity {
    Error,
    Warning,
}

/// One schema integrity finding emitted by [`Poe2Db::verify_health`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbHealthIssue {
    pub severity: DbHealthSeverity,
    pub slot: String,
    pub family: String,
    pub message: String,
}

/// Core PoE2 1.0 equipable slots that MUST be present and non-empty in any full `poe2db_1_0.json`.
pub const CORE_POE2DB_SLOTS: &[&str] = &[
    "Amulet",
    "Belt",
    "Ring",
    "Body Armour (INT)",
    "Boots (INT)",
    "Gloves (INT)",
    "Helmet (INT)",
    "Focus",
    "Sceptre",
    "Wand",
    "Bow",
    "Quiver",
    "Quarterstaff",
];

/// In-memory `poe2db_1_0.json` modifier database across all 54 equipable PoE2 1.0 slots.
/// Backed by immutable `Arc` storage so cloning into worker engines / parallel tests is O(1).
#[derive(Clone, Debug, Default)]
pub struct Poe2Db {
    slots: Arc<HashMap<String, SlotModDb>>,
    has_capability_tables: bool,
}

struct Poe2DbTop(HashMap<String, SlotModDb>, bool);

impl<'de> Deserialize<'de> for Poe2DbTop {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct TopVisitor;
        impl<'de> serde::de::Visitor<'de> for TopVisitor {
            type Value = Poe2DbTop;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a map of PoE2 slot keys to SlotModDb objects")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut slots = HashMap::with_capacity(map.size_hint().unwrap_or(64));
                let mut has_capability_tables = false;
                while let Some(k) = map.next_key::<String>()? {
                    if k.starts_with('_') {
                        let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        continue;
                    }
                    let mut slot_db: SlotModDb = map.next_value()?;
                    slot_db.build_caches();
                    if !slot_db.bloodmark.is_empty()
                        || !slot_db.essence.is_empty()
                        || !slot_db.perfect_essence.is_empty()
                        || !slot_db.desecrated_prefix.is_empty()
                        || !slot_db.desecrated_suffix.is_empty()
                    {
                        has_capability_tables = true;
                    }
                    slots.insert(k, slot_db);
                }
                Ok(Poe2DbTop(slots, has_capability_tables))
            }
        }
        deserializer.deserialize_map(TopVisitor)
    }
}

impl Poe2Db {
    pub fn empty() -> Self {
        Self {
            slots: Arc::new(HashMap::new()),
            has_capability_tables: false,
        }
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
        Self::load_from_str(&raw)
    }

    pub fn load_from_str(json_str: &str) -> Result<Self, String> {
        let Poe2DbTop(slots, has_capability_tables) =
            serde_json::from_str(json_str).map_err(|e| format!("parse poe2db json: {e}"))?;
        Ok(Self {
            slots: Arc::new(slots),
            has_capability_tables,
        })
    }

    pub fn slot_db(&self, slot_key: &str) -> Option<&SlotModDb> {
        self.slots.get(slot_key)
    }

    pub fn has_capability_tables(&self) -> bool {
        self.has_capability_tables
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Audit database integrity across all loaded slots:
    /// - Core PoE2 1.0 slots must be present and non-empty (`prefix` & `suffix`).
    /// - Every loaded slot must have non-empty `prefix` & `suffix` pools.
    /// - Every mod family must have non-empty `tiers`, monotonic `ilvl` ordering
    ///   (non-decreasing or non-increasing), valid `ilvl <= 100`, non-empty text, and positive
    ///   weights whenever `weight_known == true`.
    pub fn verify_health(&self) -> Vec<DbHealthIssue> {
        let mut issues = Vec::new();

        for &core_slot in CORE_POE2DB_SLOTS {
            match self.slots.get(core_slot) {
                None => issues.push(DbHealthIssue {
                    severity: DbHealthSeverity::Error,
                    slot: core_slot.to_string(),
                    family: String::new(),
                    message: format!("missing core slot '{core_slot}'"),
                }),
                Some(db) => {
                    if db.prefix.is_empty() || db.suffix.is_empty() {
                        issues.push(DbHealthIssue {
                            severity: DbHealthSeverity::Error,
                            slot: core_slot.to_string(),
                            family: String::new(),
                            message: format!(
                                "core slot '{core_slot}' has empty pool (prefix={}, suffix={})",
                                db.prefix.len(),
                                db.suffix.len()
                            ),
                        });
                    }
                }
            }
        }

        let mut slot_names: Vec<&String> = self.slots.keys().collect();
        slot_names.sort();

        for slot_name in slot_names {
            let db = &self.slots[slot_name];
            if db.prefix.is_empty() && db.suffix.is_empty() {
                issues.push(DbHealthIssue {
                    severity: DbHealthSeverity::Error,
                    slot: slot_name.clone(),
                    family: String::new(),
                    message: "slot has both empty prefix and suffix pools".to_string(),
                });
            }

            for (side, fams) in [("prefix", &db.prefix), ("suffix", &db.suffix)] {
                for fam in fams {
                    if fam.tiers.is_empty() {
                        issues.push(DbHealthIssue {
                            severity: DbHealthSeverity::Error,
                            slot: slot_name.clone(),
                            family: fam.family.clone(),
                            message: format!("{side} family has zero tiers"),
                        });
                        continue;
                    }

                    let mut saw_inc = false;
                    let mut saw_dec = false;
                    let mut prev_ilvl: Option<u8> = None;

                    for (ti, tier) in fam.tiers.iter().enumerate() {
                        if tier.weight_known && tier.weight == 0 {
                            issues.push(DbHealthIssue {
                                severity: DbHealthSeverity::Error,
                                slot: slot_name.clone(),
                                family: fam.family.clone(),
                                message: format!(
                                    "{side} tier #{ti} ('{}') has weight=0 with weight_known=true",
                                    tier.name
                                ),
                            });
                        }
                        if tier.ilvl > 100 {
                            issues.push(DbHealthIssue {
                                severity: DbHealthSeverity::Error,
                                slot: slot_name.clone(),
                                family: fam.family.clone(),
                                message: format!(
                                    "{side} tier #{ti} ('{}') has out-of-range ilvl {}",
                                    tier.name, tier.ilvl
                                ),
                            });
                        }
                        if tier.text.trim().is_empty() {
                            issues.push(DbHealthIssue {
                                severity: DbHealthSeverity::Error,
                                slot: slot_name.clone(),
                                family: fam.family.clone(),
                                message: format!("{side} tier #{ti} has empty text"),
                            });
                        }
                        if let Some(p) = prev_ilvl {
                            if tier.ilvl > p {
                                saw_inc = true;
                            } else if tier.ilvl < p {
                                saw_dec = true;
                            }
                        }
                        prev_ilvl = Some(tier.ilvl);
                    }

                    if saw_inc && saw_dec {
                        let ilvls: Vec<u8> = fam.tiers.iter().map(|t| t.ilvl).collect();
                        issues.push(DbHealthIssue {
                            severity: DbHealthSeverity::Error,
                            slot: slot_name.clone(),
                            family: fam.family.clone(),
                            message: format!(
                                "{side} family has non-monotonic ilvl ordering: {ilvls:?}"
                            ),
                        });
                    }
                }
            }

            for (label, ilvl, weight_known, weight, fam, text) in db
                .desecrated_prefix
                .iter()
                .map(|m| ("desecrated_prefix", m.ilvl, m.weight_known, m.weight, m.family.as_str(), m.text.as_str()))
                .chain(db.desecrated_suffix.iter().map(|m| {
                    ("desecrated_suffix", m.ilvl, m.weight_known, m.weight, m.family.as_str(), m.text.as_str())
                }))
                .chain(db.bloodmark.iter().map(|m| {
                    ("bloodmark", m.ilvl, m.weight_known, m.weight, m.family.as_str(), m.text.as_str())
                }))
            {
                if weight_known && weight == 0 {
                    issues.push(DbHealthIssue {
                        severity: DbHealthSeverity::Error,
                        slot: slot_name.clone(),
                        family: fam.to_string(),
                        message: format!("{label} mod has weight=0 with weight_known=true"),
                    });
                }
                if ilvl > 100 {
                    issues.push(DbHealthIssue {
                        severity: DbHealthSeverity::Error,
                        slot: slot_name.clone(),
                        family: fam.to_string(),
                        message: format!("{label} mod has out-of-range ilvl {ilvl}"),
                    });
                }
                if text.trim().is_empty() {
                    issues.push(DbHealthIssue {
                        severity: DbHealthSeverity::Error,
                        slot: slot_name.clone(),
                        family: fam.to_string(),
                        message: format!("{label} mod has empty text"),
                    });
                }
            }
        }

        issues
    }

    /// Return `(family, ilvl)` from `poe2db_1_0.json` for a parsed modifier (matching `craft_advisor.py::_lookup_mod_meta`).
    pub fn lookup_mod_meta(
        &self,
        slot_key: &str,
        side: &str,
        name: &str,
        text: &str,
    ) -> (String, u8) {
        let (fam, ilvl, _tier) = self.lookup_mod_meta_with_tier(slot_key, side, name, text, false);
        (fam, ilvl)
    }

    /// Return `(family, ilvl, tier)` from `poe2db_1_0.json` for a parsed modifier (`tier = 1..=15`,
    /// where `1` is the highest-`ilvl` tier in the family, or `0` if unresolved).
    ///
    /// - Prefers `(name && template)` match over name-only fallback (prevents collisions such as
    ///   Wand/Staff `"Mage's"`, Belt `"Fecund"`, Staff `"Infernal"`).
    /// - Searches `desecrated_*` before primary pools ONLY when `is_desecrated == true`.
    pub fn lookup_mod_meta_with_tier(
        &self,
        slot_key: &str,
        side: &str,
        name: &str,
        text: &str,
        is_desecrated: bool,
    ) -> (String, u8, u8) {
        let low = text.to_ascii_lowercase();
        if low.contains("effect of socketed augment") {
            let v = extract_midpoint_int(text);
            let ilvl = if v > 0 && v <= 35 { 65 } else { 1 };
            return ("EssenceOfHorror".to_string(), ilvl, 1);
        }
        let target_tmpl = normalize_mod_template(text);
        let rev_tmpl = reverse_two_part_hybrid(text).map(|r| normalize_mod_template(&r));
        let rolled_val = extract_mod_rolled_value(text);
        let matches_norm = |cached_norm: &str, cand_text: &str| -> bool {
            if !cached_norm.is_empty() {
                cached_norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| cached_norm == rt)
            } else {
                let norm = normalize_mod_template(cand_text);
                !norm.is_empty()
                    && (norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| norm == rt))
            }
        };

        if let Some(slot) = self.slots.get(slot_key) {
            let fams = if side == "prefix" {
                &slot.prefix
            } else {
                &slot.suffix
            };
            let desec_primary = if side == "prefix" {
                &slot.desecrated_prefix
            } else {
                &slot.desecrated_suffix
            };
            let desec_other = if side == "prefix" {
                &slot.desecrated_suffix
            } else {
                &slot.desecrated_prefix
            };

            // 0) If explicitly tagged Desecrated, check desecrated pools FIRST
            if is_desecrated && !target_tmpl.is_empty() {
                for pool in [desec_primary, desec_other] {
                    for d in pool {
                        if matches_norm(&d.norm_text, &d.text) {
                            return (d.family.clone(), d.ilvl, 1);
                        }
                    }
                }
            }

            // 1) Exact tier name match in primary prefix/suffix pools (Ctrl+Alt+C):
            //    prefer `(name && template)` match over name-only fallback!
            if !name.is_empty() {
                let mut name_only_hit: Option<(String, u8, u8)> = None;
                for fam in fams {
                    let cached_ranks = fam.tiers.iter().all(|t| t.tier_rank > 0);
                    if cached_ranks {
                        for t in &fam.tiers {
                            if t.name.eq_ignore_ascii_case(name) {
                                if !target_tmpl.is_empty() && matches_norm(&t.norm_text, &t.text) {
                                    return (fam.family.clone(), t.ilvl, t.tier_rank);
                                }
                                if name_only_hit.as_ref().is_none_or(|b| t.ilvl > b.1) {
                                    name_only_hit = Some((fam.family.clone(), t.ilvl, t.tier_rank));
                                }
                            }
                        }
                    } else {
                        for (tier, t) in sorted_tiers_with_rank(fam) {
                            if t.name.eq_ignore_ascii_case(name) {
                                if !target_tmpl.is_empty() && matches_norm(&t.norm_text, &t.text) {
                                    return (fam.family.clone(), t.ilvl, tier);
                                }
                                if name_only_hit.is_none() {
                                    name_only_hit = Some((fam.family.clone(), t.ilvl, tier));
                                }
                            }
                        }
                    }
                }
                if let Some(hit) = name_only_hit {
                    return hit;
                }
            }

            if !target_tmpl.is_empty() {
                // 2) Template + rolled-value match in primary prefix/suffix pools (O(1) indexed when cached)
                let norm_index = if side == "prefix" {
                    &slot.prefix_by_norm
                } else {
                    &slot.suffix_by_norm
                };
                if let Some((fam, ilvl, tier, _dist)) = match_template_in_families_indexed(
                    fams,
                    norm_index,
                    &target_tmpl,
                    rev_tmpl.as_deref(),
                    rolled_val,
                ) {
                    return (fam, ilvl, tier);
                }
                // 3) Desecrated mod pool fallback (when plain Ctrl+C omitted `(desecrated)`)
                if !is_desecrated {
                    for pool in [desec_primary, desec_other] {
                        for d in pool {
                            if matches_norm(&d.norm_text, &d.text) {
                                return (d.family.clone(), d.ilvl, 1);
                            }
                        }
                    }
                }
                // 4) Perfect Essence / Essence / Bloodmark / Breach pools
                let mut best_ess: Option<(&EssenceMod, f64)> = None;
                for e in slot.perfect_essence.iter().chain(slot.essence.iter()) {
                    if matches_norm(&e.norm_text, &e.text) {
                        let dist = if rolled_val > 0.0
                            && let Some((lo, hi)) = parse_tier_first_range(&e.text)
                        {
                            if rolled_val >= lo - 1e-6 && rolled_val <= hi + 1e-6 {
                                0.0
                            } else if rolled_val < lo {
                                lo - rolled_val
                            } else {
                                rolled_val - hi
                            }
                        } else {
                            1e9
                        };
                        if best_ess.as_ref().is_none_or(|b| {
                            dist < b.1 - 1e-9 || ((dist - b.1).abs() <= 1e-9 && e.ilvl > b.0.ilvl)
                        }) {
                            best_ess = Some((e, dist));
                        }
                    }
                }
                if let Some((e, _)) = best_ess {
                    let tier = slot.infer_core_tier_rank(side, &e.family, text, e.ilvl);
                    return (e.family.clone(), e.ilvl, tier);
                }
                for bm in &slot.bloodmark {
                    if matches_norm(&bm.norm_text, &bm.text) {
                        return (bm.family.clone(), bm.ilvl, 1);
                    }
                }
                for br in &slot.breach {
                    if matches_norm(&br.norm_text, &br.text) {
                        return (br.family.clone(), br.ilvl, 1);
                    }
                }
            }
        }

        // 5) Cross-slot fallback for Ring/Amulet/Jewellery Minion mods (e.g. Unset/Bone Ring minion
        //    affixes whose tier tables live on Sceptre/Helmet/Focus in poe2db_1_0.json)
        if !target_tmpl.is_empty() && low.contains("minion") {
            for fallback_slot in ["Sceptre", "Helmet (INT)", "Focus", "Amulet"] {
                if let Some(slot) = self.slots.get(fallback_slot) {
                    for fams in [&slot.prefix, &slot.suffix] {
                        if let Some((fam, ilvl, tier, _dist)) = match_template_in_families_with_tier(
                            fams,
                            &target_tmpl,
                            rev_tmpl.as_deref(),
                            rolled_val,
                        ) {
                            return (fam, ilvl, tier);
                        }
                    }
                    for pool in [&slot.desecrated_prefix, &slot.desecrated_suffix] {
                        for d in pool {
                            if matches_norm(&d.norm_text, &d.text) {
                                return (d.family.clone(), d.ilvl, 1);
                            }
                        }
                    }
                }
            }
        }

        // Fallback text heuristics matching craft_advisor.py
        let rolled_int = extract_midpoint_int(text) as i32;
        if low.contains("movement speed") && !low.contains("penalty") && !low.contains("reduced") {
            let (ilvl, tier) = if low.contains("35%") || rolled_int >= 35 {
                (82, 1)
            } else if rolled_int >= 30 {
                (65, 2)
            } else if rolled_int >= 25 {
                (50, 3)
            } else {
                (30, 4)
            };
            return ("MovementVelocity".to_string(), ilvl, tier);
        }
        if low.contains("to maximum energy shield") && low.contains("increased energy shield") {
            return ("BaseLocalDefencesAndDefencePercent".to_string(), 78, 0);
        }
        if low.contains("to maximum energy shield") && !low.contains("increased") {
            return ("BaseLocalDefences".to_string(), 54, 0);
        }
        if low.contains("increased energy shield")
            && !low.contains("recharge")
            && !low.contains("stun")
            && !low.contains("life")
            && !low.contains("mana")
        {
            return ("DefencesPercent".to_string(), 60, 0);
        }
        if low.contains("increased energy shield") && low.contains("stun threshold") {
            return ("DefencesPercentAndStunThreshold".to_string(), 74, 0);
        }
        if low.contains("increased energy shield") && low.contains("maximum life") {
            return ("BaseLocalDefencesAndLife".to_string(), 78, 0);
        }
        if low.contains("increased energy shield") && low.contains("maximum mana") {
            return ("BaseLocalDefencesAndMana".to_string(), 78, 0);
        }
        if low.contains("to maximum life") && !low.contains("increased") {
            return ("IncreasedLife".to_string(), 60, 0);
        }
        if low.contains("to maximum mana") && !low.contains("increased") {
            return ("IncreasedMana".to_string(), 60, 0);
        }
        if low.contains("minions have") && low.contains("increased maximum life") {
            let (ilvl, tier) = if rolled_int >= 46 {
                (80, 1)
            } else if rolled_int >= 41 {
                (64, 2)
            } else if rolled_int >= 36 {
                (50, 3)
            } else if rolled_int >= 30 {
                (38, 4)
            } else {
                (20, 5)
            };
            return ("MinionLife".to_string(), ilvl, tier);
        }
        if low.contains("minions have") && low.contains("attack and cast speed") {
            let (ilvl, tier) = if rolled_int >= 14 {
                (72, 1)
            } else if rolled_int >= 10 {
                (50, 2)
            } else {
                (25, 3)
            };
            return ("MinionAttackAndCastSpeed".to_string(), ilvl, tier);
        }
        if low.contains("minions have") && low.contains("to all elemental resistances") {
            let (ilvl, tier) = if rolled_int >= 20 {
                (65, 1)
            } else if rolled_int >= 14 {
                (44, 2)
            } else {
                (20, 3)
            };
            return ("MinionElementalResistances".to_string(), ilvl, tier);
        }
        if low.contains("minions have") && low.contains("critical") {
            let (ilvl, tier) = if rolled_int >= 30 { (65, 1) } else { (40, 2) };
            return ("MinionCritical".to_string(), ilvl, tier);
        }
        if low.contains("level of all minion skills") && low.contains("(desecrated)") {
            return ("IncreaseSocketedGemLevel".to_string(), 65, 1);
        }
        (String::new(), 0, 0)
    }

    /// Look up the exact PoE2 1.0.1 Catalyst tag bitmask (`CAT_TAG_*`) for a parsed explicit or
    /// implicit modifier directly from `poe2db_1_0.json` (`Mods.datc64` `ImplicitTags`).
    ///
    /// Returns:
    /// - `Some(mask)` when the modifier is matched in `poe2db_1_0.json` (including `Some(0)` when
    ///   the modifier is known to carry zero Catalyst tags, such as `+3 Projectile Skills`,
    ///   `+3 Trap Skills`, `Spirit`, `Rarity`, or `Light Radius`).
    /// - `None` when `self` is empty or the modifier template is absent from the loaded database.
    pub fn lookup_mod_catalyst_mask_opt(
        &self,
        slot_key: &str,
        side: &str,
        name: &str,
        text: &str,
        is_desecrated: bool,
    ) -> Option<u16> {
        if self.slots.is_empty() {
            return None;
        }
        let target_tmpl = normalize_mod_template(text);
        if target_tmpl.is_empty() && name.is_empty() {
            return None;
        }
        let rev_tmpl = reverse_two_part_hybrid(text).map(|r| normalize_mod_template(&r));
        let matches_norm = |cached_norm: &str, cand_text: &str| -> bool {
            if target_tmpl.is_empty() {
                return false;
            }
            if !cached_norm.is_empty() {
                cached_norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| cached_norm == rt)
            } else {
                let norm = normalize_mod_template(cand_text);
                !norm.is_empty()
                    && (norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| norm == rt))
            }
        };

        let lookup_in_families = |fams: &[ModFamily],
                                  norm_idx: &HashMap<String, Vec<(usize, usize)>>,
                                  sk: &str|
         -> Option<u16> {
            // 1) Exact (name && template) match when Ctrl+Alt+C tier name is present
            if !name.is_empty() {
                let mut name_only_mask: Option<u16> = None;
                for fam in fams {
                    for t in &fam.tiers {
                        if t.name.eq_ignore_ascii_case(name) {
                            let mask = tier_catalyst_mask(fam, t, sk);
                            if !target_tmpl.is_empty() && matches_norm(&t.norm_text, &t.text) {
                                return Some(mask);
                            }
                            if name_only_mask.is_none() {
                                name_only_mask = Some(mask);
                            }
                        }
                    }
                }
                if let Some(mask) = name_only_mask {
                    return Some(mask);
                }
            }
            if target_tmpl.is_empty() {
                return None;
            }
            // 2) O(1) pre-indexed normalized template match
            for cand_key in std::iter::once(target_tmpl.as_str()).chain(rev_tmpl.as_deref()) {
                if let Some(hits) = norm_idx.get(cand_key)
                    && let Some(&(fam_idx, tier_idx)) = hits.first()
                    && let Some(fam) = fams.get(fam_idx)
                    && let Some(t) = fam.tiers.get(tier_idx)
                {
                    return Some(tier_catalyst_mask(fam, t, sk));
                }
            }
            // Fallback linear scan if caches were not built
            if norm_idx.is_empty() {
                for fam in fams {
                    for t in &fam.tiers {
                        if matches_norm(&t.norm_text, &t.text) {
                            return Some(tier_catalyst_mask(fam, t, sk));
                        }
                    }
                }
            }
            None
        };

        let check_slot = |sk: &str, slot: &SlotModDb| -> Option<u16> {
            let check_prefix = side.is_empty() || side.eq_ignore_ascii_case("prefix");
            let check_suffix = side.is_empty() || side.eq_ignore_ascii_case("suffix");
            if is_desecrated && !target_tmpl.is_empty() {
                for d in slot.desecrated_prefix.iter().chain(slot.desecrated_suffix.iter()) {
                    if matches_norm(&d.norm_text, &d.text) {
                        return Some(tags_to_catalyst_mask(&d.tags));
                    }
                }
            }
            if check_prefix
                && let Some(mask) = lookup_in_families(&slot.prefix, &slot.prefix_by_norm, sk)
            {
                return Some(mask);
            }
            if check_suffix
                && let Some(mask) = lookup_in_families(&slot.suffix, &slot.suffix_by_norm, sk)
            {
                return Some(mask);
            }
            if !target_tmpl.is_empty() {
                if !is_desecrated {
                    for d in slot.desecrated_prefix.iter().chain(slot.desecrated_suffix.iter()) {
                        if matches_norm(&d.norm_text, &d.text) {
                            return Some(tags_to_catalyst_mask(&d.tags));
                        }
                    }
                }
                for e in slot.perfect_essence.iter().chain(slot.essence.iter()) {
                    if matches_norm(&e.norm_text, &e.text) {
                        return Some(tags_to_catalyst_mask(&e.tags));
                    }
                }
                for bm in &slot.bloodmark {
                    if matches_norm(&bm.norm_text, &bm.text) {
                        return Some(tags_to_catalyst_mask(&bm.tags));
                    }
                }
            }
            None
        };

        if let Some(slot) = self.slots.get(slot_key)
            && let Some(mask) = check_slot(slot_key, slot)
        {
            return Some(mask);
        }

        // Cross-slot peer lookup for jewellery mods whose canonical tier definitions live on
        // sibling slots in `poe2db_1_0.json` (e.g. Ring Breach/Bone/Unset Minion & Spell/ES mods).
        if matches!(slot_key, "Ring" | "Amulet") && !target_tmpl.is_empty() {
            for peer_sk in ["Amulet", "Ring", "Sceptre", "Focus", "Helmet (INT)"] {
                if peer_sk == slot_key {
                    continue;
                }
                if let Some(peer) = self.slots.get(peer_sk) {
                    if let Some(mask) = lookup_in_families(&peer.prefix, &peer.prefix_by_norm, peer_sk) {
                        return Some(mask);
                    }
                    if let Some(mask) = lookup_in_families(&peer.suffix, &peer.suffix_by_norm, peer_sk) {
                        return Some(mask);
                    }
                }
            }
        }
        None
    }

    /// Infer exact `(side, family, ilvl, tier)` for a plain `Ctrl+C` modifier line directly from
    /// `poe2db_1_0.json` (`prefix`, `suffix`, `desecrated_*`, `perfect_essence`, `essence`,
    /// `bloodmark`, `breach`) BEFORE falling back to text heuristics.
    ///
    /// Returns `Some((side, family, ilvl, tier))` when `slot_key` is loaded and the mod template
    /// matches a unique side or can be cleanly disambiguated (e.g. Rarity `> 18%` = Prefix).
    pub fn infer_mod_side_and_meta(
        &self,
        slot_key: &str,
        text: &str,
        is_desecrated: bool,
        is_crafted: bool,
    ) -> Option<(&'static str, String, u8, u8)> {
        let slot = self.slots.get(slot_key)?;
        let target_tmpl = normalize_mod_template(text);
        if target_tmpl.is_empty() {
            return None;
        }
        let rev_tmpl = reverse_two_part_hybrid(text).map(|r| normalize_mod_template(&r));
        let rolled_val = extract_mod_rolled_value(text);
        let matches_norm = |cached_norm: &str, cand_text: &str| -> bool {
            if !cached_norm.is_empty() {
                cached_norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| cached_norm == rt)
            } else {
                let norm = normalize_mod_template(cand_text);
                !norm.is_empty()
                    && (norm == target_tmpl || rev_tmpl.as_deref().is_some_and(|rt| norm == rt))
            }
        };

        type SideHit = (String, u8, u8, f64);
        let check_side = |want_prefix: bool| -> Option<SideHit> {
            let fams = if want_prefix { &slot.prefix } else { &slot.suffix };
            let desec = if want_prefix {
                &slot.desecrated_prefix
            } else {
                &slot.desecrated_suffix
            };
            let side_str = if want_prefix { "prefix" } else { "suffix" };

            if is_desecrated {
                for d in desec {
                    if matches_norm(&d.norm_text, &d.text) {
                        return Some((d.family.clone(), d.ilvl, 1, 0.0));
                    }
                }
            }
            if is_crafted {
                for e in slot.perfect_essence.iter().chain(slot.essence.iter()) {
                    if e.side.eq_ignore_ascii_case(side_str) && matches_norm(&e.norm_text, &e.text) {
                        return Some((e.family.clone(), e.ilvl, 1, 0.0));
                    }
                }
            }
            let norm_index = if want_prefix {
                &slot.prefix_by_norm
            } else {
                &slot.suffix_by_norm
            };
            if let Some(hit) = match_template_in_families_indexed(
                fams,
                norm_index,
                &target_tmpl,
                rev_tmpl.as_deref(),
                rolled_val,
            ) {
                return Some(hit);
            }
            if !is_desecrated {
                for d in desec {
                    if matches_norm(&d.norm_text, &d.text) {
                        return Some((d.family.clone(), d.ilvl, 1, 0.0));
                    }
                }
            }
            if !is_crafted {
                for e in slot.perfect_essence.iter().chain(slot.essence.iter()) {
                    if e.side.eq_ignore_ascii_case(side_str) && matches_norm(&e.norm_text, &e.text) {
                        return Some((e.family.clone(), e.ilvl, 1, 0.0));
                    }
                }
            }
            for bm in &slot.bloodmark {
                if bm.side.eq_ignore_ascii_case(side_str) && matches_norm(&bm.norm_text, &bm.text) {
                    return Some((bm.family.clone(), bm.ilvl, 1, 0.0));
                }
            }
            for br in &slot.breach {
                if br.side.eq_ignore_ascii_case(side_str) && matches_norm(&br.norm_text, &br.text) {
                    return Some((br.family.clone(), br.ilvl, 1, 0.0));
                }
            }
            None
        };

        let p_hit = check_side(true);
        let s_hit = check_side(false);

        match (p_hit, s_hit) {
            (Some((fam, ilvl, tier, _)), None) => Some(("prefix", fam, ilvl, tier)),
            (None, Some((fam, ilvl, tier, _))) => Some(("suffix", fam, ilvl, tier)),
            (Some((pf, pi, pt, pd)), Some((sf, si, st, sd))) => {
                // Disambiguate dual-side mods purely via `poe2db_1_0.json` tier-range distance:
                // if one side matches the rolled value inside a tier range (`dist == 0`) and
                // the other side is strictly out of range (`dist > 0.5`), pick the exact fit.
                if pd < 1e-6 && sd > 0.5 {
                    return Some(("prefix", pf, pi, pt));
                }
                if sd < 1e-6 && pd > 0.5 {
                    return Some(("suffix", sf, si, st));
                }
                // Still ambiguous (both sides legitimately cover this exact roll): let caller
                // fall back to `infer_plain_mod_side` + `lookup_mod_meta_with_tier`.
                None
            }
            (None, None) => None,
        }
    }

    /// Return `Some((side, exact_range_fit))` if `a` and `b` combine into a real 2-line hybrid
    /// template present in `poe2db_1_0.json` for `slot_key`.
    ///
    /// When `exact_range_fit == true`, BOTH the primary value and the secondary value fall within
    /// the hybrid template's tier bounds (so e.g. standalone `+90 ES` + `105% ES` is NOT falsely
    /// merged as `BaseLocalDefencesAndDefencePercent`, while `+28 ES` + `41% ES` IS merged!).
    pub fn match_hybrid_pair_template(
        &self,
        slot_key: &str,
        a: &str,
        b: &str,
    ) -> Option<(&'static str, bool)> {
        self.match_hybrid_pair_template_meta(slot_key, a, b)
            .map(|(side, fit, _)| (side, fit))
    }

    /// Return `Some((side, exact_range_fit, is_crafted))` if `a` and `b` combine into a real
    /// 2-line hybrid template present in `poe2db_1_0.json` for `slot_key`.
    ///
    /// `is_crafted == true` iff the matched hybrid template comes from `perfect_essence` or
    /// `essence` (e.g., `Transcendent Alloy`, `Celestial Alloy`), allowing plain `Ctrl+C`
    /// parsing (which omits `(crafted)`) to preserve `crafted = true` and prevent illegal
    /// 2nd-Crafted-Essence recommendations.
    pub fn match_hybrid_pair_template_meta(
        &self,
        slot_key: &str,
        a: &str,
        b: &str,
    ) -> Option<(&'static str, bool, bool)> {
        let slot = self.slots.get(slot_key)?;
        let ab = format!("{a} + {b}");
        let ba = format!("{b} + {a}");
        let norm_ab = normalize_mod_template(&ab);
        let norm_ba = normalize_mod_template(&ba);
        if norm_ab.is_empty() {
            return None;
        }
        if !slot.hybrid_templates.is_empty()
            && !slot.hybrid_templates.contains(&norm_ab)
            && !slot.hybrid_templates.contains(&norm_ba)
        {
            return None;
        }
        let val_a = extract_mod_rolled_value(a);
        let val_b = extract_mod_rolled_value(b);

        let fits_template_ranges = |tmpl_text: &str| -> bool {
            let ranges = parse_all_tier_ranges(tmpl_text);
            if ranges.len() >= 2 {
                let (r0, r1) = (ranges[0], ranges[1]);
                let fit_direct = (val_a >= r0.0 - 1e-6 && val_a <= r0.1 + 1e-6)
                    && (val_b >= r1.0 - 1e-6 && val_b <= r1.1 + 1e-6);
                let fit_swapped = (val_b >= r0.0 - 1e-6 && val_b <= r0.1 + 1e-6)
                    && (val_a >= r1.0 - 1e-6 && val_a <= r1.1 + 1e-6);
                fit_direct || fit_swapped
            } else if let Some((lo, hi)) = parse_tier_first_range(tmpl_text) {
                (val_a >= lo - 1e-6 && val_a <= hi + 1e-6)
                    || (val_b >= lo - 1e-6 && val_b <= hi + 1e-6)
            } else {
                true
            }
        };

        let check_fams = |fams: &[ModFamily]| -> Option<bool> {
            let mut matched_tmpl = false;
            for fam in fams {
                for t in &fam.tiers {
                    let matches = if !t.norm_text.is_empty() {
                        t.norm_text == norm_ab || t.norm_text == norm_ba
                    } else {
                        let nt = normalize_mod_template(&t.text);
                        nt == norm_ab || nt == norm_ba
                    };
                    if !matches {
                        continue;
                    }
                    matched_tmpl = true;
                    if fits_template_ranges(&t.text) {
                        return Some(true);
                    }
                }
            }
            matched_tmpl.then_some(false)
        };

        if let Some(fit) = check_fams(&slot.prefix) {
            return Some(("prefix", fit, false));
        }
        if let Some(fit) = check_fams(&slot.suffix) {
            return Some(("suffix", fit, false));
        }
        let mut matched_desec: Option<&'static str> = None;
        for d in &slot.desecrated_prefix {
            let matches = if !d.norm_text.is_empty() {
                d.norm_text == norm_ab || d.norm_text == norm_ba
            } else {
                let nt = normalize_mod_template(&d.text);
                nt == norm_ab || nt == norm_ba
            };
            if matches {
                if fits_template_ranges(&d.text) {
                    return Some(("prefix", true, false));
                }
                matched_desec.get_or_insert("prefix");
            }
        }
        for d in &slot.desecrated_suffix {
            let matches = if !d.norm_text.is_empty() {
                d.norm_text == norm_ab || d.norm_text == norm_ba
            } else {
                let nt = normalize_mod_template(&d.text);
                nt == norm_ab || nt == norm_ba
            };
            if matches {
                if fits_template_ranges(&d.text) {
                    return Some(("suffix", true, false));
                }
                matched_desec.get_or_insert("suffix");
            }
        }
        if let Some(side) = matched_desec {
            return Some((side, false, false));
        }
        for bm in &slot.bloodmark {
            let matches = if !bm.norm_text.is_empty() {
                bm.norm_text == norm_ab || bm.norm_text == norm_ba
            } else {
                let nt = normalize_mod_template(&bm.text);
                nt == norm_ab || nt == norm_ba
            };
            if matches {
                let s = if bm.side.eq_ignore_ascii_case("prefix") {
                    "prefix"
                } else {
                    "suffix"
                };
                return Some((s, fits_template_ranges(&bm.text), false));
            }
        }
        for e in slot.perfect_essence.iter().chain(slot.essence.iter()) {
            let matches = if !e.norm_text.is_empty() {
                e.norm_text == norm_ab || e.norm_text == norm_ba
            } else {
                let nt = normalize_mod_template(&e.text);
                nt == norm_ab || nt == norm_ba
            };
            if matches {
                let s = if e.side.eq_ignore_ascii_case("prefix") {
                    "prefix"
                } else {
                    "suffix"
                };
                return Some((s, fits_template_ranges(&e.text), true));
            }
        }
        None
    }

    /// True iff `text` matches a `perfect_essence` / `essence` modifier for `slot_key` AND cannot
    /// roll in that slot's core prefix/suffix, desecrated, or bloodmark pools. Used on plain
    /// `Ctrl+C` pastes (where PoE2 omits `(crafted)`) so exclusive Crafted Essence / Alloy mods
    /// still set `crafted = true`.
    pub fn is_exclusively_crafted_mod(&self, slot_key: &str, text: &str) -> bool {
        let Some(slot) = self.slots.get(slot_key) else {
            return false;
        };
        let norm = normalize_mod_template(text);
        if norm.is_empty() {
            return false;
        }
        let matches_norm = |cached: &str, raw: &str| {
            if !cached.is_empty() {
                cached == norm
            } else {
                normalize_mod_template(raw) == norm
            }
        };
        let in_essence = slot
            .perfect_essence
            .iter()
            .chain(slot.essence.iter())
            .any(|e| matches_norm(&e.norm_text, &e.text));
        if !in_essence {
            return false;
        }
        if slot.prefix_by_norm.contains_key(&norm) || slot.suffix_by_norm.contains_key(&norm) {
            return false;
        }
        if slot.prefix_by_norm.is_empty()
            && slot
                .prefix
                .iter()
                .chain(slot.suffix.iter())
                .any(|f| f.tiers.iter().any(|t| matches_norm(&t.norm_text, &t.text)))
        {
            return false;
        }
        if slot
            .desecrated_prefix
            .iter()
            .chain(slot.desecrated_suffix.iter())
            .any(|d| matches_norm(&d.norm_text, &d.text))
        {
            return false;
        }
        if slot
            .bloodmark
            .iter()
            .any(|bm| matches_norm(&bm.norm_text, &bm.text))
        {
            return false;
        }
        true
    }

    /// Return `Some((side, exact_range_fit))` if three adjacent lines `(a, b, c)` combine into a
    /// real 3-line hybrid template present in `poe2db_1_0.json` for `slot_key` (e.g. Body Armour
    /// `BaseLocalDefencesAndDefencePercent` such as `Stalker's` EV + ES + %EV/ES, `Grand` AR + ES +
    /// %AR/ES, or `Centurion's` AR + EV + %AR/EV).
    ///
    /// When `exact_range_fit == true`, ALL THREE rolled values simultaneously fall within the same
    /// tier's three `(lo, hi)` bounds so separate standalone prefixes (`BaseLocalDefences` +
    /// `DefencesPercent`) are NEVER falsely merged.
    pub fn match_hybrid_triple_template(
        &self,
        slot_key: &str,
        a: &str,
        b: &str,
        c: &str,
    ) -> Option<(&'static str, bool)> {
        let slot = self.slots.get(slot_key)?;
        let abc = format!("{a} + {b} + {c}");
        let norm_abc = normalize_mod_template(&abc);
        if norm_abc.is_empty() {
            return None;
        }
        if !slot.hybrid_templates.is_empty() && !slot.hybrid_templates.contains(&norm_abc) {
            return None;
        }
        let val_a = extract_mod_rolled_value(a);
        let val_b = extract_mod_rolled_value(b);
        let val_c = extract_mod_rolled_value(c);

        let fits_triple_ranges = |tmpl_text: &str| -> bool {
            let ranges = parse_all_tier_ranges(tmpl_text);
            if ranges.len() >= 3 {
                let (r0, r1, r2) = (ranges[0], ranges[1], ranges[2]);
                (val_a >= r0.0 - 1e-6 && val_a <= r0.1 + 1e-6)
                    && (val_b >= r1.0 - 1e-6 && val_b <= r1.1 + 1e-6)
                    && (val_c >= r2.0 - 1e-6 && val_c <= r2.1 + 1e-6)
            } else {
                false
            }
        };

        let check_fams = |fams: &[ModFamily]| -> Option<bool> {
            let mut matched_tmpl = false;
            for fam in fams {
                for t in &fam.tiers {
                    let matches = if !t.norm_text.is_empty() {
                        t.norm_text == norm_abc
                    } else {
                        normalize_mod_template(&t.text) == norm_abc
                    };
                    if !matches {
                        continue;
                    }
                    matched_tmpl = true;
                    if fits_triple_ranges(&t.text) {
                        return Some(true);
                    }
                }
            }
            matched_tmpl.then_some(false)
        };

        if let Some(fit) = check_fams(&slot.prefix) {
            return Some(("prefix", fit));
        }
        if let Some(fit) = check_fams(&slot.suffix) {
            return Some(("suffix", fit));
        }
        None
    }

    /// The ordinary mods one side can roll, by weight. A family whose tiers are all below `min_ilvl` keeps
    /// its best one. `blocked` lists the mod groups the item holds, on either side. Also returns how many
    /// tiers have a hidden weight.
    pub fn build_mod_pool(
        &self,
        slot_key: &str,
        side: &str,
        min_ilvl: u8,
        max_ilvl: u8,
        blocked: &HashSet<String>,
    ) -> (Vec<PooledTier>, usize) {
        let Some(slot) = self.slots.get(slot_key) else {
            return (Vec::new(), 0);
        };
        let fams = if side == "prefix" {
            &slot.prefix
        } else {
            &slot.suffix
        };
        let mut out: Vec<PooledTier> = Vec::new();
        let mut unk_tiers: Vec<PooledTier> = Vec::new();
        let mut unk = 0usize;

        for fam in fams {
            if is_blocked(&fam.family, blocked) {
                continue;
            }
            let tiered: Vec<(u8, &ModTier)> = sorted_tiers_with_rank(fam)
                .into_iter()
                .filter(|(_, t)| t.ilvl <= max_ilvl)
                .collect();
            if tiered.is_empty() {
                continue;
            }
            let mut kept: Vec<(u8, &ModTier)> = tiered
                .iter()
                .copied()
                .filter(|(_, t)| t.ilvl >= min_ilvl)
                .collect();
            if kept.is_empty() {
                // PoE2 family retention: retain all highest-rollable-ilvl tier(s) in the family
                // (preserving all tied sub-ladders such as Amulet +2 Skill tiers at ilvl 41).
                let max_roll_ilvl = tiered.iter().map(|(_, t)| t.ilvl).max().unwrap_or(0);
                for &(ti, t) in &tiered {
                    if t.ilvl == max_roll_ilvl {
                        kept.push((ti, t));
                    }
                }
            }
            for (ti, t) in kept {
                let tier_cat_mask = tier_catalyst_mask(fam, t, slot_key);
                if !t.weight_known {
                    unk += 1;
                    unk_tiers.push(PooledTier {
                        family: fam.family.clone(),
                        tier: ti,
                        ilvl: t.ilvl,
                        weight: 0,
                        text: t.text.clone(),
                        name: t.name.clone(),
                        catalyst_mask: tier_cat_mask,
                        weight_known: false,
                        desecrated_only: false,
                    });
                    continue;
                }
                if t.weight > 0 {
                    out.push(PooledTier {
                        family: fam.family.clone(),
                        tier: ti,
                        ilvl: t.ilvl,
                        weight: t.weight,
                        text: t.text.clone(),
                        name: t.name.clone(),
                        catalyst_mask: tier_cat_mask,
                        weight_known: true,
                        desecrated_only: false,
                    });
                }
            }
        }

        // Tiers with a hidden weight (e.g. Crossbow `GrenadeCooldownUse`, Dagger suffixes) stay in the pool.
        if !unk_tiers.is_empty() {
            let prior_weight = hidden_weight(out.iter().map(|p| p.weight)).unwrap_or(1000);
            for mut ut in unk_tiers {
                ut.weight = prior_weight;
                out.push(ut);
            }
        }

        out.sort_by(|a, b| {
            a.family
                .cmp(&b.family)
                .then_with(|| b.ilvl.cmp(&a.ilvl))
                .then_with(|| a.tier.cmp(&b.tier))
                .then_with(|| b.weight.cmp(&a.weight))
                .then_with(|| a.text.cmp(&b.text))
                .then_with(|| a.name.cmp(&b.name))
        });

        (out, unk)
    }

    /// Build compact exact-weight `(ModPools, unk_weights)` for `(slot_key, ilvl)` matching `rust_bridge.py::_build_slot_pools`.
    pub fn build_mod_pools(&self, slot_key: &str, ilvl: u8) -> (ModPools, usize) {
        let mut p_fam_ids: HashMap<u64, u16> = HashMap::new();
        let mut s_fam_ids: HashMap<u64, u16> = HashMap::new();
        let mut next_p_gid = 1u16;
        let mut next_s_gid = 1u16;
        let (p0, unk_p) =
            self.build_prefix_entries(slot_key, 0, ilvl, &mut p_fam_ids, &mut next_p_gid);
        let (p35, _) =
            self.build_prefix_entries(slot_key, 35, ilvl, &mut p_fam_ids, &mut next_p_gid);
        let (p40, _) =
            self.build_prefix_entries(slot_key, 40, ilvl, &mut p_fam_ids, &mut next_p_gid);
        let (p44, _) =
            self.build_prefix_entries(slot_key, 44, ilvl, &mut p_fam_ids, &mut next_p_gid);
        let (p50, _) =
            self.build_prefix_entries(slot_key, 50, ilvl, &mut p_fam_ids, &mut next_p_gid);
        let (p70, _) =
            self.build_prefix_entries(slot_key, 70, ilvl, &mut p_fam_ids, &mut next_p_gid);
        let (s0, unk_s) =
            self.build_suffix_entries(slot_key, 0, ilvl, &mut s_fam_ids, &mut next_s_gid);
        let (s35, _) =
            self.build_suffix_entries(slot_key, 35, ilvl, &mut s_fam_ids, &mut next_s_gid);
        let (s40, _) =
            self.build_suffix_entries(slot_key, 40, ilvl, &mut s_fam_ids, &mut next_s_gid);
        let (s44, _) =
            self.build_suffix_entries(slot_key, 44, ilvl, &mut s_fam_ids, &mut next_s_gid);
        let (s50, _) =
            self.build_suffix_entries(slot_key, 50, ilvl, &mut s_fam_ids, &mut next_s_gid);
        let (s70, _) =
            self.build_suffix_entries(slot_key, 70, ilvl, &mut s_fam_ids, &mut next_s_gid);
        let none = HashSet::new();
        let caps = self.build_slot_capabilities(slot_key);
        let tier_table = self.build_tier_table(slot_key);

        (
            ModPools {
                p0,
                p35,
                p40,
                p44,
                p50,
                p70,
                s0,
                s35,
                s40,
                s44,
                s50,
                s70,
                ordinary_families: ["prefix", "suffix"].map(|side| {
                    let (pool, _) = self.build_mod_pool(slot_key, side, 0, ilvl, &none);
                    let families: BTreeSet<String> = pool.into_iter().map(|t| t.family).collect();
                    families.into_iter().collect()
                }),
                desecrated_only: ["prefix", "suffix"]
                    .map(|side| self.desecrated_only_pool(slot_key, side, None, ilvl, &none)),
                caps,
                tier_table,
            },
            unk_p + unk_s,
        )
    }

    /// The Desecrated-only mods the Well of Souls can offer on one side, or only those of `lord`
    /// (`"ulaman"`, `"amanamu"`, `"kurgal"`). `blocked` lists the mod groups the item holds, on either side.
    pub fn desecrated_only_pool(
        &self,
        slot_key: &str,
        side: &str,
        lord: Option<&str>,
        ilvl: u8,
        blocked: &HashSet<String>,
    ) -> Vec<PooledTier> {
        let Some(slot) = self.slots.get(slot_key) else {
            return Vec::new();
        };
        let src = if side.eq_ignore_ascii_case("prefix") {
            &slot.desecrated_prefix
        } else {
            &slot.desecrated_suffix
        };
        let lord = lord.unwrap_or_default().trim().to_ascii_lowercase();
        let mods: Vec<(&DesecratedMod, u8)> = src
            .iter()
            .map(|m| (m, if m.ilvl > 0 { m.ilvl } else { 65 }))
            .filter(|(m, min)| {
                *min <= ilvl.max(1) && m.lord.to_ascii_lowercase().contains(&lord) && !is_blocked(&m.family, blocked)
            })
            .collect();
        let known = |m: &DesecratedMod| m.weight_known && m.weight > 0;
        let hidden =
            hidden_weight(mods.iter().filter(|(m, _)| known(m)).map(|(m, _)| m.weight)).unwrap_or(HIDDEN_WEIGHT);
        let mut out: Vec<PooledTier> = mods
            .into_iter()
            .map(|(m, min)| PooledTier {
                family: m.family.clone(),
                tier: 1,
                ilvl: min,
                weight: if known(m) { m.weight } else { hidden },
                text: m.text.clone(),
                name: if m.lord.is_empty() { "Desecrated".to_string() } else { m.lord.clone() },
                catalyst_mask: tags_to_catalyst_mask(&m.tags),
                weight_known: known(m),
                desecrated_only: true,
            })
            .collect();
        out.sort_by(|a, b| {
            a.family
                .cmp(&b.family)
                .then_with(|| b.ilvl.cmp(&a.ilvl))
                .then_with(|| b.weight.cmp(&a.weight))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.text.cmp(&b.text))
        });
        out
    }

    pub fn build_slot_capabilities(&self, slot_key: &str) -> SlotCapabilities {
        let slot_id = slot_key_to_id(slot_key);
        if !self.has_capability_tables {
            return SlotCapabilities::fallback(slot_id, Some(slot_key));
        }
        let Some(slot) = self.slots.get(slot_key) else {
            return SlotCapabilities::fallback(slot_id, Some(slot_key));
        };

        let mut caps = SlotCapabilities {
            initialized: true,
            from_poe2db: true,
            has_desecrated_p: !slot.desecrated_prefix.is_empty(),
            has_desecrated_s: !slot.desecrated_suffix.is_empty(),
            ..SlotCapabilities::default()
        };

        // 1 & 2. Dynamically load ALL slot-legal Greater Essences + Perfect Essences / Corrupted Essences / Alloys
        // directly from `poe2db_1_0.json` (deduplicated by (name, side, fam)).
        // Also populate `cycle_essences[side]` with ALL non-Abyss, non-Breach `perfect_essence` / `alloy`
        // entries per side (including `FAM_DEAD_P`/`FAM_DEAD_S` scrubbers like `Perfect Essence of the Body`,
        // `Perfect Essence of Ruin`, `Perfect Essence of Command`, `Runic Alloy`, `Expansive Alloy`, etc.)
        // without bloating `ACT_ESSENCE_RARE`.
        let mut ess_map: HashMap<(String, u8, u8), EssenceEntry> = HashMap::new();
        let mut cycle_maps: [HashMap<String, CycleEssenceEntry>; 2] =
            [HashMap::new(), HashMap::new()];
        let mut push_essence = |e: &EssenceMod, is_greater: bool, is_perfect: bool| {
            let name_trim = e.name.trim();
            if name_trim.is_empty()
                || name_trim.eq_ignore_ascii_case("Essence of the Abyss")
            {
                return;
            }
            let side = if e.side.eq_ignore_ascii_case("prefix") {
                0u8
            } else {
                1u8
            };
            let low = e.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&e.text);
            let tier = if is_perfect { 1u8 } else { 2u8 };
            let (fam_id, val) = if low.contains("effect of socketed augment") {
                (FAM_HORROR, if mid_val > 0 { mid_val } else { 25 })
            } else if low.contains("melee splash")
                || low.contains("to maximum quality")
                || low.contains("maximum quality is 40%")
            {
                (
                    FAM_CRAFTED_CHASE,
                    if low.contains("maximum quality") {
                        if mid_val > 0 { mid_val } else { 20 }
                    } else {
                        1
                    },
                )
            } else {
                let (cfam, cval) =
                    classify_universal_mod(side, &low, &e.family, tier, mid_val, slot_key);
                let fid = family_name_to_id(cfam).unwrap_or(if side == 0 {
                    FAM_DEAD_P
                } else {
                    FAM_DEAD_S
                });
                (fid, cval)
            };
            // Retain every non-Breach, non-Abyss `perfect_essence` / `alloy` for the Double-Fracture
            // Essence-Desecration Cycle scrubber pool (even when `fam_id` is `FAM_DEAD_P`/`FAM_DEAD_S`).
            if is_perfect && !name_trim.eq_ignore_ascii_case("Essence of the Breach") {
                let ckey = name_trim.to_ascii_lowercase();
                cycle_maps[side as usize]
                    .entry(ckey)
                    .or_insert_with(|| CycleEssenceEntry {
                        name: name_trim.to_string(),
                        family_str: e.family.clone(),
                        fam_id,
                    });
            }
            if fam_id == FAM_DEAD_P || fam_id == FAM_DEAD_S {
                return;
            }
            let entry = EssenceEntry {
                name: name_trim.to_string(),
                side,
                fam: fam_id,
                tier,
                ilvl: e.ilvl.max(1),
                val,
                is_greater,
                is_perfect,
                is_alloy: e.is_alloy,
                mod_text: e.text.clone(),
            };
            let key = (name_trim.to_ascii_lowercase(), side, fam_id);
            match ess_map.get_mut(&key) {
                Some(existing) => {
                    if entry.val > existing.val {
                        *existing = entry;
                    }
                }
                None => {
                    ess_map.insert(key, entry);
                }
            }
        };

        for e in &slot.essence {
            if e.name.starts_with("Greater ") {
                push_essence(e, true, false);
            }
        }
        for e in &slot.perfect_essence {
            push_essence(e, false, true);
        }

        let mut essences: Vec<EssenceEntry> = ess_map.into_values().collect();
        essences.sort_by(|a, b| {
            a.side
                .cmp(&b.side)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.fam.cmp(&b.fam))
        });
        caps.essences = essences;
        for (dst, cmap) in caps.cycle_essences.iter_mut().zip(cycle_maps.iter_mut()) {
            let mut list: Vec<CycleEssenceEntry> = cmap.drain().map(|(_, v)| v).collect();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            *dst = list;
        }

        // 3. Bloodmarks straight from poe2db `bloodmark` table (enforcing PoE2 1.0.1 Mods.datc64 Domain=30 slot pools:
        //    Eldra = Armour (Helmet/Body/Gloves/Boots) + Focus / Shield (Tower/Crest/Targe) / Buckler;
        //    Komaki = Weapons incl. Sceptre, Crossbow, Quarterstaff, Spear, Talisman & Trap (0 Domain=30 mods on Quiver/Axe/Claw/Flail);
        //    Sevira = Belt + Amulet `conquerors_vampire_mod`; Rithva = Ring + Amulet `conquerors_maraketh_mod`;
        //    Bloodstone of Sevira = Jewels `conquerors_vampire_jewel_mod` with no ilvl 65 gate).
        let bloodmark_allowed = slot_id != SLOT_QUIVER
            && !matches!(
                slot_key,
                "One-Hand Axe" | "Two-Hand Axe" | "Claw" | "Flail"
            );
        if bloodmark_allowed && !slot.bloodmark.is_empty() {
            let build_bm_outcomes = |entries: &[&BloodmarkMod], min_floor: u8| -> (u8, u8, Vec<(f64, u64)>) {
                if entries.is_empty() {
                    return (0, 0, Vec::new());
                }
                let n = entries.len();
                let raw_min = entries
                    .iter()
                    .map(|b| b.ilvl)
                    .filter(|&v| v > 0)
                    .min()
                    .unwrap_or(65);
                let min_ilvl = raw_min.max(min_floor);
                let mut known_w: Vec<u32> = entries
                    .iter()
                    .filter(|b| b.weight_known && b.weight > 0)
                    .map(|b| b.weight)
                    .collect();
                let fallback_w: f64 = if known_w.is_empty() {
                    1.0
                } else {
                    known_w.sort_unstable();
                    known_w[known_w.len() / 2].max(1) as f64
                };
                let mut weights: HashMap<u64, f64> = HashMap::new();
                let mut total_w = 0.0f64;
                for bm in entries {
                    let bw = if bm.weight_known && bm.weight > 0 {
                        bm.weight as f64
                    } else {
                        fallback_w
                    };
                    let low = bm.text.to_ascii_lowercase();
                    let mid = extract_midpoint_int(&bm.text);
                    let tok = if low.contains("grants skill: decompose") {
                        pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                    } else if low.contains("cannot be frozen") {
                        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)
                    } else if low.contains("immune to chill") {
                        pack_mod(1, FAM_ELDRA_S, 1, 65, 1, FLG_FRAC)
                    } else if low.contains("skill reservation efficiency")
                        || low.contains("reservation efficiency of skills")
                        || low.contains("increased bonuses gained from left equipped ring")
                        || low.contains("increased bonuses gained from right equipped ring")
                        || bm.family.eq_ignore_ascii_case("RingBonuses")
                        || low.contains("mage's legacy")
                        || bm.family.eq_ignore_ascii_case("MagesLegacy")
                        || low.contains("critical strikes have culling strike")
                        || low.contains("strikes deal splash damage")
                        || low.contains("sand disks are vampiric")
                        || low.contains("maximum life as extra maximum energy shield")
                        || (matches!(slot_id, SLOT_FOCUS | SLOT_SHIELD)
                            && (low.contains("reduced critical damage bonus")
                                || low.contains("increased cooldown recovery rate")
                                || (low.contains("maximum number of summoned totems")
                                    && !low.contains("which cast"))
                                || low.contains("maximum block chance")))
                    {
                        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)
                    } else if low.contains("corrupted blood cannot be inflicted") {
                        pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_FRAC)
                    } else if low.contains("grants skill:") {
                        // On Body Armour, niche `Grants Skill: Withering Presence` / `Heart of Ice`
                        // are NOT equivalent to Boots `Cannot be Frozen`; demote to `FAM_ELDRA_DECOMP`
                        // so Bloodvial of Eldra never produces a phantom `+34d` spike on ES+Spirit chests.
                        if slot_id == SLOT_BODY {
                            pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                        } else {
                            pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC)
                        }
                    } else if low.contains("charm slot") {
                        pack_mod(1, FAM_CHARM_SLOTS, 1, 65, mid.max(1), FLG_FRAC)
                    } else {
                        let (cfam, cval) =
                            classify_universal_mod(1, &low, &bm.family, 1, mid, slot_key);
                        let fid = family_name_to_id(cfam).unwrap_or(FAM_ELDRA_DECOMP);
                        if fid == FAM_DEAD_S {
                            pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                        } else {
                            pack_mod(1, fid, 1, 65, cval, FLG_FRAC)
                        }
                    };
                    *weights.entry(tok).or_insert(0.0) += bw;
                    total_w += bw;
                }
                let inv = if total_w > 0.0 {
                    1.0 / total_w
                } else {
                    1.0 / (n as f64)
                };
                let mut outcomes: Vec<(f64, u64)> = weights
                    .into_iter()
                    .map(|(tok, w)| (w * inv, tok))
                    .collect();
                outcomes.sort_by_key(|&(_, tok)| tok);
                (n.min(255) as u8, min_ilvl, outcomes)
            };

            if slot_id == SLOT_AMULET {
                // Amulet supports BOTH Bloodvial of Rithva (`conquerors_maraketh_mod`)
                // AND Bloodvial of Sevira (`conquerors_vampire_mod`)!
                let rithva_entries: Vec<&BloodmarkMod> = slot
                    .bloodmark
                    .iter()
                    .filter(|b| {
                        b.tags.is_empty()
                            || b.tags
                                .iter()
                                .any(|t| t.eq_ignore_ascii_case("conquerors_maraketh_mod"))
                    })
                    .collect();
                let sevira_entries: Vec<&BloodmarkMod> = slot
                    .bloodmark
                    .iter()
                    .filter(|b| {
                        b.tags
                            .iter()
                            .any(|t| t.eq_ignore_ascii_case("conquerors_vampire_mod"))
                    })
                    .collect();
                let (rc, rm, ro) = build_bm_outcomes(&rithva_entries, 65);
                caps.bloodmark_count = rc;
                caps.bloodmark_min_ilvl = rm;
                caps.bloodmark_outcomes = ro;
                let (sc, sm, so) = build_bm_outcomes(&sevira_entries, 65);
                caps.sevira_bloodmark_count = sc;
                caps.sevira_bloodmark_min_ilvl = sm;
                caps.sevira_bloodmark_outcomes = so;
            } else if slot_key == "Buckler" {
                // Buckler uses Bloodvial of Eldra (`conquerors_ezomyte_mod`, 4 mods),
                // filtering out `conquerors_karui_mod` (Komaki) entries.
                let eldra_entries: Vec<&BloodmarkMod> = slot
                    .bloodmark
                    .iter()
                    .filter(|b| {
                        b.tags.is_empty()
                            || b.tags
                                .iter()
                                .any(|t| t.eq_ignore_ascii_case("conquerors_ezomyte_mod"))
                    })
                    .collect();
                let (c, m, o) = build_bm_outcomes(&eldra_entries, 65);
                caps.bloodmark_count = c;
                caps.bloodmark_min_ilvl = m;
                caps.bloodmark_outcomes = o;
            } else {
                let all_entries: Vec<&BloodmarkMod> = slot.bloodmark.iter().collect();
                // PoE2 1.0: Bloodvial of Sevira (Belts & Amulets), Eldra, Rithva, Komaki all have mod ilvl 65+
                // (75 is currency drop level, NOT item level gate); Bloodstone of Sevira on Jewels has no ilvl 65 gate.
                let min_floor = if slot_id == SLOT_JEWEL { 1 } else { 65 };
                let (c, m, o) = build_bm_outcomes(&all_entries, min_floor);
                caps.bloodmark_count = c;
                caps.bloodmark_min_ilvl = m;
                caps.bloodmark_outcomes = o;
            }
        } else if slot_id == SLOT_JEWEL {
            // Verified PoE2 1.0.1 ConquerorsCurrencyTypes.datc64: `Bloodstone of Sevira` is legal on
            // Magic/Rare Jewels (`conquerors_vampire_jewel_mod`, no `min_mod_ilvl` gate) even when
            // `poe2db_1_0.json` has an empty `bloodmark` array for Jewel slots. Use a conservative
            // `FAM_ELDRA_DECOMP` outcome so legality is accurate with zero phantom EV inflation.
            caps.bloodmark_count = 1;
            caps.bloodmark_min_ilvl = 1;
            caps.bloodmark_outcomes = vec![(1.0, pack_mod(1, FAM_ELDRA_DECOMP, 1, 1, 0, FLG_FRAC))];
        }

        caps
    }

    fn build_prefix_entries(
        &self,
        slot_key: &str,
        min_ilvl: u8,
        max_ilvl: u8,
        fam_hash_ids: &mut HashMap<u64, u16>,
        next_gid: &mut u16,
    ) -> (Vec<PoolEntry>, usize) {
        let empty = HashSet::new();
        let (pool, unk) = self.build_mod_pool(slot_key, "prefix", min_ilvl, max_ilvl, &empty);
        if pool.is_empty() {
            return (Vec::new(), unk);
        }

        struct Bucket {
            w: u64,
            val_sum: u64,
            ilvl_sum: u64,
            fam: &'static str,
            tier: u8,
            catalyst_mask: u16,
            group_id: u16,
        }

        let is_es_armour = matches!(
            slot_key,
            "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Body Armour (INT)" | "Focus"
        );
        let is_armour_slot = slot_category(slot_key_to_id(slot_key)) == CAT_ARMOUR;
        let mut buckets: HashMap<(&'static str, u8, u16), Bucket> = HashMap::new();

        for m in &pool {
            let fhash = crate::state::fnv1a_lower_hash(&m.family);
            let gid = *fam_hash_ids.entry(fhash).or_insert_with(|| {
                let id = *next_gid;
                *next_gid = next_gid.saturating_add(1);
                id
            });
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let w = m.weight as u64;
            let low = m.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&m.text);

            let (bkey, rec_fam, val): ((&'static str, u8, u16), &'static str, u16) =
                if m.family == "MovementVelocity" {
                    let v = if t == 1 {
                        35
                    } else if t == 2 {
                        30
                    } else if t == 3 {
                        25
                    } else {
                        mid_val.min(20)
                    };
                    (("MovementVelocity", t, gid), "MovementVelocity", v)
                } else if is_es_armour && m.family == "BaseLocalDefences" {
                    (
                        ("BaseLocalDefences", t.min(2), gid),
                        "BaseLocalDefences",
                        mid_val,
                    )
                } else if is_es_armour && m.family == "DefencesPercent" {
                    (("DefencesPercent", t.min(4), gid), "DefencesPercent", mid_val)
                } else if is_armour_slot && m.family == "BaseLocalDefencesAndDefencePercent" {
                    let pct_mid = extract_pct_before_increased(&m.text).unwrap_or(mid_val);
                    (
                        ("BaseLocalDefencesAndDefencePercent", t.min(3), gid),
                        "BaseLocalDefencesAndDefencePercent",
                        pct_mid,
                    )
                } else if is_armour_slot
                    && matches!(
                        m.family.as_str(),
                        "DefencesPercentAndStunThreshold"
                            | "BaseLocalDefencesAndLife"
                            | "BaseLocalDefencesAndMana"
                    )
                {
                    let static_fam: &'static str = match m.family.as_str() {
                        "DefencesPercentAndStunThreshold" => "DefencesPercentAndStunThreshold",
                        "BaseLocalDefencesAndLife" => "BaseLocalDefencesAndLife",
                        _ => "BaseLocalDefencesAndMana",
                    };
                    ((static_fam, if t <= 2 { 1 } else { 3 }, gid), static_fam, mid_val)
                } else {
                    let (cfam, cval) =
                        classify_universal_mod(0, &low, &m.family, t, mid_val, slot_key);
                    if cfam == "Dead_P" {
                        (("Dead_P", if mi >= 50 { 1 } else { 3 }, gid), "Dead_P", 0)
                    } else {
                        let tb = if t <= 2 {
                            1
                        } else if t <= 4 {
                            3
                        } else {
                            5
                        };
                        ((cfam, tb, gid), cfam, cval)
                    }
                };

            let entry = buckets.entry(bkey).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam: rec_fam,
                tier: t,
                catalyst_mask: 0,
                group_id: gid,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
            entry.catalyst_mask |= m.catalyst_mask;
        }

        let mut out: Vec<PoolEntry> = buckets
            .into_values()
            .filter(|b| b.w > 0)
            .map(|b| {
                let avg_val = ((b.val_sum as f64) / (b.w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((b.ilvl_sum as f64) / (b.w as f64)).round().clamp(0.0, 127.0) as u8;
                let fam_id = family_name_to_id(b.fam).unwrap_or(FAM_DEAD_P);
                PoolEntry {
                    weight: b.w as f64,
                    mod_u64: pack_mod(0, fam_id, b.tier.min(15), avg_ilvl, avg_val, 0),
                    catalyst_mask: b.catalyst_mask,
                    group_id: b.group_id,
                }
            })
            .collect();
        out.sort_by_key(|e| (e.mod_u64, e.group_id));
        (out, unk)
    }

    fn build_suffix_entries(
        &self,
        slot_key: &str,
        min_ilvl: u8,
        max_ilvl: u8,
        fam_hash_ids: &mut HashMap<u64, u16>,
        next_gid: &mut u16,
    ) -> (Vec<PoolEntry>, usize) {
        let empty = HashSet::new();
        let (pool, unk) = self.build_mod_pool(slot_key, "suffix", min_ilvl, max_ilvl, &empty);
        if pool.is_empty() {
            return (Vec::new(), unk);
        }

        struct Bucket {
            w: u64,
            val_sum: u64,
            ilvl_sum: u64,
            fam: &'static str,
            tier: u8,
            catalyst_mask: u16,
            group_id: u16,
        }

        let mut buckets: HashMap<(&'static str, u8, u16), Bucket> = HashMap::new();

        for m in &pool {
            let fhash = crate::state::fnv1a_lower_hash(&m.family);
            let gid = *fam_hash_ids.entry(fhash).or_insert_with(|| {
                let id = *next_gid;
                *next_gid = next_gid.saturating_add(1);
                id
            });
            let low = m.text.to_ascii_lowercase();
            let w = m.weight as u64;
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let hi_flag = u8::from(mi >= 50);

            let mid_val = extract_midpoint_int(&m.text);
            let (cfam, cval) = classify_universal_mod(1, &low, &m.family, t, mid_val, slot_key);
            let (fam, tier, val): (&'static str, u8, u16) = if cfam == "Dead_S" {
                ("Dead_S", 4, 0)
            } else {
                let bt = if t <= 2 {
                    1
                } else if t <= 4 {
                    3
                } else {
                    t
                };
                (cfam, bt, cval)
            };

            let entry = buckets.entry((fam, hi_flag, gid)).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam,
                tier,
                catalyst_mask: 0,
                group_id: gid,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
            entry.catalyst_mask |= m.catalyst_mask;
        }

        let mut out: Vec<PoolEntry> = buckets
            .into_values()
            .filter(|b| b.w > 0)
            .map(|b| {
                let avg_val = ((b.val_sum as f64) / (b.w as f64)).round().clamp(0.0, 1023.0) as u16;
                let fam_id = family_name_to_id(b.fam).unwrap_or(FAM_DEAD_S);
                // Dead suffixes only need to be told apart as high (>=50) or low level.
                let avg_ilvl = if fam_id == FAM_DEAD_S {
                    if ((b.ilvl_sum as f64) / (b.w as f64)).round() >= 50.0 {
                        55
                    } else {
                        25
                    }
                } else {
                    ((b.ilvl_sum as f64) / (b.w as f64)).round().clamp(0.0, 127.0) as u8
                };
                PoolEntry {
                    weight: b.w as f64,
                    mod_u64: pack_mod(1, fam_id, b.tier.min(15), avg_ilvl, avg_val, 0),
                    catalyst_mask: b.catalyst_mask,
                    group_id: b.group_id,
                }
            })
            .collect();
        out.sort_by_key(|e| (e.mod_u64, e.group_id));
        (out, unk)
    }

    /// Build exact `(side, fam_id, tier, ilvl, val)` tier table directly from `poe2db_1_0.json`
    /// so `ACT_UPGRADE_FM` (+1 tier Upgrading Forgemarks) uses true `poe2db` tier values instead of
    /// a hardcoded multiplier.
    fn build_tier_table(&self, slot_key: &str) -> Vec<(u8, u8, u8, u8, u16)> {
        let Some(slot) = self.slots.get(slot_key) else {
            return Vec::new();
        };
        let mut best: HashMap<(u8, u8, u8), (u8, u16)> = HashMap::new();
        for (side, fams) in [(0u8, &slot.prefix), (1u8, &slot.suffix)] {
            for fam in fams {
                for (tier, t) in sorted_tiers_with_rank(fam) {
                    let low = t.text.to_ascii_lowercase();
                    let mid = extract_midpoint_int(&t.text);
                    let (cfam, cval) =
                        classify_universal_mod(side, &low, &fam.family, tier, mid, slot_key);
                    let Some(fid) = family_name_to_id(cfam) else {
                        continue;
                    };
                    if fid == FAM_DEAD_P || fid == FAM_DEAD_S {
                        continue;
                    }
                    let key = (side, fid, tier);
                    let entry = best.entry(key).or_insert((t.ilvl, cval));
                    if cval > entry.1 || (cval == entry.1 && t.ilvl > entry.0) {
                        *entry = (t.ilvl, cval);
                    }
                }
            }
        }
        let mut out: Vec<(u8, u8, u8, u8, u16)> = best
            .into_iter()
            .map(|((side, fid, tier), (ilvl, val))| (side, fid, tier, ilvl, val))
            .collect();
        out.sort_unstable();
        out
    }
}

pub(crate) fn reverse_two_part_hybrid(text: &str) -> Option<String> {
    let mut parts = text.split(" + ");
    let a = parts.next()?;
    let b = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{b} + {a}"))
}

/// Canonical sub-ladder key for assigning PoE2 tier ranks (`T1..T15`) within a `ModFamily`.
///
/// Multi-stat families such as Amulet `IncreaseSocketedGemLevel` (`+3 Spell`, `+3 Minion`,
/// `+3 Trap`, `+3 Melee`, `+3 Projectile`), Wand/Staff elemental `+Spell`, and
/// `ReducedAilmentDuration` (`Shock`, `Chill`, `Freeze`) share a single mutually-exclusive
/// `family` string but each distinct stat template has its OWN independent `T1..Tk` tier ladder.
/// Normalizes singular/plural `"an additional <noun>"` vs `"# additional <nouns>"` so Crossbow
/// `AdditionalAmmo` (`Loads 2 additional bolts` T1 / `Loads an additional bolt` T2) stays one ladder.
fn mod_subladder_key(text: &str) -> String {
    let mut norm = normalize_mod_template(text);
    if norm.contains(" an additional ") {
        norm = norm.replace(" an additional ", " # additional ");
    } else if let Some(rest) = norm.strip_prefix("an additional ") {
        norm = format!("# additional {rest}");
    }
    if let Some(pos) = norm.find("# additional ") {
        let word_start = pos + "# additional ".len();
        let word_end = norm[word_start..]
            .find(' ')
            .map_or(norm.len(), |rel| word_start + rel);
        if word_end > word_start + 2 && norm.as_bytes()[word_end - 1] == b's' {
            norm.remove(word_end - 1);
        }
    }
    norm
}

fn sorted_tiers_with_rank(fam: &ModFamily) -> Vec<(u8, &ModTier)> {
    if fam.tiers.iter().all(|t| t.tier_rank > 0) {
        let mut out: Vec<(u8, &ModTier)> =
            fam.tiers.iter().map(|t| (t.tier_rank, t)).collect();
        out.sort_by(|a, b| {
            b.1.ilvl
                .cmp(&a.1.ilvl)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| b.1.weight.cmp(&a.1.weight))
                .then_with(|| a.1.text.cmp(&b.1.text))
                .then_with(|| a.1.name.cmp(&b.1.name))
        });
        return out;
    }
    let mut subladders: BTreeMap<String, Vec<&ModTier>> = BTreeMap::new();
    for t in &fam.tiers {
        subladders
            .entry(mod_subladder_key(&t.text))
            .or_default()
            .push(t);
    }
    let mut out: Vec<(u8, &ModTier)> = Vec::with_capacity(fam.tiers.len());
    for mut tiers in subladders.into_values() {
        tiers.sort_by(|a, b| {
            b.ilvl
                .cmp(&a.ilvl)
                .then_with(|| b.weight.cmp(&a.weight))
                .then_with(|| a.text.cmp(&b.text))
                .then_with(|| a.name.cmp(&b.name))
        });
        for (i, t) in tiers.into_iter().enumerate() {
            out.push(((i + 1).min(15) as u8, t));
        }
    }
    out.sort_by(|a, b| {
        b.1.ilvl
            .cmp(&a.1.ilvl)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| b.1.weight.cmp(&a.1.weight))
            .then_with(|| a.1.text.cmp(&b.1.text))
            .then_with(|| a.1.name.cmp(&b.1.name))
    });
    out
}

/// Extract ALL parenthesized `(lo, hi)` numeric ranges (including decimals like `(0.43—0.48)` or
/// `(8—8.9)`) from a `poe2db` tier template.
fn parse_all_tier_ranges(text: &str) -> Vec<(f64, f64)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if chars[i] == '(' {
            let mut j = i + 1;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            let a_start = j;
            let mut seen_dot_a = false;
            while j < n && (chars[j].is_ascii_digit() || (!seen_dot_a && chars[j] == '.')) {
                if chars[j] == '.' {
                    seen_dot_a = true;
                }
                j += 1;
            }
            let a_has_digit = chars[a_start..j].iter().any(|c| c.is_ascii_digit());
            if a_has_digit {
                let a_str: String = chars[a_start..j].iter().collect();
                while j < n && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < n && matches!(chars[j], '-' | '–' | '—') {
                    j += 1;
                    while j < n && chars[j].is_whitespace() {
                        j += 1;
                    }
                    let b_start = j;
                    let mut seen_dot_b = false;
                    while j < n && (chars[j].is_ascii_digit() || (!seen_dot_b && chars[j] == '.')) {
                        if chars[j] == '.' {
                            seen_dot_b = true;
                        }
                        j += 1;
                    }
                    let b_has_digit = chars[b_start..j].iter().any(|c| c.is_ascii_digit());
                    while j < n && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if b_has_digit
                        && j < n
                        && chars[j] == ')'
                        && let (Ok(a), Ok(b)) = (
                            a_str.parse::<f64>(),
                            chars[b_start..j].iter().collect::<String>().parse::<f64>(),
                        )
                    {
                        out.push((a.min(b), a.max(b)));
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out
}

/// Extract `(lo, hi)` bounds around `" to "` for flat added damage templates such as
/// `"Adds (93—119) to (142—182) Physical Damage"`, `"Adds 1 to (40—55) Lightning Damage"`, or
/// `"Allies in your Presence deal (25—29) to (39—45) added Attack Fire Damage"`.
/// Returns the overall midpoint range `(0.5 * (a_lo + b_lo), 0.5 * (a_hi + b_hi))`.
fn parse_added_damage_midpoint_range(text: &str) -> Option<(f64, f64)> {
    let low = text.to_ascii_lowercase();
    let start_pos = if let Some(p) = low.find("adds ") {
        p + "adds ".len()
    } else if let Some(p) = low.find("deal ")
        && low[p..].contains(" added")
    {
        p + "deal ".len()
    } else {
        return None;
    };
    let rest = &text[start_pos..];
    let rest_low = rest.to_ascii_lowercase();
    let to_pos = rest_low.find(" to ")?;
    let lhs = rest[..to_pos].trim();
    let rhs = rest[to_pos + 4..].trim();

    let parse_side = |s: &str| -> Option<(f64, f64)> {
        if let Some(&r) = parse_all_tier_ranges(s).first() {
            return Some(r);
        }
        // Single constant value like `1` in `Adds 1 to (40—55)`
        let v = extract_mod_rolled_value(s);
        (v > 0.0).then_some((v, v))
    };

    let (a_lo, a_hi) = parse_side(lhs)?;
    let (b_lo, b_hi) = parse_side(rhs)?;
    Some((0.5 * (a_lo + b_lo), 0.5 * (a_hi + b_hi)))
}

/// Extract the `(lo, hi)` numeric range (`f64`, supporting decimals and flat added damage midpoints)
/// from a `poe2db` tier template (e.g. `"(46—50)%"` -> `(46.0, 50.0)`, `"(8—8.9)%"` -> `(8.0, 8.9)`,
/// `"Adds (93—119) to (142—182)"` -> `(117.5, 150.5)`, or `"+2 to Level..."` -> `(2.0, 2.0)`).
pub fn parse_tier_first_range(text: &str) -> Option<(f64, f64)> {
    if let Some(added_rng) = parse_added_damage_midpoint_range(text) {
        return Some(added_rng);
    }
    if let Some(&first_rng) = parse_all_tier_ranges(text).first() {
        return Some(first_rng);
    }
    let val = extract_mod_rolled_value(text);
    (val > 0.0).then_some((val, val))
}

/// O(1) indexed wrapper over [`match_template_in_families_with_tier`] when `norm_index` has been
/// precomputed by [`SlotModDb::build_caches`], falling back to full scan if the index is empty.
fn match_template_in_families_indexed(
    fams: &[ModFamily],
    norm_index: &HashMap<String, Vec<(usize, usize)>>,
    target_tmpl: &str,
    rev_tmpl: Option<&str>,
    rolled_val: f64,
) -> Option<(String, u8, u8, f64)> {
    if norm_index.is_empty() {
        return match_template_in_families_with_tier(fams, target_tmpl, rev_tmpl, rolled_val);
    }
    let mut best_exact: Option<(String, u8, u8)> = None;
    let mut best_close: Option<(f64, String, u8, u8)> = None;
    let mut visit_key = |key: &str| {
        let Some(hits) = norm_index.get(key) else {
            return;
        };
        for &(fam_idx, tier_idx) in hits {
            let fam = &fams[fam_idx];
            let t = &fam.tiers[tier_idx];
            let tier = t.tier_rank.max(1);
            if rolled_val > 0.0
                && let Some((lo, hi)) = t.first_range.or_else(|| parse_tier_first_range(&t.text))
            {
                if rolled_val >= lo - 1e-6 && rolled_val <= hi + 1e-6 {
                    if best_exact.as_ref().is_none_or(|b| t.ilvl > b.1) {
                        best_exact = Some((fam.family.clone(), t.ilvl, tier));
                    }
                    continue;
                }
                let dist = if rolled_val < lo {
                    lo - rolled_val
                } else {
                    rolled_val - hi
                };
                if best_close.as_ref().is_none_or(|b| {
                    dist < b.0 - 1e-9 || ((dist - b.0).abs() <= 1e-9 && t.ilvl > b.2)
                }) {
                    best_close = Some((dist, fam.family.clone(), t.ilvl, tier));
                }
            } else if best_close.as_ref().is_none_or(|b| t.ilvl > b.2) {
                best_close = Some((1e9, fam.family.clone(), t.ilvl, tier));
            }
        }
    };
    visit_key(target_tmpl);
    if let Some(rt) = rev_tmpl
        && rt != target_tmpl
    {
        visit_key(rt);
    }
    best_exact
        .map(|(f, i, tr)| (f, i, tr, 0.0))
        .or_else(|| best_close.map(|(d, f, i, tr)| (f, i, tr, d)))
}

/// Match a normalized modifier template + rolled `f64` value against a list of `poe2db` [`ModFamily`]
/// entries, returning `(family, ilvl, tier, distance)` for the tier whose range contains `rolled_val`
/// (or closest tier).
pub(crate) fn match_template_in_families_with_tier(
    fams: &[ModFamily],
    target_tmpl: &str,
    rev_tmpl: Option<&str>,
    rolled_val: f64,
) -> Option<(String, u8, u8, f64)> {
    let mut best_exact: Option<(String, u8, u8)> = None;
    let mut best_close: Option<(f64, String, u8, u8)> = None;
    let mut check_tier = |fam_name: &str, tier: u8, t: &ModTier| {
        let matches = if !t.norm_text.is_empty() {
            t.norm_text == target_tmpl || rev_tmpl.is_some_and(|rt| t.norm_text == rt)
        } else {
            let norm = normalize_mod_template(&t.text);
            norm == target_tmpl || rev_tmpl.is_some_and(|rt| norm == rt)
        };
        if !matches {
            return;
        }
        if rolled_val > 0.0
            && let Some((lo, hi)) = parse_tier_first_range(&t.text)
        {
            if rolled_val >= lo - 1e-6 && rolled_val <= hi + 1e-6 {
                if best_exact.as_ref().is_none_or(|b| t.ilvl > b.1) {
                    best_exact = Some((fam_name.to_string(), t.ilvl, tier));
                }
                return;
            }
            let dist = if rolled_val < lo {
                lo - rolled_val
            } else {
                rolled_val - hi
            };
            if best_close
                .as_ref()
                .is_none_or(|b| dist < b.0 - 1e-9 || ((dist - b.0).abs() <= 1e-9 && t.ilvl > b.2))
            {
                best_close = Some((dist, fam_name.to_string(), t.ilvl, tier));
            }
        } else if best_close.as_ref().is_none_or(|b| t.ilvl > b.2) {
            best_close = Some((1e9, fam_name.to_string(), t.ilvl, tier));
        }
    };
    for fam in fams {
        let cached = fam.tiers.iter().all(|t| t.tier_rank > 0);
        if cached {
            for t in &fam.tiers {
                check_tier(&fam.family, t.tier_rank, t);
            }
        } else {
            for (tier, t) in sorted_tiers_with_rank(fam) {
                check_tier(&fam.family, tier, t);
            }
        }
    }
    best_exact
        .map(|(f, i, tr)| (f, i, tr, 0.0))
        .or_else(|| best_close.map(|(d, f, i, tr)| (f, i, tr, d)))
}

#[cfg(test)]
mod wave4a_poe2db_tests {
    use super::*;

    #[test]
    fn suffix_entries_preserve_distinct_group_ids_per_poe2db_family() {
        let json = r#"{
            "Ring": {
                "prefix": [],
                "suffix": [
                    {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]},
                    {"family": "ColdResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of Ice"}]},
                    {"family": "LightningResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance", "name": "of the Tempest"}]},
                    {"family": "Strength", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(25—30) to Strength", "name": "of the Titan"}]},
                    {"family": "Dexterity", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(25—30) to Dexterity", "name": "of the Falcon"}]},
                    {"family": "Intelligence", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}]}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load suffix gid test db");
        let (pools, _) = db.build_mod_pools("Ring", 82);
        let gids: HashSet<u16> = pools.s0.iter().map(|e| e.group_id).collect();
        assert_eq!(
            gids.len(),
            6,
            "Fire/Cold/Light Res & Str/Dex/Int MUST each preserve their own distinct group_id (got {gids:?})"
        );
    }

    #[test]
    fn infer_mod_side_disambiguates_19pct_rarity_purely_by_tier_range_without_special_case() {
        let json = r#"{
            "Helmet (INT)": {
                "prefix": [
                    {"family": "ItemFoundRarityIncreasePrefix", "tiers": [
                        {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16—19)% increased Rarity of Items found", "name": "Dragon's"}
                    ]}
                ],
                "suffix": [
                    {"family": "ItemFoundRarityIncrease", "tiers": [
                        {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"}
                    ]}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load rarity disambig db");
        // 19% fits Prefix (16-19) with dist=0 and misses Suffix (15-18) with dist=1.0 > 0.5 -> Prefix!
        let hit19 = db
            .infer_mod_side_and_meta("Helmet (INT)", "19% increased Rarity of Items found", false, false)
            .expect("19% Rarity must disambiguate cleanly via tier-range distance");
        assert_eq!(hit19.0, "prefix");
        // 15% fits Suffix (15-18) with dist=0 and misses Prefix (16-19) with dist=1.0 > 0.5 -> Suffix!
        let hit15 = db
            .infer_mod_side_and_meta("Helmet (INT)", "15% increased Rarity of Items found", false, false)
            .expect("15% Rarity must disambiguate cleanly via tier-range distance");
        assert_eq!(hit15.0, "suffix");
    }

    #[test]
    fn wave_b1_unknown_weight_endgame_mods_are_never_silently_dropped() {
        let json = r#"{
            "Crossbow": {
                "prefix": [],
                "suffix": [
                    {"family": "AttackSpeed", "tiers": [{"ilvl": 65, "weight": 800, "weight_known": true, "str": "(20—25)% increased Attack Speed", "name": "of Celebration"}]},
                    {"family": "CriticalStrikeChance", "tiers": [{"ilvl": 65, "weight": 600, "weight_known": true, "str": "(30—35)% increased Critical Hit Chance", "name": "of Incision"}]},
                    {"family": "GrenadeCooldownUse", "tiers": [{"ilvl": 65, "weight": 0, "weight_known": false, "str": "Grenade Skills have +1 Cooldown Use", "name": "of the Bombardier"}]}
                ]
            },
            "Two-Hand Sword": {
                "prefix": [],
                "suffix": [
                    {"family": "AttackSpeed", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(20—25)% increased Attack Speed", "name": "of Celebration"}]},
                    {"family": "Strength", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(25—30) to Strength", "name": "of the Titan"}]},
                    {"family": "MaximumRage", "tiers": [{"ilvl": 75, "weight": 0, "weight_known": false, "str": "+10 to Maximum Rage", "name": "of Fury"}]}
                ]
            },
            "Flail": {
                "prefix": [],
                "suffix": [
                    {"family": "AttackSpeed", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(20—25)% increased Attack Speed", "name": "of Celebration"}]},
                    {"family": "Strength", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(25—30) to Strength", "name": "of the Titan"}]},
                    {"family": "Intelligence", "tiers": [{"ilvl": 74, "weight": 0, "weight_known": false, "str": "+(28—33) to Intelligence", "name": "of the Genius"}]}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load unk weight db");

        let (xbow_tiers, xbow_unk) = db.build_mod_pool("Crossbow", "suffix", 0, 82, &HashSet::new());
        assert_eq!(xbow_unk, 1);
        let gren = xbow_tiers
            .iter()
            .find(|t| t.family == "GrenadeCooldownUse")
            .expect("Crossbow GrenadeCooldownUse must NOT be dropped");
        assert!(gren.weight >= 1, "must receive positive median prior weight");

        let (sword_tiers, sword_unk) =
            db.build_mod_pool("Two-Hand Sword", "suffix", 0, 82, &HashSet::new());
        assert_eq!(sword_unk, 1);
        assert!(
            sword_tiers.iter().any(|t| t.family == "MaximumRage" && t.weight > 0),
            "Sword MaximumRage must NOT be dropped"
        );

        let (flail_tiers, flail_unk) = db.build_mod_pool("Flail", "suffix", 0, 82, &HashSet::new());
        assert_eq!(flail_unk, 1);
        assert!(
            flail_tiers.iter().any(|t| t.family == "Intelligence" && t.weight > 0),
            "Flail Intelligence must NOT be dropped"
        );
    }

    #[test]
    fn wave_b1_verbatim_poe2_1_0_strings_classify_properly() {
        let json = r#"{
            "Amulet": {
                "prefix": [],
                "suffix": [],
                "perfect_essence": [
                    {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Enhancement", "family": "AllDefences", "is_alloy": false, "tags": [], "str": "(20—30)% increased Global Armour, Evasion and Energy Shield"}
                ]
            },
            "Ring": {
                "prefix": [],
                "suffix": [],
                "bloodmark": [
                    {"ilvl": 65, "family": "ReducedManaReservationsCost", "tags": ["conquerors_maraketh_mod"], "str": "(5—10)% increased Reservation Efficiency of Skills"}
                ]
            },
            "Belt": {
                "prefix": [],
                "suffix": [],
                "bloodmark": [
                    {"ilvl": 65, "family": "RingBonuses", "tags": ["conquerors_vampire_mod"], "str": "(15—20)% increased bonuses gained from left Equipped Ring"},
                    {"ilvl": 65, "family": "MagesLegacy", "tags": ["conquerors_vampire_mod"], "str": "Legacy of Mage's Legacy"}
                ]
            },
            "Gloves (INT)": {
                "prefix": [],
                "suffix": [],
                "bloodmark": [
                    {"ilvl": 65, "family": "CullingStrikeOnCriticalHit", "tags": [], "str": "Critical Strikes have Culling Strike"}
                ]
            },
            "Two-Hand Sword": {
                "prefix": [],
                "suffix": [],
                "bloodmark": [
                    {"ilvl": 65, "family": "MeleeSplash", "tags": [], "str": "Strikes deal Splash Damage"},
                    {"ilvl": 65, "family": "VampiricSandDisks", "tags": [], "str": "Your Sand Disks are VampiricTrigger Blood Pool when your Sand Disks expire"}
                ]
            },
            "Body Armour (INT)": {
                "prefix": [],
                "suffix": [],
                "bloodmark": [
                    {"ilvl": 65, "family": "", "tags": [], "str": "Grants Skill: Withering Presence"},
                    {"ilvl": 65, "family": "", "tags": [], "str": "Grants Skill: Heart of Ice"},
                    {"ilvl": 65, "family": "CorruptedBlood", "tags": [], "str": "Corrupted Blood cannot be inflicted on you"},
                    {"ilvl": 65, "family": "MaximumEnergyShieldAsPercentageOfLife", "tags": [], "str": "Gain (5—10)% of maximum Life as Extra maximum Energy Shield"}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load verbatim strings db");

        // 1. Amulet Perfect Essence of Enhancement kept in caps.essences (not FAM_DEAD_P)
        let amu_caps = db.build_slot_capabilities("Amulet");
        let enh = amu_caps
            .essences
            .iter()
            .find(|e| e.name == "Perfect Essence of Enhancement")
            .expect("Perfect Essence of Enhancement must NOT be dropped on Amulet");
        assert_eq!(enh.side, 0);
        assert_eq!(enh.fam, FAM_PCT_AR_EV_ES);

        // 2. Ring Rithva Reservation Efficiency of Skills -> FAM_ELDRA_S (val=2)
        let ring_caps = db.build_slot_capabilities("Ring");
        assert_eq!(ring_caps.bloodmark_outcomes.len(), 1);
        let ring_tok = ring_caps.bloodmark_outcomes[0].1;
        assert_eq!(mod_fam(ring_tok), FAM_ELDRA_S);
        assert_eq!(mod_val(ring_tok), 2);

        // 3. Belt Sevira RingBonuses & Mage's Legacy -> FAM_ELDRA_S
        let belt_caps = db.build_slot_capabilities("Belt");
        assert!(belt_caps.bloodmark_outcomes.iter().all(|&(_, t)| mod_fam(t) == FAM_ELDRA_S));

        // 4. Gloves Eldra Culling Strike -> FAM_ELDRA_S
        let glove_caps = db.build_slot_capabilities("Gloves (INT)");
        assert_eq!(mod_fam(glove_caps.bloodmark_outcomes[0].1), FAM_ELDRA_S);

        // 5. Melee Komaki Splash + Vampiric Sand Disks -> FAM_ELDRA_S
        let sword_caps = db.build_slot_capabilities("Two-Hand Sword");
        assert!(sword_caps.bloodmark_outcomes.iter().all(|&(_, t)| mod_fam(t) == FAM_ELDRA_S));

        // 6. Body Armour: Withering Presence / Heart of Ice demoted to FAM_ELDRA_DECOMP,
        //    Corrupted Blood -> FAM_DESEC_CB, Life as Extra ES -> FAM_ELDRA_S
        let body_caps = db.build_slot_capabilities("Body Armour (INT)");
        let p_decomp: f64 = body_caps
            .bloodmark_outcomes
            .iter()
            .filter(|&&(_, t)| mod_fam(t) == FAM_ELDRA_DECOMP)
            .map(|&(p, _)| p)
            .sum();
        let p_cb: f64 = body_caps
            .bloodmark_outcomes
            .iter()
            .filter(|&&(_, t)| mod_fam(t) == FAM_DESEC_CB)
            .map(|&(p, _)| p)
            .sum();
        let p_life_es: f64 = body_caps
            .bloodmark_outcomes
            .iter()
            .filter(|&&(_, t)| mod_fam(t) == FAM_ELDRA_S)
            .map(|&(p, _)| p)
            .sum();
        assert!((p_decomp - 0.50).abs() < 1e-6, "2/4 Body Grants Skill must demote to DECOMP, got {p_decomp}");
        assert!((p_cb - 0.25).abs() < 1e-6, "1/4 Corrupted Blood must be FAM_DESEC_CB, got {p_cb}");
        assert!((p_life_es - 0.25).abs() < 1e-6, "1/4 Life as Extra ES must be FAM_ELDRA_S, got {p_life_es}");
    }

    #[test]
    fn poe2_1_0_1_eldra_bloodmark_unlocked_on_focus_shield_and_buckler() {
        let json = r#"{
            "Focus": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "FocusBM1", "str": "+(20—25)% to Chaos Resistance"},
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "FocusBM2", "str": "10% increased Light Radius"}
                ]
            },
            "Tower Shield": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "ShieldBM1", "str": "Corrupted Blood cannot be inflicted on you"}
                ]
            },
            "Crest Shield": {
                "bloodmark": []
            },
            "Buckler": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "BucklerBM1", "str": "+(36—40)% to Fire Resistance"}
                ]
            },
            "Sceptre": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "ShouldBeIgnored", "str": "10% increased Light Radius"}
                ]
            },
            "Quiver": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "ShouldBeIgnored", "str": "10% increased Light Radius"}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load 1.0.1 offhand bloodmark fixture");

        let focus_caps = db.build_slot_capabilities("Focus");
        assert_eq!(focus_caps.bloodmark_count, 2);
        assert_eq!(focus_caps.bloodmark_min_ilvl, 65);
        assert_eq!(focus_caps.bloodmark_outcomes.len(), 2);

        let shield_caps = db.build_slot_capabilities("Tower Shield");
        assert_eq!(shield_caps.bloodmark_count, 1);
        assert_eq!(mod_fam(shield_caps.bloodmark_outcomes[0].1), FAM_DESEC_CB);

        let buckler_caps = db.build_slot_capabilities("Buckler");
        assert_eq!(buckler_caps.bloodmark_count, 1);

        // Pre-sync empty bloodmark table stays safely at count=0 without fabricating EV
        let crest_caps = db.build_slot_capabilities("Crest Shield");
        assert_eq!(crest_caps.bloodmark_count, 0);
        assert!(crest_caps.bloodmark_outcomes.is_empty());

        // 1.0.1 unlocked Bloodvial of Komaki on Sceptre; Quiver remains blocked from Bloodvials
        assert_eq!(db.build_slot_capabilities("Sceptre").bloodmark_count, 1);
        assert_eq!(db.build_slot_capabilities("Quiver").bloodmark_count, 0);
    }

    #[test]
    fn poe2_1_0_1_gamepack_reconciliation_catalyst_tags_komaki_weapons_sanguar_essences_and_bm_weights() {
        let json = r#"{
            "Amulet": {
                "prefix": [],
                "suffix": [
                    {
                        "family": "IncreaseSocketedGemLevel",
                        "tags": ["caster", "gem"],
                        "tiers": [
                            {"ilvl": 75, "weight": 100, "weight_known": true, "tags": ["caster", "gem"], "str": "+3 to Level of all Spell Skills", "name": "of the Sorcerer"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "tags": ["gem", "minion"], "str": "+3 to Level of all Minion Skills", "name": "of the Necromancer"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "tags": ["attack"], "str": "+3 to Level of all Melee Skills", "name": "of the Gladiator"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "tags": [], "str": "+3 to Level of all Projectile Skills", "name": "of the Sniper"},
                            {"ilvl": 75, "weight": 1, "weight_known": false, "str": "+3 to Level of all Trap Skills", "name": "of the Saboteur"}
                        ]
                    }
                ]
            },
            "Crossbow": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "AdditionalProjectiles", "tags": ["conquerors_karui_mod"], "str": "(15—25)% chance to double Projectiles of Merging Skills"},
                    {"gen": "suffix", "ilvl": 65, "weight": 250, "weight_known": true, "family": "MeleeSplash", "tags": ["conquerors_karui_mod"], "str": "Strikes deal Splash Damage"}
                ],
                "perfect_essence": [
                    {"gen": "suffix", "ilvl": 63, "name": "Bloodbound Essence", "family": "CorruptedBloodFromAmbush", "is_alloy": false, "tags": [], "str": "Critical Hits with this weapon inflicts Corrupted Blood onHit equal to (21—27)% of Damage Dealt"}
                ]
            },
            "Quarterstaff": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "MeleeSplash", "tags": ["conquerors_karui_mod"], "str": "Strikes deal Splash Damage"}
                ]
            },
            "Spear": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "PhysicalDamageInflictsCorruptedBlood", "tags": ["conquerors_karui_mod"], "str": "Inflicts Corrupted Blood equal to (25—35)% of Physical Hit Damage"}
                ]
            },
            "Talisman": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "MeleeSplash", "tags": ["conquerors_karui_mod"], "str": "Strikes deal Splash Damage"}
                ]
            },
            "Trap": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "ImpaleSurpassingChanceExtraction", "tags": ["conquerors_karui_mod"], "str": "(25—40)% Surpassing chance to extract an additional Impale"}
                ]
            },
            "Wand": {
                "perfect_essence": [
                    {"gen": "suffix", "ilvl": 63, "name": "Essence of the Sanguar", "family": "CorruptedBloodFromAmbush", "is_alloy": false, "tags": [], "str": "Empowered Spells inflict Corrupted Blood onHit equal to (20—30)% of Damage Dealt"}
                ]
            },
            "Sceptre": {
                "suffix": [
                    {
                        "family": "MinionGainPuppetMasterOnCommand",
                        "tags": ["minion"],
                        "tiers": [
                            {"ilvl": 75, "weight": 1, "weight_known": false, "str": "(36—50)% Surpassing Chance to gain a Puppet Master stack whenever you use a Command Skill", "name": "of the Master"}
                        ]
                    }
                ]
            },
            "Claw": {
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "ShouldStayBlocked", "tags": [], "str": "Strikes deal Splash Damage"}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load 1.0.1 gamepack reconciliation db");

        // 1. Exact Mods.datc64 Catalyst tags for Amulet IncreaseSocketedGemLevel + minion_damage tag
        assert_eq!(tags_to_catalyst_mask(&["minion_damage".to_string()]), CAT_TAG_MINION);
        let (amu_tiers, _) = db.build_mod_pool("Amulet", "suffix", 0, 82, &HashSet::new());
        let mask_of = |needle: &str| {
            amu_tiers
                .iter()
                .find(|t| t.text.contains(needle))
                .expect(needle)
                .catalyst_mask
        };
        assert_eq!(mask_of("Spell Skills"), CAT_TAG_CASTER);
        assert_eq!(mask_of("Minion Skills"), CAT_TAG_MINION);
        assert_eq!(mask_of("Melee Skills"), CAT_TAG_ATTACK);
        assert_eq!(mask_of("Projectile Skills"), 0, "Projectile Skills has ImplicitTags=[] in 1.0.1");
        assert_eq!(mask_of("Trap Skills"), 0, "Trap Skills has ImplicitTags=[] in 1.0.1");

        // 2. Bloodvial of Komaki unlocked on Crossbow/Quarterstaff/Spear/Talisman/Trap; blocked on Claw
        for slot in ["Crossbow", "Quarterstaff", "Spear", "Talisman", "Trap"] {
            assert!(
                db.build_slot_capabilities(slot).bloodmark_count >= 1,
                "1.0.1 Mods.datc64 Domain=30 enables Bloodvial of Komaki on {slot}"
            );
        }
        assert_eq!(db.build_slot_capabilities("Claw").bloodmark_count, 0);

        // 3. Weighted Bloodmark outcomes honor weight_known=true weights (1000 vs 250 -> 0.80 / 0.20)
        let xb_caps = db.build_slot_capabilities("Crossbow");
        let p_splash: f64 = xb_caps
            .bloodmark_outcomes
            .iter()
            .filter(|&&(_, t)| mod_fam(t) == FAM_ELDRA_S)
            .map(|&(p, _)| p)
            .sum();
        assert!((p_splash - 0.20).abs() < 1e-6, "Expected 250/1250 = 0.20 weighted Bloodmark prob, got {p_splash}");

        // 4. Spear "Inflicts Corrupted Blood" bloodmark must NEVER map to FAM_DESEC_CB (immunity)
        let sp_caps = db.build_slot_capabilities("Spear");
        assert!(sp_caps.bloodmark_outcomes.iter().all(|&(_, t)| mod_fam(t) != FAM_DESEC_CB));

        // 5. Essence of the Sanguar & Bloodbound Essence retained in caps.essences (never FAM_DEAD_S or FAM_DESEC_CB)
        let bb = xb_caps
            .essences
            .iter()
            .find(|e| e.name == "Bloodbound Essence")
            .expect("Bloodbound Essence must be retained on Crossbow");
        assert_eq!(bb.fam, FAM_BOW_PROJ_DMG);
        let wand_caps = db.build_slot_capabilities("Wand");
        let sg = wand_caps
            .essences
            .iter()
            .find(|e| e.name == "Essence of the Sanguar")
            .expect("Essence of the Sanguar must be retained on Wand");
        assert_eq!(sg.fam, FAM_SPELL_DMG);

        // 6. Sceptre 1.0.1 normal suffix MinionGainPuppetMasterOnCommand classified cleanly
        let (sc_pools, _) = db.build_mod_pools("Sceptre", 82);
        assert!(
            sc_pools.s0.iter().any(|e| mod_fam(e.mod_u64) == FAM_BOW_PROJ_DMG),
            "Sceptre MinionGainPuppetMasterOnCommand must classify as FAM_BOW_PROJ_DMG (not Dead_S)"
        );
    }

    #[test]
    fn verify_health_catches_corrupt_weights_non_monotonic_ilvl_and_missing_core_slots() {
        let corrupt_json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {
                        "family": "MovementVelocity",
                        "tags": ["speed"],
                        "tiers": [
                            {"ilvl": 15, "weight": 1000, "weight_known": true, "str": "15% increased Movement Speed", "name": "Runner's"},
                            {"ilvl": 82, "weight": 0, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
                            {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "25% increased Movement Speed", "name": "Cheetah's"}
                        ]
                    },
                    {
                        "family": "EmptyFamily",
                        "tags": [],
                        "tiers": []
                    }
                ],
                "suffix": []
            }
        }"#;
        let db = Poe2Db::load_from_str(corrupt_json).expect("load corrupt db");
        let issues = db.verify_health();
        assert!(
            issues.iter().any(|i| i.message.contains("weight=0")),
            "must catch zero weight with weight_known=true: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.message.contains("non-monotonic ilvl")),
            "must catch zig-zag ilvl ordering: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.message.contains("zero tiers")),
            "must catch empty mod family: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.message.contains("missing core slot")),
            "must catch missing core slots: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.slot == "Boots (INT)" && i.message.contains("empty pool")),
            "must catch empty suffix pool on core slot: {issues:?}"
        );
    }

    #[test]
    fn verify_health_passes_on_healthy_core_schema_and_real_poe2db_if_present() {
        // 1. Minimal synthetic DB with all CORE_POE2DB_SLOTS healthy -> 0 issues
        let mut map = serde_json::Map::new();
        for &slot in CORE_POE2DB_SLOTS {
            map.insert(
                slot.to_string(),
                serde_json::json!({
                    "prefix": [{
                        "family": "BaseLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+(10—20) to maximum Life", "name": "Hale"},
                            {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(70—79) to maximum Life", "name": "Vigorous"}
                        ]
                    }],
                    "suffix": [{
                        "family": "FireResistance",
                        "tags": ["fire_resistance"],
                        "tiers": [
                            {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "+(42—45)% to Fire Resistance", "name": "of Tzteosh"},
                            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—41)% to Fire Resistance", "name": "of the Magma"}
                        ]
                    }]
                }),
            );
        }
        let synth = Poe2Db::load_from_str(&serde_json::Value::Object(map).to_string())
            .expect("load healthy synthetic db");
        assert!(
            synth.verify_health().is_empty(),
            "healthy synthetic db must have zero issues: {:?}",
            synth.verify_health()
        );

        // 2. Real poe2db_1_0.json verification when present in standard app-data or repo data/
        let mut candidates: Vec<std::path::PathBuf> = vec![
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("data")
                .join("poe2db_1_0.json"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let base = std::path::PathBuf::from(local);
            for app in ["poe2-crafting-bench", "poe2-ledger"] {
                candidates.push(
                    base.join(app)
                        .join("leagues")
                        .join("conquerors_of_wraeclast")
                        .join("poe2db_1_0.json"),
                );
            }
        }
        if let Some(path) = candidates.into_iter().find(|p| p.is_file()) {
            let real_db = Poe2Db::load_from_file(&path).expect("load real poe2db_1_0.json");
            let real_issues = real_db.verify_health();
            assert!(
                real_issues.is_empty(),
                "real poe2db_1_0.json health check failed: {real_issues:?}"
            );
        }
    }

    #[test]
    fn regression_deterministic_pool_ordering_and_per_template_subladder_tiers() {
        // 1. Two differently ordered JSON documents must produce byte-identical `build_mod_pool`
        //    and `desecrated_only_pool` outputs, and Amulet `IncreaseSocketedGemLevel` must rank
        //    ALL five `+3` skill sub-ladders as Tier 1 (NOT T1..T5!).
        let json_a = r#"{
            "Amulet": {
                "prefix": [
                    {
                        "family": "BaseLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(70—79) to maximum Life", "name": "Vigorous"},
                            {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+(10—20) to maximum Life", "name": "Hale"}
                        ]
                    },
                    {
                        "family": "Spirit",
                        "tags": [],
                        "tiers": [
                            {"ilvl": 74, "weight": 200, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Duchess'"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "IncreaseSocketedGemLevel",
                        "tags": ["gem"],
                        "tiers": [
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Overseer"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Trap Skills", "name": "of the Saboteur"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Warlord"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Marksman"},
                            {"ilvl": 41, "weight": 200, "weight_known": true, "str": "+2 to Level of all Minion Skills", "name": "of the Commander"},
                            {"ilvl": 11, "weight": 300, "weight_known": true, "str": "+1 to Level of all Minion Skills", "name": "of the Acolyte"}
                        ]
                    }
                ],
                "desecrated_suffix": [
                    {"ilvl": 65, "weight": 0, "weight_known": false, "str": "Ulaman B", "family": "UlamanB", "lord": "Ulaman"},
                    {"ilvl": 65, "weight": 0, "weight_known": false, "str": "Ulaman A", "family": "UlamanA", "lord": "Ulaman"}
                ]
            },
            "Crossbow": {
                "prefix": [],
                "suffix": [
                    {
                        "family": "AdditionalAmmo",
                        "tags": ["attack"],
                        "tiers": [
                            {"ilvl": 82, "weight": 50, "weight_known": true, "str": "Loads 2 additional bolts", "name": "of Repeater"},
                            {"ilvl": 55, "weight": 100, "weight_known": true, "str": "Loads an additional bolt", "name": "of Loading"}
                        ]
                    }
                ]
            }
        }"#;

        let json_b = r#"{
            "Amulet": {
                "prefix": [
                    {
                        "family": "Spirit",
                        "tags": [],
                        "tiers": [
                            {"ilvl": 74, "weight": 200, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Duchess'"}
                        ]
                    },
                    {
                        "family": "BaseLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+(10—20) to maximum Life", "name": "Hale"},
                            {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(70—79) to maximum Life", "name": "Vigorous"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "IncreaseSocketedGemLevel",
                        "tags": ["gem"],
                        "tiers": [
                            {"ilvl": 11, "weight": 300, "weight_known": true, "str": "+1 to Level of all Minion Skills", "name": "of the Acolyte"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Marksman"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Warlord"},
                            {"ilvl": 41, "weight": 200, "weight_known": true, "str": "+2 to Level of all Minion Skills", "name": "of the Commander"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Trap Skills", "name": "of the Saboteur"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Overseer"},
                            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage"}
                        ]
                    }
                ],
                "desecrated_suffix": [
                    {"ilvl": 65, "weight": 0, "weight_known": false, "str": "Ulaman A", "family": "UlamanA", "lord": "Ulaman"},
                    {"ilvl": 65, "weight": 0, "weight_known": false, "str": "Ulaman B", "family": "UlamanB", "lord": "Ulaman"}
                ]
            },
            "Crossbow": {
                "prefix": [],
                "suffix": [
                    {
                        "family": "AdditionalAmmo",
                        "tags": ["attack"],
                        "tiers": [
                            {"ilvl": 55, "weight": 100, "weight_known": true, "str": "Loads an additional bolt", "name": "of Loading"},
                            {"ilvl": 82, "weight": 50, "weight_known": true, "str": "Loads 2 additional bolts", "name": "of Repeater"}
                        ]
                    }
                ]
            }
        }"#;

        let db_a = Poe2Db::load_from_str(json_a).expect("load db_a");
        let db_b = Poe2Db::load_from_str(json_b).expect("load db_b");
        let empty = HashSet::new();

        // Exact determinism across reordered JSON
        let (pa, _) = db_a.build_mod_pool("Amulet", "prefix", 0, 82, &empty);
        let (pb, _) = db_b.build_mod_pool("Amulet", "prefix", 0, 82, &empty);
        assert_eq!(
            pa.iter().map(|t| (&t.family, t.tier, t.ilvl, &t.text)).collect::<Vec<_>>(),
            pb.iter().map(|t| (&t.family, t.tier, t.ilvl, &t.text)).collect::<Vec<_>>(),
            "build_mod_pool prefix order must be 100% deterministic"
        );

        let (sa, _) = db_a.build_mod_pool("Amulet", "suffix", 0, 82, &empty);
        let (sb, _) = db_b.build_mod_pool("Amulet", "suffix", 0, 82, &empty);
        assert_eq!(
            sa.iter().map(|t| (&t.family, t.tier, t.ilvl, &t.text)).collect::<Vec<_>>(),
            sb.iter().map(|t| (&t.family, t.tier, t.ilvl, &t.text)).collect::<Vec<_>>(),
            "build_mod_pool suffix order must be 100% deterministic"
        );

        let la = db_a.desecrated_only_pool("Amulet", "suffix", Some("Ulaman"), 82, &empty);
        let lb = db_b.desecrated_only_pool("Amulet", "suffix", Some("Ulaman"), 82, &empty);
        assert_eq!(
            la.iter().map(|t| (&t.family, &t.text)).collect::<Vec<_>>(),
            lb.iter().map(|t| (&t.family, &t.text)).collect::<Vec<_>>(),
            "desecrated_only_pool order must be 100% deterministic"
        );

        // All five +3 Amulet skills must be Tier 1; Minion +2 = T2, +1 = T3
        for skill in ["Spell", "Minion", "Trap", "Melee", "Projectile"] {
            let needle = format!("+3 to Level of all {skill} Skills");
            let entry = sa.iter().find(|t| t.text == needle).expect("find +3 skill");
            assert_eq!(entry.tier, 1, "{needle} MUST be Tier 1, got T{}", entry.tier);
        }
        let min2 = sa.iter().find(|t| t.text.contains("+2 to Level of all Minion")).unwrap();
        let min1 = sa.iter().find(|t| t.text.contains("+1 to Level of all Minion")).unwrap();
        assert_eq!(min2.tier, 2);
        assert_eq!(min1.tier, 3);

        // Crossbow AdditionalAmmo ("an additional bolt" vs "2 additional bolts") stays 1 ladder: T1 & T2
        let (cb, _) = db_a.build_mod_pool("Crossbow", "suffix", 0, 82, &empty);
        let cb_t1 = cb.iter().find(|t| t.text.contains("2 additional bolts")).unwrap();
        let cb_t2 = cb.iter().find(|t| t.text.contains("an additional bolt")).unwrap();
        assert_eq!(cb_t1.tier, 1);
        assert_eq!(cb_t2.tier, 2);
    }

    #[test]
    fn p0_4_glued_alloy_hybrid_template_registers_and_plain_ctrlc_sets_crafted_true() {
        let json = r#"{
            "Focus": {
                "prefix": [
                    {
                        "family": "SpellSkills",
                        "tags": ["caster", "gem"],
                        "tiers": [
                            {"ilvl": 1, "weight": 200, "weight_known": true, "str": "+1 to Level of all Spell Skills", "name": "Mage's"}
                        ]
                    },
                    {
                        "family": "DefencesPercent",
                        "tags": ["energy_shield"],
                        "tiers": [
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Dauntless"}
                        ]
                    },
                    {
                        "family": "BaseLocalDefences",
                        "tags": ["energy_shield"],
                        "tiers": [
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(74—80) to maximum Energy Shield", "name": "Scintillating"}
                        ]
                    },
                    {
                        "family": "DefencesPercentAndMana",
                        "tags": ["energy_shield", "mana"],
                        "tiers": [
                            {"ilvl": 65, "weight": 500, "weight_known": true, "str": "(39—42)% increased Energy Shield\n+(33—39) to maximum Mana", "name": "Siren's"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "CastSpeed",
                        "tags": ["caster", "speed"],
                        "tiers": [
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(20—24)% increased Cast Speed", "name": "of Expertise"}
                        ]
                    }
                ],
                "perfect_essence": [
                    {
                        "gen": "suffix",
                        "ilvl": 65,
                        "name": "Transcendent Alloy",
                        "family": "IncreasedCastSpeed",
                        "is_alloy": true,
                        "tags": [],
                        "str": "Gain (7—11)% of Elemental Damage as Extra Cold Damage(26—31)% increased Cast Speed"
                    },
                    {
                        "gen": "suffix",
                        "ilvl": 45,
                        "name": "Prismatic Alloy",
                        "family": "ExposureEffect",
                        "is_alloy": true,
                        "tags": ["elemental"],
                        "str": "(40—50)% increased Exposure Effect"
                    }
                ]
            }
        }"#;
        let pdb = Poe2Db::load_from_str(json).expect("parse Focus db");

        // Even when `hybrid_templates` is non-empty (from the `\n` prefix), the glued
        // `Transcendent Alloy` template MUST be registered and match with `is_crafted == true`!
        let m = pdb.match_hybrid_pair_template_meta(
            "Focus",
            "Gain 10% of Elemental Damage as Extra Cold Damage",
            "29% increased Cast Speed",
        );
        assert_eq!(
            m,
            Some(("suffix", true, true)),
            "glued Transcendent Alloy must match with side=suffix, exact_fit=true, is_crafted=true"
        );

        // Plain Ctrl+C (no `(crafted)` suffix on lines) MUST merge Transcendent Alloy into 1 Suffix
        // with `crafted == true` so downstream craft advisor blocks a 2nd Crafted Essence/Alloy!
        let plain_focus = "\
Item Class: Foci
Rarity: Rare
Test Focus
Leyline Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
+1 to Level of all Spell Skills
78% increased Energy Shield
+80 to maximum Energy Shield
25% increased Cooldown Recovery Rate (fractured)
Gain 10% of Elemental Damage as Extra Cold Damage
29% increased Cast Speed
--------
Fractured Item";
        let parsed = crate::parse_poe2_item(plain_focus, &pdb).expect("parse plain Focus");
        assert_eq!(parsed.mods.len(), 5, "Transcendent Alloy must merge into 1 Suffix: {:?}", parsed.mods);
        let alloy_mod = parsed
            .mods
            .iter()
            .find(|m| m.text.contains("Extra Cold Damage") && m.text.contains("Cast Speed"))
            .expect("merged Transcendent Alloy suffix");
        assert_eq!(alloy_mod.side, "suffix");
        assert!(
            alloy_mod.crafted,
            "Plain Ctrl+C Transcendent Alloy MUST set crafted=true: {alloy_mod:?}"
        );
        assert!(
            parsed.mods.iter().any(|m| m.crafted),
            "parsed must have a crafted mod"
        );
        assert!(
            pdb.is_exclusively_crafted_mod("Focus", "45% increased Exposure Effect"),
            "Prismatic Alloy is exclusive to perfect_essence and must flag crafted=true"
        );
        assert!(
            !pdb.is_exclusively_crafted_mod("Focus", "22% increased Cast Speed"),
            "Core Cast Speed must not be flagged as exclusively crafted"
        );
    }
}
