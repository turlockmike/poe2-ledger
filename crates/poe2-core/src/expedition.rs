//! Passive PoE2 Expedition "Runeshape Combinations" & Remnant reward OCR parser and pricer.
//!
//! 100% pure-Rust, zero I/O, zero screen captures — processes positioned OCR lines from a single
//! manual `F8` capture against the active [`PriceBook`], matching stack counts, resiliently
//! handling OCR typos and garbled stack prefixes (`"1.0d each"` fallback), and flagging the
//! single highest-value reward row (`is_best = true`).

use crate::market::PriceBook;
use crate::models::{ExpeditionOverlayCard, ExpeditionRewardRow, PixelBox};

/// Parse positioned WinRT OCR lines from a manually captured frame and price PoE2 Expedition
/// "Runeshape Combinations" / Remnant reward rows against `book`.
///
/// Returns `None` on non-Expedition screens (requires a matching Expedition panel header AND at
/// least one positively priced reward row) to guarantee zero false positives on stash, inventory,
/// or hideout frames.
pub fn parse_and_price_expedition_ocr(
    lines: &[(String, PixelBox)],
    book: &PriceBook,
    cpd: f64,
    ex_per_div: f64,
) -> Option<ExpeditionOverlayCard> {
    if lines.is_empty() || book.by_name.is_empty() {
        return None;
    }

    let merged = merge_adjacent_quantity_fragments(lines);

    // 1. Detect Expedition Runeshape Combinations / Remnant panel header.
    let mut header_idx: Option<usize> = None;
    let mut header_kind = HeaderKind::None;
    for (idx, (text, _)) in merged.iter().enumerate() {
        let kind = classify_expedition_header(text);
        if kind != HeaderKind::None {
            header_idx = Some(idx);
            header_kind = kind;
            break;
        }
    }
    let header_idx = header_idx?;

    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else {
        22.5
    };
    let eff_ex = if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else if book.ex_per_div.is_finite() && book.ex_per_div > 0.0 {
        book.ex_per_div
    } else {
        150.0
    };

    // Precompute normalized PriceBook keys once for fast, deterministic matching.
    let mut catalog: Vec<NormalizedPriceEntry<'_>> = book
        .by_name
        .iter()
        .filter(|(_, p)| p.divine.is_finite() && p.divine > 0.0)
        .map(|(name, price)| {
            let norm = normalize_text(name);
            let words: Vec<String> = norm.split_whitespace().map(str::to_string).collect();
            let ocr_norm = ocr_homoglyph_norm(&norm);
            NormalizedPriceEntry {
                name: name.as_str(),
                norm,
                ocr_norm,
                words,
                divine: price.divine,
            }
        })
        .collect();
    // Sort lexicographically so matching & tie-breaking are 100% deterministic across runs.
    catalog.sort_by(|a, b| a.name.cmp(b.name));

    let mut rows: Vec<ExpeditionRewardRow> = Vec::new();
    for (idx, (raw_text, anchor_box)) in merged.iter().enumerate() {
        if idx == header_idx || classify_expedition_header(raw_text) != HeaderKind::None {
            continue;
        }
        let trimmed = raw_text.trim();
        if trimmed.len() < 3 {
            continue;
        }

        let parsed = parse_quantity_and_candidate(trimmed);
        if parsed.candidate.len() < 3 {
            continue;
        }

        // First try matching the stripped candidate name; if that fails and no garbled prefix was
        // seen, also try the full trimmed line (in case an item name begins with a number).
        let matched = match_price_entry(&parsed.candidate, book, &catalog).or_else(|| {
            if !parsed.garbled_qty && parsed.quantity.is_some() && parsed.candidate != trimmed {
                match_price_entry(trimmed, book, &catalog)
            } else {
                None
            }
        });

        let Some((matched_name, unit_price_div)) = matched else {
            continue;
        };

        let (quantity, is_each, total_price_div) = if parsed.garbled_qty {
            (None, true, unit_price_div)
        } else {
            let qty = parsed.quantity.unwrap_or(1).max(1);
            (Some(qty), false, unit_price_div * f64::from(qty))
        };

        let price_label = format_expedition_price(total_price_div, eff_cpd, eff_ex, is_each);
        rows.push(ExpeditionRewardRow {
            raw_text: trimmed.to_string(),
            matched_name: matched_name.to_string(),
            quantity,
            unit_price_div,
            total_price_div,
            price_label,
            is_each,
            is_best: false,
            anchor_box: *anchor_box,
        });
    }

    if rows.is_empty() {
        return None;
    }

    // Order top-to-bottom (then left-to-right) matching on-screen layout.
    rows.sort_by_key(|r| (r.anchor_box.y, r.anchor_box.x));

    // Mark the single strictly highest total_price_div (> 0.0) row as `#1 BEST`.
    let mut best_idx: Option<usize> = None;
    let mut best_val = 0.0_f64;
    for (idx, row) in rows.iter().enumerate() {
        if row.total_price_div > best_val {
            best_val = row.total_price_div;
            best_idx = Some(idx);
        }
    }
    if let Some(i) = best_idx {
        rows[i].is_best = true;
    }

    // Union bounding box covering the header line and all priced reward rows.
    let mut panel_box = merged[header_idx].1;
    for r in &rows {
        panel_box = union_box(panel_box, r.anchor_box);
    }

    let title = match header_kind {
        HeaderKind::Runeshape => "Runeshape Combinations".to_string(),
        HeaderKind::Remnant => "Expedition Remnant".to_string(),
        HeaderKind::None => unreachable!(),
    };

    Some(ExpeditionOverlayCard {
        title,
        panel_box,
        rows,
        best_value_div: best_val,
        elapsed_ms: 0,
    })
}

