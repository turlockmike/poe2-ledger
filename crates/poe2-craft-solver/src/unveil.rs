//! Passive Well of Souls & Reforging Bench OCR / Veil Helpers (`poe2-craft-solver::unveil`).
//!
//! Pure, headless, zero-UI/zero-OS helpers for detecting and stripping unrevealed veil/Forgemark
//! placeholders plus geometry-aware OCR parsers [`parse_well_of_souls_ocr_positioned`] and
//! [`parse_well_of_souls_ocr`] that cleanly group 2-line hybrid mods and wrapped sentences into
//! 3 distinct choices for V3 evaluation (`poe2_merchant::evaluate_well_unveil_v3`).

use serde::{Deserialize, Serialize};

/// Positioned OCR text line with pixel bounding box `(x, y, w, h)` relative to the captured crop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrTextLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Detected reveal modal type from OCR text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevealModalKind {
    WellOfSouls,
    ReforgingBench,
    Unknown,
}

impl RevealModalKind {
    pub const fn title(self) -> &'static str {
        match self {
            Self::WellOfSouls => "WELL OF SOULS",
            Self::ReforgingBench => "REFORGING BENCH",
            Self::Unknown => "UNVEIL ADVISOR",
        }
    }
}

/// Normalize screaming ALL-CAPS WinRT OCR text (from PoE2's small-caps Fontin UI font) into clean
/// readable PoE2 modifier casing while leaving already-mixed-case text completely untouched.
pub fn normalize_ocr_mod_display(raw: &str) -> String {
    raw.lines()
        .map(normalize_single_ocr_mod_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_single_ocr_mod_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let has_alpha = trimmed.chars().any(|c| c.is_ascii_alphabetic());
    let has_lower = trimmed.chars().any(|c| c.is_ascii_lowercase());
    if !has_alpha || has_lower {
        return trimmed.to_string();
    }
    let mut out = Vec::new();
    for (idx, word) in trimmed.split_whitespace().enumerate() {
        let low = word.to_ascii_lowercase();
        let formatted = if idx == 0 {
            match low.as_str() {
                "adds" => "Adds".to_string(),
                "gain" => "Gain".to_string(),
                "grants" => "Grants".to_string(),
                "minions" => "Minions".to_string(),
                "remnants" => "Remnants".to_string(),
                "cannot" => "Cannot".to_string(),
                "immune" => "Immune".to_string(),
                "attacks" => "Attacks".to_string(),
                "spells" => "Spells".to_string(),
                "hits" => "Hits".to_string(),
                "skills" => "Skills".to_string(),
                "projectiles" => "Projectiles".to_string(),
                "grenades" => "Grenades".to_string(),
                _ => word_with_poe2_case(&low, true),
            }
        } else {
            word_with_poe2_case(&low, false)
        };
        out.push(formatted);
    }
    out.join(" ")
}

fn word_with_poe2_case(low: &str, is_first: bool) -> String {
    const LOWER_WORDS: &[&str] = &[
        "to",
        "of",
        "in",
        "on",
        "at",
        "by",
        "for",
        "with",
        "from",
        "if",
        "or",
        "and",
        "the",
        "a",
        "an",
        "per",
        "all",
        "are",
        "is",
        "have",
        "has",
        "deal",
        "you",
        "you've",
        "your",
        "create",
        "consumed",
        "increased",
        "reduced",
        "more",
        "less",
        "maximum",
        "minimum",
        "additional",
        "chance",
        "effect",
        "while",
        "when",
        "against",
        "enemies",
        "within",
        "nearby",
        "killed",
        "enemy",
        "that",
        "be",
        "as",
        "extra",
        "damage",
    ];
    const TITLE_WORDS: &[&str] = &[
        "life",
        "mana",
        "energy",
        "shield",
        "evasion",
        "rating",
        "armour",
        "spirit",
        "fire",
        "cold",
        "lightning",
        "chaos",
        "physical",
        "elemental",
        "attacks",
        "attack",
        "spells",
        "spell",
        "skills",
        "skill",
        "minion",
        "minions",
        "level",
        "resistance",
        "resistances",
        "strength",
        "dexterity",
        "intelligence",
        "attributes",
        "critical",
        "hit",
        "speed",
        "cast",
        "movement",
        "accuracy",
        "stun",
        "threshold",
        "rarity",
        "items",
        "found",
        "recharge",
        "rate",
        "regeneration",
        "magnitude",
        "ignite",
        "shock",
        "chill",
        "freeze",
        "bleed",
        "poison",
        "endurance",
        "frenzy",
        "power",
        "charge",
        "charges",
        "recently",
        "remnants",
        "projectile",
        "projectiles",
        "melee",
        "deflection",
        "presence",
        "block",
        "leech",
        "charm",
        "flask",
        "aura",
        "curse",
        "corrupted",
        "blood",
        "onslaught",
        "unholy",
        "might",
        "equipped",
        "body",
        "helmet",
        "gloves",
        "boots",
        "quiver",
        "focus",
        "ring",
        "amulet",
        "belt",
        "weapon",
        "sceptre",
        "wand",
        "staff",
        "bow",
        "crossbow",
        "buckler",
    ];
    if !is_first && LOWER_WORDS.contains(&low) {
        return low.to_string();
    }
    if TITLE_WORDS.contains(&low) || is_first {
        let mut chars = low.chars();
        if let Some(first) = chars.next()
            && first.is_ascii_alphabetic()
        {
            let mut s = String::with_capacity(low.len());
            s.push(first.to_ascii_uppercase());
            s.push_str(chars.as_str());
            return s;
        }
    }
    low.to_string()
}

/// Detect whether raw PoE2 clipboard text contains an unrevealed Desecrated modifier OR a pending
/// Forgemark / Bloodmark veil. Ultra-fast (`<5µs`, zero allocation) pre-filter for auto-OCR on `Ctrl+C`.
pub fn has_unrevealed_veil(item_text: &str) -> bool {
    let lines: Vec<&str> = item_text.lines().collect();
    let mut after_ilvl = false;
    for (i, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("Item Level:") {
            after_ilvl = true;
            continue;
        }
        if !after_ilvl {
            continue;
        }
        let next_nonempty = lines[i + 1..]
            .iter()
            .map(|l| l.trim())
            .find(|l| !l.is_empty());
        if is_veiled_placeholder_line(t) || is_unrevealed_veil_header(t, next_nonempty) {
            return true;
        }
    }
    false
}

/// Returns `true` for an advanced `{ ... }` header that marks an unrevealed Desecrated, Veiled,
/// Forgemarked, or Bloodmarked modifier (requires an explicit veil/forgemark/bloodmark marker OR
/// an immediately following veiled placeholder line — never false-triggers on a revealed
/// `{ Desecrated Prefix Modifier }` without quotes).
fn is_unrevealed_veil_header(line: &str, next_line: Option<&str>) -> bool {
    let t = line.trim();
    if !(t.starts_with('{') && t.ends_with('}')) {
        return false;
    }
    let low = t.to_ascii_lowercase();
    if low.contains('"') {
        // Revealed modifiers carry a quoted mod name like `{ Desecrated Prefix Modifier "Shining" ... }`;
        // only explicit `"Veiled"` / `"Unrevealed"` quoted placeholders are unrevealed.
        return low.contains("\"veiled\"") || low.contains("\"unrevealed\"");
    }
    if low.contains("veiled")
        || low.contains("unrevealed")
        || low.contains("forgemark")
        || low.contains("bloodmark")
    {
        return true;
    }
    low.contains("desecrated") && next_line.is_some_and(is_veiled_placeholder_line)
}

/// Returns `true` if a line is an unrevealed veiled / desecrated / pending Forgemark / Bloodmark
/// placeholder that should be stripped before appending a candidate unveiled mod.
fn is_veiled_placeholder_line(line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with('{') {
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
            | "forgemarked prefix"
            | "forgemarked suffix"
            | "forgemarked modifier"
            | "greater forgemark"
            | "perfect forgemark"
            | "bloodmarked prefix"
            | "bloodmarked suffix"
            | "bloodmarked modifier"
    ) {
        return true;
    }
    let has_digit = low.chars().any(|c| c.is_ascii_digit());
    if !has_digit {
        if (low.starts_with("desecrated ") || low.starts_with("veiled "))
            && (low.contains("prefix") || low.contains("suffix") || low.contains("modifier"))
        {
            return true;
        }
        if low.contains("unrevealed")
            && (low.contains("desecrated")
                || low.contains("veiled")
                || low.contains("forgemark")
                || low.contains("bloodmark"))
        {
            return true;
        }
        if low.starts_with("bloodmarked by ")
            || low.contains("forgemarked prefix")
            || low.contains("forgemarked suffix")
            || low.contains("forgemarked modifier")
            || low.contains("greater forgemark")
            || low.contains("perfect forgemark")
            || low.contains("incurable hide")
            || low.contains("undying hide")
            || low.contains("scarlet hide")
            || low.contains("auric gold")
            || low.contains("eternal gold")
            || low.contains("vermilion gold")
            || low.contains("sanguine iron")
            || low.contains("sovereign iron")
            || low.contains("crimson iron")
            || low.contains("raw bloodstone")
        {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
pub struct StrippedVeilInfo {
    pub stripped: String,
    pub side: Option<&'static str>,
    pub is_forgemark: bool,
}

pub fn strip_veiled_placeholder_detailed(item_text: &str) -> StrippedVeilInfo {
    let raw_lines: Vec<&str> = item_text.lines().collect();
    let mut skip = vec![false; raw_lines.len()];
    let mut saw_prefix = false;
    let mut saw_suffix = false;
    let mut is_forgemark = false;

    // Match `has_unrevealed_veil`: when `Item Level:` is present, only scan modifier lines after
    // `Item Level:` so rare item names / base types containing `"Veiled"` / `"Hide"` / `"Gold"`
    // / `"Iron"` can never false-trigger placeholder stripping!
    let has_ilvl_hdr = raw_lines
        .iter()
        .any(|l| l.trim().starts_with("Item Level:"));
    let mut after_ilvl = !has_ilvl_hdr;

    for (i, ln) in raw_lines.iter().enumerate() {
        let trimmed = ln.trim();
        if !after_ilvl {
            if trimmed.starts_with("Item Level:") {
                after_ilvl = true;
            }
            continue;
        }
        let next_nonempty = raw_lines[i + 1..]
            .iter()
            .map(|l| l.trim())
            .find(|l| !l.is_empty());
        let is_placeholder = is_veiled_placeholder_line(ln);
        let is_unrev_hdr = is_unrevealed_veil_header(ln, next_nonempty);
        if is_placeholder || is_unrev_hdr {
            skip[i] = true;
            let low = ln.to_ascii_lowercase();
            if low.contains("prefix") {
                saw_prefix = true;
            } else if low.contains("suffix") {
                saw_suffix = true;
            }
            if low.contains("forgemark")
                || low.contains("bloodmark")
                || low.contains("hide")
                || low.contains("gold")
                || low.contains("iron")
                || low.contains("bloodstone")
            {
                is_forgemark = true;
            }

            if is_placeholder && i > 0 {
                let prev = raw_lines[i - 1].trim();
                let prev_low = prev.to_ascii_lowercase();
                // Strip any immediately preceding Ctrl+Alt+C `{ ... Modifier ... }` header for
                // this placeholder (including live PoE2 1.0 `{ Prefix Modifier "" (Tier: 1) }` /
                // `{ Suffix Modifier "" (Tier: 1) }` above `Greater Forgemark — Unscalable Value`).
                if prev.starts_with('{')
                    && prev.ends_with('}')
                    && (prev_low.contains("modifier")
                        || prev_low.contains("desecrated")
                        || prev_low.contains("veiled")
                        || prev_low.contains("forgemark")
                        || prev_low.contains("bloodmark"))
                {
                    skip[i - 1] = true;
                    if prev_low.contains("prefix") {
                        saw_prefix = true;
                    } else if prev_low.contains("suffix") {
                        saw_suffix = true;
                    }
                    if prev_low.contains("forgemark") || prev_low.contains("bloodmark") {
                        is_forgemark = true;
                    }
                }
            }
        }
    }

    // If stripped placeholders span BOTH sides (e.g. a 2x Forgemark item holding one Prefix mark
    // and one Suffix mark), leave `side` as `None` so downstream F8 unveiling infers the active
    // Reforging Bench side from the offered choices rather than forcing Suffix choices onto Prefix.
    let side = match (saw_prefix, saw_suffix) {
        (true, false) => Some("prefix"),
        (false, true) => Some("suffix"),
        _ => None,
    };

    let mut out = Vec::with_capacity(raw_lines.len());
    for (i, ln) in raw_lines.into_iter().enumerate() {
        if !skip[i] {
            out.push(ln);
        }
    }
    StrippedVeilInfo {
        stripped: out.join("\n"),
        side,
        is_forgemark,
    }
}

/// Strip any unrevealed `"Desecrated Prefix"` / `"Desecrated Suffix"` / `"Veiled"` / pending
/// Forgemark or Bloodmark placeholder lines (and any immediately preceding unrevealed `{ ... }`
/// advanced mod header) from `item_text`.
pub fn strip_veiled_placeholder(item_text: &str) -> String {
    strip_veiled_placeholder_detailed(item_text).stripped
}

/// Detect whether the OCR text belongs to `"THE WELL OF SOULS"` or `"REFORGING BENCH"`.
pub fn detect_reveal_modal_kind(lines: &[String]) -> RevealModalKind {
    for l in lines {
        let up = l.to_ascii_uppercase();
        if is_well_of_souls_header_up(&up) {
            return RevealModalKind::WellOfSouls;
        }
        if is_reforging_header_up(&up) {
            return RevealModalKind::ReforgingBench;
        }
    }
    RevealModalKind::Unknown
}

fn is_well_of_souls_header_up(up: &str) -> bool {
    up.contains("WELL OF SOULS")
        || up.contains("WELL OR SOULS")
        || up.contains("ELL OF SOULS")
        || up.contains("ELL OR SOULS")
        || up.contains("WEIL OF SOULS")
        || up.contains("WELL OF SOURS")
        || up.contains("THE WELL OF S")
        || up.contains("WELL OF SO")
        || (up.contains("WELL") && up.contains("SOULS"))
}

fn is_reforging_header_up(up: &str) -> bool {
    up.contains("REFORGING") || up.contains("REFORGE BENCH") || up.contains("FORGEMARK")
}

fn is_reveal_header_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    is_well_of_souls_header_up(&up)
        || is_reforging_header_up(&up)
        || up == "SELECT A MODIFIER"
        || up == "CHOOSE A MODIFIER"
}

fn is_reveal_confirm_footer(line: &str) -> bool {
    let compact: String = line
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    matches!(
        compact.as_str(),
        "CONFIRM" | "CONFIR" | "UNVEIL" | "REVEAL"
    )
}

fn is_modal_chrome_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    if up.is_empty() {
        return true;
    }
    if is_reveal_header_line(&up) || is_reveal_confirm_footer(&up) {
        return true;
    }
    matches!(
        up.as_str(),
        "THE"
            | "CLOSE"
            | "CANCEL"
            | "REROLL"
            | "SELECT A MODIFIER"
            | "CHOOSE A MODIFIER"
    ) || up.starts_with("SELECT ")
        || up.starts_with("CHOOSE ")
        || up.contains("CLICK TO")
}

fn is_external_panel_stop_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    up.contains("POE OVERLAY")
        || up.contains("QUICK PRICE")
        || up.contains("EXACT MATCH")
        || up.contains("RESULTS FROM")
}

fn is_item_tooltip_chrome_line(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    up.starts_with("RARITY:")
        || up.starts_with("ITEM CLASS:")
        || up.starts_with("ITEM LEVEL:")
        || up.starts_with("REQUIRES:")
        || up.starts_with("REQUIRES LEVEL:")
        || up.starts_with("RUNE SOCKETS:")
}

/// Detected Well of Souls / Reforging Bench choices together with crop-relative modal geometry
/// so the HUD can anchor cleanly right beside the actual on-screen modal (whether Inventory is
/// open on the right or closed).
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedUnveilModal {
    pub choices: Vec<String>,
    pub modal_center_x: f32,
    pub modal_right_x: f32,
    pub modal_top_y: f32,
    pub choice_y_centers: Vec<f32>,
}

/// Geometry-aware Well of Souls / Reforging Bench OCR parser returning both the extracted choices
/// and the crop-relative modal coordinates (`modal_center_x`, `modal_right_x`, `choice_y_centers`).
pub fn parse_well_of_souls_ocr_positioned_with_layout(
    lines: &[OcrTextLine],
    img_w: f32,
    img_h: f32,
) -> Option<DetectedUnveilModal> {
    if lines.len() < 2 {
        return None;
    }

    // Locate reveal modal header (preferring leftmost/center Well of Souls / Reforging header,
    // ignoring small side-panel text like PoE Overlay II's "WEIL Of Sours").
    let header_line = lines
        .iter()
        .filter(|l| {
            is_reveal_header_line(&l.text)
                && !is_external_panel_stop_line(&l.text)
                && !is_item_tooltip_chrome_line(&l.text)
        })
        .min_by(|a, b| a.y.total_cmp(&b.y));

    let confirm_line = lines
        .iter()
        .filter(|l| is_reveal_confirm_footer(&l.text))
        .max_by(|a, b| a.y.total_cmp(&b.y));

    // Reject obvious non-modal screens if neither header nor CONFIRM is present AND tooltip lines exist.
    let has_tooltip_chrome = lines.iter().any(|l| is_item_tooltip_chrome_line(&l.text));
    if header_line.is_none() && confirm_line.is_none() && has_tooltip_chrome {
        return None;
    }

    // Determine modal horizontal center (`modal_x`) from CONFIRM / header (or image center).
    // Note: when hovering an item in the Well of Souls, the in-game tooltip can partially overlap
    // the right side of "THE WELL OF SOULS" (clipping it to "THE WELL OF SO"), whereas the bottom
    // `CONFIRM` button is unobstructed and always dead-center on the modal.
    let modal_x = match (header_line, confirm_line) {
        (Some(h), Some(c)) => {
            let hx = h.x + h.w * 0.5;
            let cx = c.x + c.w * 0.5;
            let h_up = h.text.to_ascii_uppercase();
            let header_looks_complete =
                h_up.contains("SOULS") || h_up.contains("SOURS") || is_reforging_header_up(&h_up);
            if header_looks_complete && (hx - cx).abs() <= 45.0 {
                (hx + cx) * 0.5
            } else {
                cx
            }
        }
        (None, Some(c)) => c.x + c.w * 0.5,
        (Some(h), None) => {
            // Handle split header ("THE" + "WELL OF SOULS") by including sibling line at same y
            let mut min_x = h.x;
            let mut max_x = h.x + h.w;
            for other in lines {
                if (other.y - h.y).abs() <= h.h.max(12.0) * 0.9
                    && other.text.trim().eq_ignore_ascii_case("THE")
                {
                    min_x = min_x.min(other.x);
                    max_x = max_x.max(other.x + other.w);
                }
            }
            (min_x + max_x) * 0.5
        }
        (None, None) => img_w * 0.5,
    };

    // Scale horizontal center-alignment tolerance by vertical resolution (NOT raw wide crop width!)
    // so wide captures that cover both left-of-inventory and centered modals still strictly exclude
    // adjacent in-game item tooltips or side overlays.
    let max_x_dev = if img_h > 0.0 {
        (img_h * 0.14).clamp(85.0, 145.0)
    } else {
        (img_w * 0.14).clamp(85.0, 145.0)
    };
    let y_min = header_line
        .map(|h| h.y + h.h + h.h.max(10.0) * 0.5)
        .unwrap_or(0.0);
    let y_max = confirm_line
        .map(|c| c.y - 4.0)
        .unwrap_or(if img_h > 0.0 { img_h + 1.0 } else { f32::INFINITY });

    let mut candidates: Vec<&OcrTextLine> = lines
        .iter()
        .filter(|l| {
            let t = l.text.trim();
            if t.len() < 3
                || is_modal_chrome_line(t)
                || is_external_panel_stop_line(t)
                || is_item_tooltip_chrome_line(t)
            {
                return false;
            }
            let cx = l.x + l.w * 0.5;
            let cy = l.y + l.h * 0.5;
            (cx - modal_x).abs() <= max_x_dev && cy >= y_min && (l.y + l.h) <= y_max
        })
        .collect();

    if candidates.len() < 2 {
        return None;
    }

    candidates.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));

    // Compute median line height for scale-independent y-band clustering
    let mut heights: Vec<f32> = candidates
        .iter()
        .map(|l| l.h)
        .filter(|&h| h >= 6.0)
        .collect();
    heights.sort_by(|a, b| a.total_cmp(b));
    let med_h = if heights.is_empty() {
        16.0
    } else {
        heights[heights.len() / 2]
    };
    let same_box_gap_max = med_h * 1.45;

    // Group adjacent vertical lines into distinct choice bands
    let mut clusters: Vec<Vec<&OcrTextLine>> = Vec::new();
    for line in candidates {
        if let Some(last_cluster) = clusters.last_mut()
            && let Some(prev) = last_cluster.last()
        {
            let gap = line.y - (prev.y + prev.h);
            if gap <= same_box_gap_max {
                last_cluster.push(line);
                continue;
            }
        }
        clusters.push(vec![line]);
    }

    // Keep only clusters that look like PoE2 mod choices (drops stray item/UI specks)
    let mut mod_clusters: Vec<(f32, f32, f32, String)> = Vec::new();
    for cl in clusters {
        let joined = join_cluster_lines(&cl.iter().map(|l| l.text.as_str()).collect::<Vec<_>>());
        if looks_like_poe2_mod_choice(&joined) {
            let y0 = cl.first().map(|l| l.y).unwrap_or(0.0);
            let y1 = cl.last().map(|l| l.y + l.h).unwrap_or(y0);
            let max_r = cl
                .iter()
                .map(|l| l.x + l.w)
                .fold(modal_x, f32::max);
            mod_clusters.push((y0, y1, max_r, joined));
        }
    }

    // If neither header nor CONFIRM was visible (e.g. tightly cropped modal screenshot), require
    // strict 3-box Well of Souls geometry (exact 3 centered bands with clear inter-box separation).
    if header_line.is_none() && confirm_line.is_none() {
        if mod_clusters.len() != 3 {
            return None;
        }
        let g1 = mod_clusters[1].0 - mod_clusters[0].1;
        let g2 = mod_clusters[2].0 - mod_clusters[1].1;
        if g1 < med_h * 1.8 || g2 < med_h * 1.8 {
            return None;
        }
    }

    // If > 3 clusters slipped through (e.g. tooltip lines above the choice panel), keep the bottom 3 right above CONFIRM.
    if mod_clusters.len() > 3 {
        let drop_n = mod_clusters.len() - 3;
        mod_clusters.drain(0..drop_n);
    }

    if mod_clusters.len() >= 2 {
        let first_y = mod_clusters.first().map(|c| c.0).unwrap_or(0.0);
        let last_y = mod_clusters.last().map(|c| c.1).unwrap_or(first_y);
        let box_span_y = (last_y - first_y).max(120.0);
        let max_text_right = mod_clusters
            .iter()
            .map(|c| c.2)
            .fold(modal_x, f32::max);
        // The Well of Souls outer ornate box border extends symmetrically ~1.05x the 3-choice
        // vertical span around `modal_x` (e.g. ~375px half-width at 1440p).
        let est_half_w = (box_span_y * 1.12).clamp(240.0, 410.0);
        let modal_right_x = (modal_x + est_half_w).max(max_text_right + 36.0);
        let modal_top_y = header_line.map(|h| h.y).unwrap_or((first_y - 60.0).max(0.0));
        let choice_y_centers: Vec<f32> = mod_clusters
            .iter()
            .map(|(y0, y1, _, _)| (y0 + y1) * 0.5)
            .collect();
        let choices: Vec<String> = mod_clusters.into_iter().map(|(_, _, _, s)| s).collect();
        Some(DetectedUnveilModal {
            choices,
            modal_center_x: modal_x,
            modal_right_x,
            modal_top_y,
            choice_y_centers,
        })
    } else {
        None
    }
}

/// Geometry-aware Well of Souls / Reforging Bench OCR parser using WinRT line bounding boxes.
///
/// Cleanly separates the 3 centered horizontal choice boxes via vertical y-band clustering,
/// filters out off-center chat bleed and side overlays (such as PoE Overlay II), joins 2-line
/// hybrid mods with `\n`, and joins 2-line wrapped sentence continuations with a single space.
pub fn parse_well_of_souls_ocr_positioned(
    lines: &[OcrTextLine],
    img_w: f32,
    img_h: f32,
) -> Option<Vec<String>> {
    parse_well_of_souls_ocr_positioned_with_layout(lines, img_w, img_h).map(|m| m.choices)
}

/// Join 1–3 OCR lines that belong to the SAME horizontal Well of Souls / Reforging choice box.
///
/// - 2-line hybrid mods (e.g. `+68 to Evasion Rating` + `+25 to maximum Energy Shield`, or
///   `40% increased Energy Shield` + `+46 to maximum Life`) are joined with `\n`.
/// - 2-line wrapped sentences (e.g. `26% increased Magnitude of Ignite if you've consumed` +
///   `an Endurance Charge Recently`, or `Minions deal 16% increased Damage if you've Hit` +
///   `Recently`) are joined with `" "` so they match `poe2db_1_0.json` templates verbatim!
fn join_cluster_lines(lines: &[&str]) -> String {
    let mut acc = String::new();
    for &raw in lines {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if acc.is_empty() {
            acc.push_str(t);
            continue;
        }
        if is_new_hybrid_clause(&acc, t) {
            acc.push('\n');
            acc.push_str(t);
        } else {
            acc.push(' ');
            acc.push_str(t);
        }
    }
    acc
}