/// Format an Expedition reward value in the cleanest PoE2 currency unit:
/// - `>= 0.95d` -> `1.5d`
/// - `>= 1c`    -> `12c`
/// - otherwise  -> `14ex`
///
/// Appends `" each"` when `is_each` is `true` (garbled stack quantity fallback).
pub fn format_expedition_price(total_div: f64, cpd: f64, ex_per_div: f64, is_each: bool) -> String {
    let base = if !total_div.is_finite() || total_div <= 0.0 {
        "0ex".to_string()
    } else if total_div >= 0.95 {
        format!("{total_div:.1}d")
    } else {
        let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
            cpd
        } else {
            22.5
        };
        let eff_ex = if ex_per_div.is_finite() && ex_per_div > 0.0 {
            ex_per_div
        } else {
            150.0
        };
        let chaos = total_div * eff_cpd;
        if chaos >= 1.0 {
            format!("{:.0}c", chaos.round())
        } else {
            let ex = total_div * eff_ex;
            if ex >= 1.0 {
                format!("{:.0}ex", ex.round())
            } else if ex >= 0.1 {
                format!("{ex:.1}ex")
            } else {
                "<1ex".to_string()
            }
        }
    };
    if is_each {
        format!("{base} each")
    } else {
        base
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderKind {
    None,
    Runeshape,
    Remnant,
}

fn classify_expedition_header(raw: &str) -> HeaderKind {
    let norm = normalize_text(raw);
    if norm.is_empty() {
        return HeaderKind::None;
    }
    let compact = norm.replace(' ', "");
    if compact.contains("runeshape")
        || norm.contains("rune shape")
        || norm.contains("combinations")
        || norm.contains("combination")
    {
        return HeaderKind::Runeshape;
    }
    for tok in norm.split_whitespace() {
        if tok.len() >= 7 && levenshtein(tok, "runeshape") <= 2 {
            return HeaderKind::Runeshape;
        }
        if tok.len() >= 9 && levenshtein(tok, "combinations") <= 2 {
            return HeaderKind::Runeshape;
        }
        if tok == "remnant"
            || tok == "remnants"
            || (tok.len() >= 6 && levenshtein(tok, "remnant") <= 1)
            || (tok.len() >= 7 && levenshtein(tok, "remnants") <= 1)
        {
            return HeaderKind::Remnant;
        }
    }
    HeaderKind::None
}

struct NormalizedPriceEntry<'a> {
    name: &'a str,
    norm: String,
    ocr_norm: String,
    words: Vec<String>,
    divine: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedRewardLine {
    quantity: Option<u32>,
    garbled_qty: bool,
    candidate: String,
}

fn is_mult_char(c: char) -> bool {
    matches!(c, 'x' | 'X' | '×')
}

/// Merge WinRT OCR lines where a short leading stack token (e.g. `"3x"`, `"?x"`, `"25"`) was
/// segmented into its own box immediately to the left of the item name on the exact same row.
fn merge_adjacent_quantity_fragments(lines: &[(String, PixelBox)]) -> Vec<(String, PixelBox)> {
    if lines.len() < 2 {
        return lines.to_vec();
    }
    let mut used = vec![false; lines.len()];
    let mut out: Vec<(String, PixelBox)> = Vec::with_capacity(lines.len());

    for i in 0..lines.len() {
        if used[i] {
            continue;
        }
        let (ref txt, b) = lines[i];
        let trimmed = txt.trim();
        if looks_like_standalone_qty_token(trimmed) {
            let mut best_j: Option<(usize, i32)> = None;
            for (j, (other_txt, ob)) in lines.iter().enumerate() {
                if i == j || used[j] || other_txt.trim().len() < 3 {
                    continue;
                }
                let max_h = b.height.max(ob.height).max(12);
                let dy = (b.center_y() - ob.center_y()).abs();
                let gap = ob.x - b.right();
                let max_gap = (max_h * 5 / 2).max(36);
                if dy <= (max_h * 6 / 10).max(8)
                    && gap >= -6
                    && gap <= max_gap
                    && best_j.is_none_or(|(_, g)| gap < g)
                {
                    best_j = Some((j, gap));
                }
            }
            if let Some((j, _)) = best_j {
                used[i] = true;
                used[j] = true;
                let combined = format!("{trimmed} {}", lines[j].0.trim());
                out.push((combined, union_box(b, lines[j].1)));
                continue;
            }
        }
        used[i] = true;
        out.push((txt.clone(), b));
    }
    out
}

fn looks_like_standalone_qty_token(tok: &str) -> bool {
    let t = tok.trim();
    if t.is_empty() || t.chars().count() > 6 {
        return false;
    }
    parse_qty_token(t).is_some() || is_garbled_qty_token(t)
}

/// Parse a standalone stack-count token such as `"3x"`, `"3×"`, `"x3"`, `"×3"`, `"25"`, `"(3)"`.
fn parse_qty_token(tok: &str) -> Option<u32> {
    let t = tok.trim();
    if t.is_empty() {
        return None;
    }
    // "(3)"
    if let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
        && !inner.is_empty()
        && inner.chars().all(|c| c.is_ascii_digit())
    {
        return inner.parse::<u32>().ok().filter(|&n| (1..=99_999).contains(&n));
    }
    // "3x" / "3×" / "3X"
    if let Some(last) = t.chars().last()
        && is_mult_char(last)
    {
        let num = &t[..t.len() - last.len_utf8()];
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            return num.parse::<u32>().ok().filter(|&n| (1..=99_999).contains(&n));
        }
    }
    // "x3" / "×3" / "X3"
    if let Some(first) = t.chars().next()
        && is_mult_char(first)
    {
        let num = &t[first.len_utf8()..];
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            return num.parse::<u32>().ok().filter(|&n| (1..=99_999).contains(&n));
        }
    }
    // Bare digits ("25")
    if t.chars().all(|c| c.is_ascii_digit()) {
        return t.parse::<u32>().ok().filter(|&n| (1..=99_999).contains(&n));
    }
    None
}