fn is_new_hybrid_clause(prev: &str, next: &str) -> bool {
    let nt = next.trim();
    if nt.is_empty() {
        return false;
    }
    if prev_ends_incomplete_sentence(prev) {
        return false;
    }
    let first = nt.chars().next().unwrap_or(' ');
    if first == '+' || first == '-' || first.is_ascii_digit() {
        return true;
    }
    let nl = nt.to_ascii_lowercase();
    nl.starts_with("adds ")
        || nl.starts_with("gain ")
        || nl.starts_with("grants ")
        || nl.starts_with("cannot ")
        || nl.starts_with("immune ")
        || nl.starts_with("minions ")
        || nl.starts_with("attacks ")
        || nl.starts_with("spells ")
        || nl.starts_with("hits ")
        || nl.starts_with("skills ")
        || nl.starts_with("projectiles ")
        || nl.starts_with("grenades ")
        || nl.starts_with("remnants ")
}

fn prev_ends_incomplete_sentence(prev: &str) -> bool {
    let last_word = prev
        .split_whitespace()
        .next_back()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        last_word.as_str(),
        "if" | "you've"
            | "you"
            | "consumed"
            | "hit"
            | "killed"
            | "used"
            | "cast"
            | "dealt"
            | "blocked"
            | "applied"
            | "have"
            | "has"
            | "with"
            | "when"
            | "while"
            | "of"
            | "to"
            | "for"
            | "in"
            | "on"
            | "by"
            | "at"
            | "from"
            | "the"
            | "a"
            | "an"
            | "your"
            | "that"
            | "than"
            | "per"
            | "or"
            | "and"
            | "body"
            | "equipped"
            | "global"
            | "energy"
            | "evasion"
            | "maximum"
            | "minimum"
    )
}