/// Returns `true` when a leading/trailing token clearly represents a garbled stack multiplier
/// whose digit could not be reliably OCR'd (e.g. `"?x"`, `"?×"`, `"x?"`, `"#x"`, `"~x"`, `"0x"`,
/// `"Ox"`, `"Ix"`, `"lx"`, `"x"`, `"×"`, `"?"`).
fn is_garbled_qty_token(tok: &str) -> bool {
    let t = tok.trim();
    if t.is_empty() || t.chars().count() > 4 {
        return false;
    }
    // Bare multiplier symbol `"x"` / `"×"` / `"X"` or lone `"?"` / `"#"`
    if matches!(t, "x" | "X" | "×" | "?" | "#" | "~" | "??") {
        return true;
    }
    // Zero multiplier (`0x`, `x0`) is invalid -> treat as unreadable stack count
    if matches!(t, "0x" | "0X" | "0×" | "x0" | "X0" | "×0") {
        return true;
    }
    // `<garbage>x` / `<garbage>×` (1..=3 chars before x/×)
    if let Some(last) = t.chars().last()
        && is_mult_char(last)
    {
        let prefix = &t[..t.len() - last.len_utf8()];
        if !prefix.is_empty() && prefix.chars().count() <= 3 {
            let has_non_digit = prefix.chars().any(|c| !c.is_ascii_digit());
            let valid_garble = prefix.chars().all(|c| {
                matches!(
                    c,
                    '?' | '#' | '~' | '*' | '!' | '|' | 'O' | 'o' | 'I' | 'l' | 'S' | 's' | 'B'
                ) || c.is_ascii_digit()
            });
            if has_non_digit && valid_garble {
                return true;
            }
        }
    }
    // `x<garbage>` / `×<garbage>`
    if let Some(first) = t.chars().next()
        && is_mult_char(first)
    {
        let suffix = &t[first.len_utf8()..];
        if !suffix.is_empty() && suffix.chars().count() <= 3 {
            let has_non_digit = suffix.chars().any(|c| !c.is_ascii_digit());
            let valid_garble = suffix.chars().all(|c| {
                matches!(
                    c,
                    '?' | '#' | '~' | '*' | '!' | '|' | 'O' | 'o' | 'I' | 'l' | 'S' | 's' | 'B'
                ) || c.is_ascii_digit()
            });
            if has_non_digit && valid_garble {
                return true;
            }
        }
    }
    false
}

fn strip_row_chrome(raw: &str) -> &str {
    raw.trim()
        .trim_start_matches(['•', '·', '-', '–', '—', '>', '[', ']', '{', '}'])
        .trim_end_matches(['.', ',', ':', ';', ']', '}'])
        .trim()
}

fn is_single_mult_token(tok: &str) -> bool {
    let mut chars = tok.chars();
    matches!((chars.next(), chars.next()), (Some(ch), None) if is_mult_char(ch))
}

fn parse_quantity_and_candidate(raw: &str) -> ParsedRewardLine {
    let cleaned = strip_row_chrome(raw);
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    if tokens.is_empty() {
        return ParsedRewardLine {
            quantity: None,
            garbled_qty: false,
            candidate: String::new(),
        };
    }

    // 1. Two-token leading forms: "3 x Divine Orb", "x 3 Divine Orb", "? x Divine Orb", "x ? Divine Orb"
    if tokens.len() >= 3 {
        let t0 = tokens[0];
        let t1 = tokens[1];
        if is_single_mult_token(t1) {
            if let Some(q) = parse_qty_token(t0) {
                return ParsedRewardLine {
                    quantity: Some(q),
                    garbled_qty: false,
                    candidate: strip_row_chrome(&tokens[2..].join(" ")).to_string(),
                };
            }
            if is_garbled_qty_token(t0) || t0 == "0" {
                return ParsedRewardLine {
                    quantity: None,
                    garbled_qty: true,
                    candidate: strip_row_chrome(&tokens[2..].join(" ")).to_string(),
                };
            }
        }
        if is_single_mult_token(t0) {
            if let Some(q) = parse_qty_token(t1) {
                return ParsedRewardLine {
                    quantity: Some(q),
                    garbled_qty: false,
                    candidate: strip_row_chrome(&tokens[2..].join(" ")).to_string(),
                };
            }
            if is_garbled_qty_token(t1) || t1 == "0" {
                return ParsedRewardLine {
                    quantity: None,
                    garbled_qty: true,
                    candidate: strip_row_chrome(&tokens[2..].join(" ")).to_string(),
                };
            }
        }
    }

    // 2. Single-token leading form: "3x Divine Orb", "3× Divine Orb", "x3 Divine Orb",
    //    "25 Chaos Orb", "?x Divine Orb", "x? Divine Orb"
    if tokens.len() >= 2 {
        let t0 = tokens[0];
        if let Some(q) = parse_qty_token(t0) {
            return ParsedRewardLine {
                quantity: Some(q),
                garbled_qty: false,
                candidate: strip_row_chrome(&tokens[1..].join(" ")).to_string(),
            };
        }
        if is_garbled_qty_token(t0) {
            return ParsedRewardLine {
                quantity: None,
                garbled_qty: true,
                candidate: strip_row_chrome(&tokens[1..].join(" ")).to_string(),
            };
        }
    }

    // 3. Two-token trailing form: "Divine Orb x 3", "Divine Orb 3 x", "Divine Orb x ?"
    if tokens.len() >= 3 {
        let n = tokens.len();
        let prev = tokens[n - 2];
        let last = tokens[n - 1];
        if is_single_mult_token(prev) {
            if let Some(q) = parse_qty_token(last) {
                return ParsedRewardLine {
                    quantity: Some(q),
                    garbled_qty: false,
                    candidate: strip_row_chrome(&tokens[..n - 2].join(" ")).to_string(),
                };
            }
            if is_garbled_qty_token(last) || last == "0" {
                return ParsedRewardLine {
                    quantity: None,
                    garbled_qty: true,
                    candidate: strip_row_chrome(&tokens[..n - 2].join(" ")).to_string(),
                };
            }
        }
    }

    // 4. Single-token trailing form: "Divine Orb x3", "Divine Orb 3x", "Divine Orb (3)", "Divine Orb x?"
    if tokens.len() >= 2 {
        let last = tokens[tokens.len() - 1];
        // Only treat trailing token as quantity if it has explicit multiplier/parens or garble
        // (avoid stripping Roman numerals or plain trailing numbers from item names).
        let has_mult_or_parens = last.chars().any(is_mult_char)
            || (last.starts_with('(') && last.ends_with(')'));
        if has_mult_or_parens {
            if let Some(q) = parse_qty_token(last) {
                return ParsedRewardLine {
                    quantity: Some(q),
                    garbled_qty: false,
                    candidate: strip_row_chrome(&tokens[..tokens.len() - 1].join(" ")).to_string(),
                };
            }
            if is_garbled_qty_token(last) {
                return ParsedRewardLine {
                    quantity: None,
                    garbled_qty: true,
                    candidate: strip_row_chrome(&tokens[..tokens.len() - 1].join(" ")).to_string(),
                };
            }
        }
    }

    ParsedRewardLine {
        quantity: None,
        garbled_qty: false,
        candidate: cleaned.to_string(),
    }
}