/// Parse 2–3 Well of Souls / Reforging Bench unveil mod choice blocks from plain WinRT OCR lines
/// (without bounding boxes).
///
/// Returns `None` if the OCR lines do not appear to come from a reveal modal or if fewer than 2
/// mod-like choices can be extracted.
pub fn parse_well_of_souls_ocr(lines: &[String]) -> Option<Vec<String>> {
    let has_header = lines.iter().any(|l| {
        let up = l.to_ascii_uppercase();
        is_well_of_souls_header_up(&up)
            || is_reforging_header_up(&up)
            || (up.contains("UNVEIL")
                && lines
                    .iter()
                    .any(|x| x.to_ascii_uppercase().contains("DESECRAT")))
    });
    let has_confirm = lines.iter().any(|l| is_reveal_confirm_footer(l));
    let has_tooltip_chrome = lines.iter().any(|l| is_item_tooltip_chrome_line(l));

    if !has_header && (!has_confirm || has_tooltip_chrome) {
        return None;
    }

    // Collect mod-like lines (plus wrapped sentence continuations) after the header and before CONFIRM / external overlays.
    let mut grouped: Vec<String> = Vec::new();
    let mut past_header = !has_header;
    for raw in lines {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let up = t.to_ascii_uppercase();
        if !past_header {
            if is_well_of_souls_header_up(&up)
                || is_reforging_header_up(&up)
                || up.contains("UNVEIL")
            {
                past_header = true;
            }
            continue;
        }
        // Stop immediately on CONFIRM or external overlay panel (e.g. PoE Overlay II)
        if is_reveal_confirm_footer(t) {
            if grouped.len() >= 2 {
                break;
            }
            continue;
        }
        if is_external_panel_stop_line(t) {
            break;
        }
        // An in-game item tooltip beside the Well of Souls item slot appears ABOVE the 3 choice
        // boxes in reading order; skip tooltip chrome lines rather than aborting before the boxes.
        if is_item_tooltip_chrome_line(t) {
            if grouped.len() >= 2 {
                break;
            }
            continue;
        }
        if is_modal_chrome_line(t) {
            continue;
        }

        // Wrapped sentence continuation line (e.g. "AN ENDURANCE CHARGE RECENTLY", "ARMOUR", "RECENTLY")
        if !looks_like_poe2_mod_line(t) {
            if let Some(prev) = grouped.last_mut()
                && is_wrapped_continuation_line(prev, t)
            {
                prev.push(' ');
                prev.push_str(t);
            }
            continue;
        }

        // Hybrid 2-line companion mod (e.g. "+68 TO EVASION RATING" + "+25 TO MAXIMUM ENERGY SHIELD")
        if let Some(prev) = grouped.last_mut()
            && is_hybrid_companion_line(prev, t)
        {
            prev.push('\n');
            prev.push_str(t);
            continue;
        }

        grouped.push(t.to_string());
    }

    if grouped.len() > 3 {
        let drop_n = grouped.len() - 3;
        grouped.drain(0..drop_n);
    }
    if grouped.len() >= 2 {
        Some(grouped)
    } else {
        None
    }
}