fn match_price_entry<'a>(
    candidate: &str,
    book: &'a PriceBook,
    catalog: &[NormalizedPriceEntry<'a>],
) -> Option<(&'a str, f64)> {
    // Tier 1: Exact match in PriceBook
    if let Some((k, p)) = book.by_name.get_key_value(candidate)
        && p.divine.is_finite()
        && p.divine > 0.0
    {
        return Some((k.as_str(), p.divine));
    }

    let cand_norm = normalize_text(candidate);
    if cand_norm.len() < 4 || !cand_norm.chars().any(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let cand_singular = cand_norm.strip_suffix('s').unwrap_or(&cand_norm);

    // Tier 2: Case-insensitive & punctuation-normalized exact match (plus plural singularization)
    for entry in catalog {
        if entry.norm == cand_norm || entry.norm == cand_singular {
            return Some((entry.name, entry.divine));
        }
    }

    // Tier 3: OCR homoglyph match (`Divlne Orb`, `Exa1ted Orb`, `Omen of Whittllng`)
    let cand_ocr = ocr_homoglyph_norm(&cand_norm);
    let cand_ocr_sing = ocr_homoglyph_norm(cand_singular);
    for entry in catalog {
        if (entry.ocr_norm == cand_ocr || entry.ocr_norm == cand_ocr_sing)
            && levenshtein(&cand_norm, &entry.norm) <= 3
        {
            return Some((entry.name, entry.divine));
        }
    }

    // Tier 4: Bounded Levenshtein + token-overlap fuzzy match
    let cand_words: Vec<&str> = cand_norm.split_whitespace().collect();
    let cand_tier = extract_tier_qualifier(&cand_words);
    let mut best: Option<(&'a str, f64, usize, i32, usize)> = None;

    for entry in catalog {
        // Word-count guard prevents short substrings from matching multi-word distinct items
        if cand_words.len().abs_diff(entry.words.len()) > 1 {
            continue;
        }
        // Never cross-match distinct currency tiers (Lesser / Greater / Perfect)
        let entry_words_ref: Vec<&str> = entry.words.iter().map(String::as_str).collect();
        let entry_tier = extract_tier_qualifier(&entry_words_ref);
        if cand_tier != entry_tier {
            continue;
        }

        let max_len = cand_norm.len().max(entry.norm.len());
        let max_dist = match max_len {
            0..=6 => 1,
            7..=12 => 2,
            _ => 3,
        };
        if cand_norm.len().abs_diff(entry.norm.len()) > max_dist {
            continue;
        }

        let d_raw = levenshtein(&cand_norm, &entry.norm);
        let d_sing = if cand_singular != cand_norm {
            levenshtein(cand_singular, &entry.norm)
        } else {
            d_raw
        };
        let dist = d_raw.min(d_sing);
        if dist > max_dist || (dist as f64 / max_len as f64) > 0.24 {
            continue;
        }

        // Token-overlap check: at least half of candidate tokens must fuzzy-match a key token
        let mut matched_tokens = 0usize;
        for cw in &cand_words {
            let cw_sing = cw.strip_suffix('s').unwrap_or(cw);
            let hit = entry.words.iter().any(|ew| {
                ew == cw
                    || ew == cw_sing
                    || ocr_homoglyph_norm(cw) == ocr_homoglyph_norm(ew)
                    || (cw.len().max(ew.len()) >= 4 && levenshtein(cw, ew) <= 1)
            });
            if hit {
                matched_tokens += 1;
            }
        }
        let overlap_bp = ((matched_tokens * 1000) / cand_words.len().max(1)) as i32;
        if overlap_bp < 500 {
            continue;
        }

        let len_diff = cand_norm.len().abs_diff(entry.norm.len());
        let is_better = match best {
            None => true,
            Some((b_name, _, b_dist, b_ov, b_ld)) => {
                (dist, -overlap_bp, len_diff, entry.name) < (b_dist, -b_ov, b_ld, b_name)
            }
        };
        if is_better {
            best = Some((entry.name, entry.divine, dist, overlap_bp, len_diff));
        }
    }

    best.map(|(name, div, _, _, _)| (name, div))
}

fn extract_tier_qualifier(words: &[&str]) -> Option<&'static str> {
    for &w in words {
        if w == "lesser" || (w.len() >= 5 && levenshtein(w, "lesser") <= 1) {
            return Some("lesser");
        }
        if w == "greater" || (w.len() >= 6 && levenshtein(w, "greater") <= 1) {
            return Some("greater");
        }
        if w == "perfect" || (w.len() >= 6 && levenshtein(w, "perfect") <= 1) {
            return Some("perfect");
        }
    }
    None
}

fn normalize_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        let mapped = match ch {
            '\'' | '’' | '`' => continue,
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            _ => ' ',
        };
        if mapped == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn ocr_homoglyph_norm(norm: &str) -> String {
    norm.chars()
        .map(|c| match c {
            '1' | '|' | '!' | 'l' => 'i',
            '0' => 'o',
            '5' => 's',
            other => other,
        })
        .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let ab: Vec<char> = a.chars().collect();
    let bb: Vec<char> = b.chars().collect();
    if ab.is_empty() {
        return bb.len();
    }
    if bb.is_empty() {
        return ab.len();
    }
    let mut prev: Vec<usize> = (0..=bb.len()).collect();
    let mut curr = vec![0usize; bb.len() + 1];
    for (i, &ca) in ab.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bb.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bb.len()]
}