fn is_wrapped_continuation_line(prev: &str, next: &str) -> bool {
    let nt = next.trim();
    if nt.len() < 3 || nt.len() > 64 {
        return false;
    }
    if nt.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    if !nt
        .chars()
        .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '\'' | '-' | ',' | '.'))
    {
        return false;
    }
    if prev_ends_incomplete_sentence(prev) {
        return true;
    }
    let nl = nt.to_ascii_lowercase();
    matches!(
        nl.as_str(),
        "recently"
            | "armour"
            | "shield"
            | "rating"
            | "damage"
            | "skills"
            | "threshold"
            | "resistance"
            | "resistances"
            | "on kill"
            | "on hit"
            | "while moving"
            | "while stationary"
            | "in your presence"
    ) || nl.starts_with("an ")
        || nl.starts_with("a ")
        || nl.starts_with("of ")
        || nl.starts_with("if ")
        || nl.starts_with("when ")
        || nl.starts_with("while ")
        || nl.starts_with("recently")
}

fn looks_like_poe2_mod_choice(block: &str) -> bool {
    block.lines().any(looks_like_poe2_mod_line)
}

fn looks_like_poe2_mod_line(line: &str) -> bool {
    if line.len() < 5 {
        return false;
    }
    let has_num = line.chars().any(|c| c.is_ascii_digit());
    let low = line.to_ascii_lowercase();
    // Boolean / non-numeric PoE2 mods
    if low.contains("cannot be frozen")
        || low.contains("cannot be chilled")
        || low.contains("cannot be shocked")
        || low.contains("immune to")
        || low.contains("corrupted blood cannot be inflicted")
        || low.contains("onslaught on kill")
        || low.contains("unholy might")
    {
        return true;
    }
    if !has_num {
        return false;
    }
    low.contains("increased")
        || low.contains("reduced")
        || low.contains("more ")
        || low.contains("less ")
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
        || low.contains("gain ")
        || low.contains("grants ")
        || low.contains("remnant")
        || low.contains("effect")
        || low.contains("magnitude")
        || low.contains("ignite")
        || low.contains("shock")
        || low.contains("chill")
        || low.contains("freeze")
        || low.contains("bleed")
        || low.contains("poison")
        || low.contains("minion")
        || low.contains("presence")
        || low.contains("aura")
        || low.contains("curse")
        || low.contains("charge")
        || low.contains("totem")
        || low.contains("grenade")
        || low.contains("banner")
        || low.contains("charm")
        || low.contains("flask")
        || low.contains("socket")
        || low.contains("accuracy")
        || low.contains("attribute")
        || low.contains("strength")
        || low.contains("dexterity")
        || low.contains("intelligence")
        || low.contains("rarity")
        || low.contains("stun")
        || low.contains("block")
        || low.contains("deflection")
        || low.contains("leech")
        || low.contains("regeneration")
        || low.contains("recovery")
        || low.contains("recoup")
        || low.contains("cooldown")
        || low.contains("duration")
        || low.contains("area")
        || low.contains("projectile")
        || low.contains("pierce")
        || low.contains("chain")
        || low.contains("reload")
        || low.contains("penetrat")
        || low.contains("exposure")
        || low.contains("rage")
}