fn union_box(a: PixelBox, b: PixelBox) -> PixelBox {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    PixelBox::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::Price;

    fn sample_book() -> PriceBook {
        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.chaos_per_div = 20.0;
        book.ex_per_div = 200.0;
        let items = [
            ("Divine Orb", 1.0, "Currency"),
            ("Chaos Orb", 0.05, "Currency"),
            ("Exalted Orb", 0.005, "Currency"),
            ("Greater Exalted Orb", 0.15, "Currency"),
            ("Perfect Exalted Orb", 0.60, "Currency"),
            ("Omen of Whittling", 3.5, "Ritual"),
            ("Exotic Coinage", 0.10, "Expedition"),
            ("Sun Artifact", 0.002, "Expedition"),
            ("Black Scythe Artifact", 0.003, "Expedition"),
        ];
        for (name, div, cat) in items {
            book.by_name.insert(
                name.to_string(),
                Price::simple(div, div * 200.0, div * 20.0, cat),
            );
        }
        book
    }

    #[test]
    fn parses_stack_counts_formats_units_and_highlights_single_best() {
        let book = sample_book();
        let lines = vec![
            (
                "Runeshape Combinations".to_string(),
                PixelBox::new(400, 180, 320, 32),
            ),
            (
                "3x Divine Orb".to_string(),
                PixelBox::new(410, 240, 220, 26),
            ),
            (
                "25 Chaos Orb".to_string(),
                PixelBox::new(410, 290, 210, 26),
            ),
            (
                "x3 Exotic Coinage".to_string(),
                PixelBox::new(410, 340, 230, 26),
            ),
            (
                "14× Exalted Orb".to_string(),
                PixelBox::new(410, 390, 210, 26),
            ),
            (
                "Sun Artifact x5".to_string(),
                PixelBox::new(410, 440, 210, 26),
            ),
        ];

        let card = parse_and_price_expedition_ocr(&lines, &book, 20.0, 200.0)
            .expect("expected Expedition card");
        assert_eq!(card.title, "Runeshape Combinations");
        assert_eq!(card.rows.len(), 5);
        assert!((card.best_value_div - 3.0).abs() < 1e-6);

        // Row 0: 3x Divine Orb -> 3.0d, strictly highest -> is_best = true
        assert_eq!(card.rows[0].matched_name, "Divine Orb");
        assert_eq!(card.rows[0].quantity, Some(3));
        assert_eq!(card.rows[0].price_label, "3.0d");
        assert!(!card.rows[0].is_each);
        assert!(card.rows[0].is_best);

        // Row 1: 25 Chaos Orb -> 1.25d -> "1.2d" or "1.3d" (>= 0.95d)
        assert_eq!(card.rows[1].matched_name, "Chaos Orb");
        assert_eq!(card.rows[1].quantity, Some(25));
        assert!((card.rows[1].total_price_div - 1.25).abs() < 1e-6);
        assert_eq!(card.rows[1].price_label, "1.2d");
        assert!(!card.rows[1].is_best);

        // Row 2: x3 Exotic Coinage -> 0.30d = 6c
        assert_eq!(card.rows[2].matched_name, "Exotic Coinage");
        assert_eq!(card.rows[2].quantity, Some(3));
        assert_eq!(card.rows[2].price_label, "6c");
        assert!(!card.rows[2].is_best);

        // Row 3: 14× Exalted Orb -> 0.07d = 1.4c -> "1c"
        assert_eq!(card.rows[3].matched_name, "Exalted Orb");
        assert_eq!(card.rows[3].quantity, Some(14));
        assert_eq!(card.rows[3].price_label, "1c");

        // Row 4: Sun Artifact x5 -> 0.01d = 0.2c (< 1c) = 2ex
        assert_eq!(card.rows[4].matched_name, "Sun Artifact");
        assert_eq!(card.rows[4].quantity, Some(5));
        assert_eq!(card.rows[4].price_label, "2ex");

        // Strictly one best row
        assert_eq!(card.rows.iter().filter(|r| r.is_best).count(), 1);
    }

    #[test]
    fn garbled_stack_prefix_falls_back_to_each_pricing() {
        let book = sample_book();
        let lines = vec![
            (
                "Runeshape Combinations".to_string(),
                PixelBox::new(300, 140, 300, 28),
            ),
            (
                "?x Divine Orb".to_string(),
                PixelBox::new(310, 200, 200, 24),
            ),
            (
                "x? Chaos Orb".to_string(),
                PixelBox::new(310, 240, 200, 24),
            ),
            (
                "Ox Exalted Orb".to_string(),
                PixelBox::new(310, 280, 200, 24),
            ),
        ];

        let card = parse_and_price_expedition_ocr(&lines, &book, 20.0, 200.0)
            .expect("expected card with each fallback");
        assert_eq!(card.rows.len(), 3);

        assert_eq!(card.rows[0].matched_name, "Divine Orb");
        assert_eq!(card.rows[0].quantity, None);
        assert!(card.rows[0].is_each);
        assert_eq!(card.rows[0].price_label, "1.0d each");
        assert!(card.rows[0].is_best);

        assert_eq!(card.rows[1].matched_name, "Chaos Orb");
        assert_eq!(card.rows[1].quantity, None);
        assert!(card.rows[1].is_each);
        assert_eq!(card.rows[1].price_label, "1c each");

        assert_eq!(card.rows[2].matched_name, "Exalted Orb");
        assert_eq!(card.rows[2].quantity, None);
        assert!(card.rows[2].is_each);
        assert_eq!(card.rows[2].price_label, "1ex each");
    }

    #[test]
    fn ocr_typo_resilience_matches_currency_omens_and_artifacts_without_tier_confusion() {
        let book = sample_book();
        let lines = vec![
            (
                "Runeshape Cornbinations".to_string(), // OCR typo in header
                PixelBox::new(500, 120, 320, 30),
            ),
            (
                "2x Divlne Orb".to_string(),
                PixelBox::new(510, 180, 200, 24),
            ),
            (
                "10x Exa1ted Orb".to_string(),
                PixelBox::new(510, 220, 200, 24),
            ),
            (
                "Omen of Whittllng".to_string(),
                PixelBox::new(510, 260, 240, 24),
            ),
            (
                "2x Greater Exa1ted Orb".to_string(),
                PixelBox::new(510, 300, 260, 24),
            ),
            (
                "50x Sun Artlfact".to_string(),
                PixelBox::new(510, 340, 210, 24),
            ),
        ];

        let card = parse_and_price_expedition_ocr(&lines, &book, 20.0, 200.0)
            .expect("expected fuzzy OCR match");
        assert_eq!(card.rows.len(), 5);
        assert_eq!(card.rows[0].matched_name, "Divine Orb");
        assert_eq!(card.rows[0].price_label, "2.0d");
        assert_eq!(card.rows[1].matched_name, "Exalted Orb");
        assert_eq!(card.rows[1].price_label, "1c");
        assert_eq!(card.rows[2].matched_name, "Omen of Whittling");
        assert_eq!(card.rows[2].price_label, "3.5d");
        assert!(card.rows[2].is_best, "Omen of Whittling (3.5d) should be #1 BEST");
        assert_eq!(card.rows[3].matched_name, "Greater Exalted Orb");
        assert_eq!(card.rows[3].price_label, "6c");
        assert_eq!(card.rows[4].matched_name, "Sun Artifact");
        assert_eq!(card.rows[4].price_label, "2c");
    }

    #[test]
    fn merges_split_quantity_box_adjacent_to_item_name() {
        let book = sample_book();
        let lines = vec![
            (
                "Expedition Remnant".to_string(),
                PixelBox::new(400, 100, 280, 28),
            ),
            ("4x".to_string(), PixelBox::new(410, 160, 30, 24)),
            ("Divine Orb".to_string(), PixelBox::new(452, 161, 140, 24)),
        ];

        let card = parse_and_price_expedition_ocr(&lines, &book, 20.0, 200.0)
            .expect("expected merged qty + name");
        assert_eq!(card.title, "Expedition Remnant");
        assert_eq!(card.rows.len(), 1);
        assert_eq!(card.rows[0].matched_name, "Divine Orb");
        assert_eq!(card.rows[0].quantity, Some(4));
        assert_eq!(card.rows[0].price_label, "4.0d");
        assert_eq!(card.rows[0].anchor_box, PixelBox::new(410, 160, 182, 25));
    }

    #[test]
    fn rejects_non_expedition_screens_and_header_without_priced_rows() {
        let book = sample_book();

        // Regular stash / hideout screen containing currency names but NO Expedition header
        let stash_lines = vec![
            ("Currency".to_string(), PixelBox::new(50, 50, 150, 28)),
            ("Divine Orb".to_string(), PixelBox::new(80, 120, 140, 24)),
            ("25 Chaos Orb".to_string(), PixelBox::new(80, 160, 140, 24)),
            ("Inventory".to_string(), PixelBox::new(1800, 50, 150, 28)),
        ];
        assert!(parse_and_price_expedition_ocr(&stash_lines, &book, 20.0, 200.0).is_none());

        // Well of Souls unveil screen -> rejected
        let unveil_lines = vec![
            ("Well of Souls".to_string(), PixelBox::new(900, 120, 240, 32)),
            ("Divine Orb".to_string(), PixelBox::new(920, 300, 160, 24)),
        ];
        assert!(parse_and_price_expedition_ocr(&unveil_lines, &book, 20.0, 200.0).is_none());

        // Expedition header with zero priced reward rows -> rejected
        let empty_exp = vec![
            (
                "Runeshape Combinations".to_string(),
                PixelBox::new(400, 180, 300, 28),
            ),
            (
                "Monsters have 30% more Life".to_string(),
                PixelBox::new(410, 230, 280, 24),
            ),
        ];
        assert!(parse_and_price_expedition_ocr(&empty_exp, &book, 20.0, 200.0).is_none());
    }
}