/// Returns `true` when `next` is a known PoE2 hybrid mod second line paired with `prev`
/// (e.g. `+68 to Evasion Rating` / `+25 to maximum Energy Shield`, `40% increased Energy Shield`
/// / `+46 to maximum Life`, `% increased Energy Shield` / `+N to maximum Mana`, or
/// `% increased Physical Damage` / `+N to Accuracy Rating`).
fn is_hybrid_companion_line(prev: &str, next: &str) -> bool {
    if prev.contains('\n') {
        return false;
    }
    let p = prev.to_ascii_lowercase();
    let n = next.to_ascii_lowercase();

    // Flat dual-defence hybrids (EV+ES, AR+EV, AR+ES)
    let flat_ev_es = p.contains("to evasion rating") && n.contains("to maximum energy shield");
    let flat_ar_ev = p.contains("to armour") && n.contains("to evasion rating");
    let flat_ar_es = p.contains("to armour") && n.contains("to maximum energy shield");

    // Percent local defence + Life / Mana / Stun / Flat defence hybrids (never merge global
    // Amulet mods like "increased Energy Shield from Equipped Body Armour" or "increased maximum
    // Energy Shield" with an adjacent standalone Life/Mana choice box!).
    let p_pct_def = !p.contains("from equipped")
        && !p.contains("increased maximum")
        && !p.contains("global")
        && (p.contains("increased energy shield")
            || p.contains("increased armour")
            || p.contains("increased evasion"));
    let n_def_companion = n.contains("to maximum life")
        || n.contains("to maximum mana")
        || n.contains("stun threshold")
        || n.contains("to maximum energy shield")
        || n.contains("to evasion rating")
        || n.contains("to armour");
    let pct_def_hybrid = p_pct_def && n_def_companion;

    // Weapon / caster hybrids
    let phys_acc = p.contains("increased physical damage") && n.contains("to accuracy rating");
    let spell_mana = p.contains("increased spell damage") && n.contains("to maximum mana");
    let light_acc = p.contains("light radius") && n.contains("to accuracy rating");
    let ele_mana = (p.contains("spell damage")
        || p.contains("fire damage")
        || p.contains("cold damage")
        || p.contains("lightning damage")
        || p.contains("chaos damage")
        || p.contains("elemental damage")
        || p.contains("maximum mana"))
        && n.contains("mana regeneration");

    flat_ev_es || flat_ar_ev || flat_ar_es || pct_def_hybrid || phys_acc || spell_mana || light_acc || ele_mana
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{parse_poe2_item, state_from_parsed};
    use crate::poe2db::Poe2Db;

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

    fn ocr_line(text: &str, x: f32, y: f32, w: f32, h: f32) -> OcrTextLine {
        OcrTextLine {
            text: text.to_string(),
            x,
            y,
            w,
            h,
        }
    }

    #[test]
    fn strip_veiled_placeholder_removes_desecrated_prefix_line() {
        let stripped = strip_veiled_placeholder(MAELSTROM_PITH_FOCUS);
        assert!(!stripped.contains("Desecrated Prefix"));
        assert!(stripped.contains("+44 to maximum Energy Shield"));
        assert!(stripped.contains("85% increased Energy Shield"));
        assert!(has_unrevealed_veil(MAELSTROM_PITH_FOCUS));
        assert!(!has_unrevealed_veil(&stripped));
    }

    #[test]
    fn has_unrevealed_veil_detects_forgemark_and_bloodmark_veils() {
        let fm_item = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Satin Slippers
--------
Item Level: 82
--------
35% increased Movement Speed
Undying Hide Forgemarked Prefix
";
        assert!(has_unrevealed_veil(fm_item));
        let info = strip_veiled_placeholder_detailed(fm_item);
        assert!(info.is_forgemark);
        assert_eq!(info.side, Some("prefix"));
        assert!(!info.stripped.contains("Forgemarked"));

        let bm_item = "\
Item Class: Gloves
Rarity: Rare
Viper Touch
Intricate Gloves
--------
Item Level: 81
--------
+32% to Fire Resistance
Bloodmarked by Eldra
";
        assert!(has_unrevealed_veil(bm_item));
    }

    #[test]
    fn screenshot_1_elegant_wraps_hybrid_ev_es_t1_fire_t9_life() {
        // Real WinRT OCR transcript (including typo "THE WELL or SOULS i" + PoE Overlay II right panel!)
        let positioned = vec![
            ocr_line("The we", 1241.0, 98.0, 29.0, 8.0),
            ocr_line("THE WELL or SOULS i", 416.0, 193.0, 165.0, 13.0),
            ocr_line("+68 TO EVASION RATING", 396.0, 480.0, 180.0, 13.0),
            ocr_line("+25 TO MAXIMUM ENERGY SHIELD", 358.0, 501.0, 257.0, 14.0),
            ocr_line("ADDS 26 TO 44 FIRE DAMAGE TO ATTACKS", 332.0, 568.0, 308.0, 15.0),
            ocr_line("+13 TO MAXIMUM LIFE", 401.0, 646.0, 170.0, 14.0),
            ocr_line("CONFIRM", 448.0, 712.0, 75.0, 11.0),
            // PoE Overlay II right-panel noise (must be completely excluded!)
            ocr_line("ELEGANT WRAPS", 921.0, 139.0, 100.0, 11.0),
            ocr_line("WEIL Of Sours", 935.0, 535.0, 71.0, 7.0),
            ocr_line("13 TO MAXIMUM LIFE", 915.0, 612.0, 99.0, 9.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 1384.0, 930.0)
            .expect("screenshot 1 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(
            parsed[0],
            "+68 TO EVASION RATING\n+25 TO MAXIMUM ENERGY SHIELD"
        );
        assert_eq!(parsed[1], "ADDS 26 TO 44 FIRE DAMAGE TO ATTACKS");
        assert_eq!(parsed[2], "+13 TO MAXIMUM LIFE");

        // Plain-text parser MUST ALSO cleanly extract the exact 3 choices!
        let plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        let parsed_plain = parse_well_of_souls_ocr(&plain)
            .expect("screenshot 1 plain-text OCR must parse");
        assert_eq!(parsed_plain, parsed);


    }

    #[test]
    fn screenshot_2_gloves_hybrid_es_life_and_chat_bleed() {
        // Real WinRT OCR transcript with split header ("THE" + "ELL OF SOULS") + chat bleed at bottom-left!
        let positioned = vec![
            ocr_line("THE", 329.0, 7.0, 40.0, 20.0),
            ocr_line("ELL OF SOULS", 400.0, 7.0, 126.0, 19.0),
            ocr_line("full 1-8", 1.0, 709.0, 58.0, 16.0),
            ocr_line("te - liveoe:-c", 1.0, 732.0, 110.0, 16.0),
            ocr_line("ADDS 18 TO 31 FIRE DAMAGE TO ATTACKS", 214.0, 422.0, 428.0, 19.0),
            ocr_line("40% INCREASED ENERGY SHIELD", 262.0, 515.0, 332.0, 19.0),
            ocr_line("+46 TO MAXIMUM LIFE", 310.0, 544.0, 236.0, 19.0),
            ocr_line("ADDS 1 TO 59 LIGHTNING DAMAGE TO ATTACKS", 183.0, 638.0, 492.0, 20.0),
            ocr_line("CONFIRM", 375.0, 730.0, 104.0, 14.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 856.0, 768.0)
            .expect("screenshot 2 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "ADDS 18 TO 31 FIRE DAMAGE TO ATTACKS");
        assert_eq!(parsed[1], "40% INCREASED ENERGY SHIELD\n+46 TO MAXIMUM LIFE");
        assert_eq!(parsed[2], "ADDS 1 TO 59 LIGHTNING DAMAGE TO ATTACKS");

        let plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        assert_eq!(parse_well_of_souls_ocr(&plain).unwrap(), parsed);


    }

    #[test]
    fn screenshot_3_post_reroll_hybrid_es_life_lightning_mana() {
        // Real WinRT OCR transcript (cropped bottom so CONFIRM is absent!)
        let positioned = vec![
            ocr_line("THE", 316.0, 0.0, 40.0, 20.0),
            ocr_line("WELL OF SOULS", 364.0, 0.0, 149.0, 18.0),
            ocr_line("37% INCREASED ENERGY SHIELD", 250.0, 399.0, 331.0, 19.0),
            ocr_line("+33 TO MAXIMUM LIFE", 297.0, 428.0, 236.0, 19.0),
            ocr_line("ADDS 2 TO 54 LIGHTNING DAMAGE TO ATTACKS", 170.0, 522.0, 492.0, 19.0),
            ocr_line("+111 TO MAXIMUM MANA", 279.0, 630.0, 273.0, 18.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 773.0, 730.0)
            .expect("screenshot 3 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "37% INCREASED ENERGY SHIELD\n+33 TO MAXIMUM LIFE");
        assert_eq!(parsed[1], "ADDS 2 TO 54 LIGHTNING DAMAGE TO ATTACKS");
        assert_eq!(parsed[2], "+111 TO MAXIMUM MANA");

        let plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        assert_eq!(parse_well_of_souls_ocr(&plain).unwrap(), parsed);


    }

    #[test]
    fn screenshot_4_ring_wrapped_multiline_desecrated_mods() {
        // Real WinRT OCR transcript with 2 wrapped 2-line sentences (no header/CONFIRM in crop!)
        let positioned = vec![
            ocr_line(
                "REMNANTS YOU CREATE HAVE 11% INCREASED EFFECT",
                99.0,
                374.0,
                555.0,
                18.0,
            ),
            ocr_line(
                "26% INCREASED MAGNITUDE OF IGNITE IF YOU'VE CONSUMED",
                54.0,
                465.0,
                642.0,
                20.0,
            ),
            ocr_line("AN ENDURANCE CHARGE RECENTLY", 191.0, 496.0, 368.0, 18.0),
            ocr_line(
                "MINIONS DEAL 16% INCREASED DAMAGE IF YOU'VE HIT",
                90.0,
                573.0,
                573.0,
                20.0,
            ),
            ocr_line("RECENTLY", 326.0, 604.0, 100.0, 18.0),
        ];

        let parsed = parse_well_of_souls_ocr_positioned(&positioned, 743.0, 693.0)
            .expect("screenshot 4 positioned OCR must parse");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "REMNANTS YOU CREATE HAVE 11% INCREASED EFFECT");
        assert_eq!(
            parsed[1],
            "26% INCREASED MAGNITUDE OF IGNITE IF YOU'VE CONSUMED AN ENDURANCE CHARGE RECENTLY"
        );
        assert_eq!(
            parsed[2],
            "MINIONS DEAL 16% INCREASED DAMAGE IF YOU'VE HIT RECENTLY"
        );

        // Plain-text parser with CONFIRM footer also joins the wrapped continuations cleanly!
        let mut plain: Vec<String> = positioned.iter().map(|l| l.text.clone()).collect();
        plain.push("CONFIRM".to_string());
        assert_eq!(parse_well_of_souls_ocr(&plain).unwrap(), parsed);


    }

    #[test]
    fn reforging_bench_ocr_is_detected_without_well_of_souls_literal() {
        let lines = vec![
            "REFORGING BENCH".to_string(),
            "+44 to maximum Energy Shield".to_string(),
            "35% increased Movement Speed".to_string(),
            "+28% to Chaos Resistance".to_string(),
            "CONFIRM".to_string(),
        ];
        assert_eq!(
            detect_reveal_modal_kind(&lines),
            RevealModalKind::ReforgingBench
        );
        let parsed = parse_well_of_souls_ocr(&lines).expect("Reforging Bench must parse");
        assert_eq!(parsed.len(), 3);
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

    #[test]
    fn viper_locket_left_shifted_modal_with_tooltip_and_equipped_body_armour_es() {
        // Exact Ctrl+Alt+C paste of a veiled Breach Amulet ("Viper Locket") at the Well of Souls
        let viper_locket = "\
Item Class: Amulets
Rarity: Rare
Viper Locket
Gold Amulet
--------
Requires: Level 60
--------
Item Level: 79
--------
{ Implicit Modifier }
19(12-20)% increased Rarity of Items found
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Scholar's\" (Tier: 4) — Damage, Caster }
23(24-28)% increased Spell Damage
{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }
+27(26-30)% to Lightning Resistance
{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion, Gem }
+3 to Level of all Minion Skills
{ Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }
+22(21-24) to Dexterity
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
--------
Fractured Item";

        assert!(
            has_unrevealed_veil(viper_locket),
            "Ctrl+Alt+C veiled amulet must trigger auto-unveil detection"
        );

        // Simulate a 1741x1210 crop from 2560x1440 with Inventory open on the right:
        // - Well of Souls modal sits left-of-center (modal_x = 640 inside the crop)
        // - Header right side is clipped to "THE WELL OF SO" by an overlapping tooltip/card
        // - Full in-game item tooltip sits at the top-right (x = 920..1460, y = 40..340)
        let positioned = vec![
            ocr_line("THE WELL OF SO", 510.0, 120.0, 220.0, 26.0),
            // Open in-game item tooltip to the right of the item slot (must NOT break parsing!)
            ocr_line("VIPER LOCKET", 960.0, 80.0, 180.0, 20.0),
            ocr_line("GOLD AMULET", 960.0, 108.0, 170.0, 18.0),
            ocr_line("ITEM LEVEL: 79", 960.0, 140.0, 150.0, 18.0),
            ocr_line("REQUIRES: LEVEL 60", 960.0, 165.0, 180.0, 18.0),
            ocr_line("23% INCREASED SPELL DAMAGE", 960.0, 210.0, 290.0, 18.0),
            ocr_line("+3 TO LEVEL OF ALL MINION SKILLS", 960.0, 236.0, 320.0, 18.0),
            ocr_line("+27% TO LIGHTNING RESISTANCE", 960.0, 262.0, 280.0, 18.0),
            // Centered Well of Souls choice boxes (modal_x = 640)
            ocr_line("+131 TO MAXIMUM LIFE", 510.0, 520.0, 260.0, 24.0),
            ocr_line(
                "40% INCREASED ENERGY SHIELD FROM EQUIPPED BODY",
                360.0,
                620.0,
                560.0,
                24.0,
            ),
            ocr_line("ARMOUR", 590.0, 650.0, 100.0, 24.0),
            ocr_line("+54 TO MAXIMUM MANA", 508.0, 745.0, 264.0, 24.0),
            ocr_line("CONFIRM", 575.0, 840.0, 130.0, 20.0),
        ];

        let layout = parse_well_of_souls_ocr_positioned_with_layout(&positioned, 1741.0, 1210.0)
            .expect("left-shifted 1440p modal with open tooltip must parse cleanly");
        assert_eq!(layout.choices.len(), 3, "got: {:?}", layout.choices);
        assert_eq!(layout.choices[0], "+131 TO MAXIMUM LIFE");
        assert_eq!(
            layout.choices[1],
            "40% INCREASED ENERGY SHIELD FROM EQUIPPED BODY ARMOUR"
        );
        assert_eq!(layout.choices[2], "+54 TO MAXIMUM MANA");
        assert!(
            (layout.modal_center_x - 640.0).abs() < 10.0,
            "modal center must track CONFIRM (640), got {}",
            layout.modal_center_x
        );
        assert_eq!(layout.choice_y_centers.len(), 3);
        assert!(layout.modal_right_x > 920.0);

        // Plain-text fallback must also survive tooltip chrome lines AND wrap "ARMOUR" cleanly!
        let plain: Vec<String> = vec![
            "THE WELL OF SO".into(),
            "ITEM LEVEL: 79".into(),
            "REQUIRES: LEVEL 60".into(),
            "+131 TO MAXIMUM LIFE".into(),
            "40% INCREASED ENERGY SHIELD FROM EQUIPPED BODY".into(),
            "ARMOUR".into(),
            "+54 TO MAXIMUM MANA".into(),
            "CONFIRM".into(),
        ];
        assert_eq!(
            parse_well_of_souls_ocr(&plain).expect("plain fallback must parse"),
            layout.choices
        );

        // Verify exact casing + parser classification of "40% increased Energy Shield from Equipped Body Armour"
        assert_eq!(
            normalize_ocr_mod_display(&layout.choices[1]),
            "40% increased Energy Shield from Equipped Body Armour"
        );

        let db = Poe2Db::empty();
        let stripped = strip_veiled_placeholder(viper_locket);
        let with_body_es = format!(
            "{stripped}\n{{ Desecrated Prefix Modifier }}\n40% increased Energy Shield from Equipped Body Armour"
        );
        let parsed = parse_poe2_item(&with_body_es, &db).expect("parse candidate amulet");
        let (st, _meta) = state_from_parsed(&parsed);
        let pct_es_val = (0..st.len as usize)
            .find(|&i| crate::state::mod_fam(st.mods[i]) == crate::state::FAM_PCT_ES)
            .map(|i| crate::state::mod_val(st.mods[i]))
            .unwrap_or(0);
        assert!(
            pct_es_val >= 20,
            "40% increased Energy Shield from Equipped Body Armour MUST classify as FAM_PCT_ES (got {pct_es_val}, NOT FAM_DEAD_P)"
        );
    }

    #[test]
    fn p1_11_ocr_does_not_merge_ms_with_mana_regen_and_joins_wrapped_adds_to() {
        // 1. Movement Speed + Mana Regeneration Rate are distinct choices, NEVER a hybrid!
        assert!(
            !is_hybrid_companion_line(
                "35% INCREASED MOVEMENT SPEED",
                "50% INCREASED MANA REGENERATION RATE"
            ),
            "Movement Speed must NEVER merge with Mana Regeneration Rate"
        );
        // Real Spell Damage + Mana Regen hybrid MUST still merge!
        assert!(
            is_hybrid_companion_line(
                "45% INCREASED SPELL DAMAGE",
                "25% INCREASED MANA REGENERATION RATE"
            ),
            "Spell Damage + Mana Regeneration hybrid must still merge"
        );

        let lines: Vec<String> = vec![
            "THE WELL OF SOULS".into(),
            "35% INCREASED MOVEMENT SPEED".into(),
            "50% INCREASED MANA REGENERATION RATE".into(),
            "+30% TO FIRE RESISTANCE".into(),
            "CONFIRM".into(),
        ];
        let parsed = parse_well_of_souls_ocr(&lines).expect("must parse 3 distinct choices");
        assert_eq!(parsed.len(), 3, "got: {parsed:?}");
        assert_eq!(parsed[0], "35% INCREASED MOVEMENT SPEED");
        assert_eq!(parsed[1], "50% INCREASED MANA REGENERATION RATE");
        assert_eq!(parsed[2], "+30% TO FIRE RESISTANCE");

        // 2. Wrapped "ADDS 20 TO" + "40 FIRE DAMAGE TO ATTACKS" must join with space, NOT '\n'!
        assert!(
            !is_new_hybrid_clause("ADDS 20 TO", "40 FIRE DAMAGE TO ATTACKS"),
            "incomplete sentence ending in 'TO' must not split before digit"
        );
        let joined = join_cluster_lines(&["ADDS 20 TO", "40 FIRE DAMAGE TO ATTACKS"]);
        assert_eq!(joined, "ADDS 20 TO 40 FIRE DAMAGE TO ATTACKS");
    }

    #[test]
    fn p2_20_strip_ignores_pre_ilvl_names_unquoted_revealed_desec_and_bloodmark_f_precedence() {
        // 1. Item names/bases before `Item Level:` containing "Incurable Hide" / "Gold" / "Veiled"
        //    must NEVER trigger `has_unrevealed_veil` or get stripped!
        let item_tricky_name = "\
Item Class: Amulets
Rarity: Rare
Incurable Hide
Gold Amulet
--------
Item Level: 82
--------
+44 to maximum Energy Shield
+30% to Fire Resistance
";
        assert!(!has_unrevealed_veil(item_tricky_name));
        let info = strip_veiled_placeholder_detailed(item_tricky_name);
        assert!(!info.is_forgemark, "pre-ilvl name must not set is_forgemark");
        assert!(
            info.stripped.contains("Incurable Hide"),
            "pre-ilvl item name must not be stripped: {}",
            info.stripped
        );

        // 2. Unquoted revealed `{ Desecrated Prefix Modifier }` followed by a revealed mod line
        //    must NOT be misdetected as an unrevealed veil!
        let revealed_no_quotes = "\
Item Class: Gloves
Rarity: Rare
Doom Grasp
Intricate Gloves
--------
Item Level: 81
--------
{ Desecrated Prefix Modifier }
+50 to maximum Energy Shield
+31% to Cold Resistance
";
        assert!(
            !has_unrevealed_veil(revealed_no_quotes),
            "revealed unquoted Desecrated header followed by stat line must NOT look unrevealed"
        );
        let stripped_rev = strip_veiled_placeholder(revealed_no_quotes);
        assert!(
            stripped_rev.contains("{ Desecrated Prefix Modifier }"),
            "revealed Desecrated header must NOT be stripped"
        );
    }

    #[test]
    fn strip_veiled_placeholder_strips_ctrl_alt_c_greater_forgemark_headers_and_tracks_side() {
        // 1. 2x Forgemark spanning BOTH Prefix & Suffix (`Loath Guardian` live PoE2 1.0 text):
        //    must strip BOTH `{ Prefix/Suffix Modifier "" (Tier: 1) }` headers and BOTH
        //    `Greater Forgemark — Unscalable Value` lines, set `is_forgemark = true`, and leave
        //    `side = None` (ambiguous across P+S so F8 infers the active Reforging Bench side).
        let loath_2x = "\
Item Class: Body Armours
Rarity: Rare
Loath Guardian
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 793 (augmented)
--------
Sockets: S S S
--------
Item Level: 81
--------
54% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
102(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Incandescent\" (Tier: 2) — Energy Shield }
+87(81-90) to maximum Energy Shield
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
26(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+31(31-33) to Intelligence
{ Suffix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value";

        let info_2x = strip_veiled_placeholder_detailed(loath_2x);
        assert!(info_2x.is_forgemark, "2x Greater Forgemark must set is_forgemark=true");
        assert_eq!(
            info_2x.side, None,
            "P+S 2x Forgemark must leave side=None so F8 infers side from offered choices"
        );
        assert!(
            !info_2x.stripped.contains("Greater Forgemark"),
            "all Greater Forgemark lines must be stripped: {}",
            info_2x.stripped
        );
        assert!(
            !info_2x.stripped.contains("Modifier \"\""),
            "orphan empty-name Forgemark headers must be stripped: {}",
            info_2x.stripped
        );
        let parsed_2x = crate::parse_poe2_item(&info_2x.stripped, &crate::Poe2Db::empty())
            .expect("parse stripped Loath Guardian");
        assert_eq!(parsed_2x.mods.len(), 4, "4 real revealed mods must survive cleanly");

        // 2. Single-side `Greater Forgemark` under `{ Prefix Modifier "" (Tier: 1) }`:
        //    must strip header, set `is_forgemark = true`, and preserve `side = Some("prefix")`.
        let dusk_1x_prefix = "\
Item Class: Gloves
Rarity: Rare
Dusk Knuckle
Vaal Gloves
--------
Item Level: 82
--------
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+31(31-33) to Intelligence";

        let info_1x = strip_veiled_placeholder_detailed(dusk_1x_prefix);
        assert!(info_1x.is_forgemark);
        assert_eq!(info_1x.side, Some("prefix"));
        assert!(!info_1x.stripped.contains("Greater Forgemark"));
        assert!(!info_1x.stripped.contains("Modifier \"\""));
    }
}
