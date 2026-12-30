//! What the craft card says: badges, banners, captions and odds, as plain text and colours.

use poe2_core::models::HudCraftCard;

const HUD_SURFACE_STALE_SECS: u64 = 21_600;

/// Resolve the concise subline text and hex color displayed under the HUD action title.
/// Prioritizes muted amber styling when a craft was demoted below `min_craft_net_div`.
pub fn resolve_hud_craft_subline(
    ch: &HudCraftCard,
    is_normal: bool,
    is_magic: bool,
    has_mod_map: bool,
) -> (Option<String>, &'static str) {
    let is_min_net_skipped = ch
        .min_net_note
        .as_deref()
        .is_some_and(|n| !n.trim().is_empty());
    if is_min_net_skipped {
        let sub = ch
            .move_subline
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(ch.min_net_note.as_deref())
            .map(sanitize_hud_single_line);
        return (sub, "#e6a84c");
    }
    if let Some(ref echo) = ch.echo_callout
        && !echo.trim().is_empty()
    {
        let col = if ch.echo_recommended == Some(true) {
            "#5ce8ab"
        } else {
            "#f0b94a"
        };
        return (Some(echo.clone()), col);
    }
    let omen_names: Vec<&str> = if !ch.omen_icon_names.is_empty() {
        ch.omen_icon_names
            .iter()
            .map(String::as_str)
            .take(3)
            .collect()
    } else if let Some(ref o) = ch.omen_icon_name {
        vec![o.as_str()]
    } else {
        Vec::new()
    };
    // Avoid duplicating `"NO OMEN NEEDED"` when already shown in the pedestal badge pill.
    if resolve_hud_no_omen_pill(ch, &omen_names).is_some() {
        return (None, "#c9bea9");
    }
    // Catalysing Exalt without a Sinistral/Dextral side omen when one side is already full:
    // pedestal badge already displays `+ CATALYSING · 20× <CAT>`, so surface `"NO SIDE OMEN NEEDED"`!
    let non_catalyst_omens: Vec<&str> = omen_names
        .iter()
        .copied()
        .filter(|n| !n.trim().to_ascii_lowercase().ends_with(" catalyst"))
        .collect();
    if !ch.is_stop
        && ch.lock_reason.is_none()
        && non_catalyst_omens.len() == 1
        && non_catalyst_omens[0]
            .trim()
            .eq_ignore_ascii_case("omen of catalysing exaltation")
        && ((ch.p_filled >= ch.p_max && ch.s_filled < ch.s_max)
            || (ch.s_filled >= ch.s_max && ch.p_filled < ch.p_max))
    {
        return (Some("NO SIDE OMEN NEEDED".to_string()), "#8ee6c2");
    }
    if let Some(ref sub) = ch.move_subline
        && !sub.trim().is_empty()
    {
        (Some(sub.clone()), "#f0c76e")
    } else if is_normal {
        (
            Some("NORMAL BASE · TRANSMUTE / ALCH".to_string()),
            "#8fd0e6",
        )
    } else if is_magic && !has_mod_map {
        (Some("MAGIC · AUG / REGAL / G.ESS".to_string()), "#88b8ff")
    } else {
        (None, "#c9bea9")
    }
}

/// Resolve a crisp `"NO OMEN NEEDED"` pedestal badge callout when the recommended move has
/// zero active omens and explicitly marks `[NO Omen]` / `"NO OMEN NEEDED"` (e.g. `3/3` side full).
pub fn resolve_hud_no_omen_pill(ch: &HudCraftCard, omen_names: &[&str]) -> Option<&'static str> {
    if ch.is_stop || ch.lock_reason.is_some() || !omen_names.is_empty() {
        return None;
    }
    let sub_upper = ch
        .move_subline
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_default();
    if sub_upper.contains("NO OMEN") || sub_upper.contains("NO SIDE OMEN") {
        Some("NO OMEN NEEDED")
    } else {
        None
    }
}

/// Resolve the primary currency socket frame color on the Direct2D HUD card.
/// Uses muted amber (`#d49b42`) — never emerald green — when below `min_craft_net_div`.
pub fn resolve_hud_craft_socket_border(ch: &HudCraftCard) -> &'static str {
    if ch.lock_reason.is_some() {
        "#d94b4b"
    } else if ch
        .min_net_note
        .as_deref()
        .is_some_and(|n| !n.trim().is_empty())
    {
        "#d49b42"
    } else if ch.is_stop {
        if ch.vendor_for_gold {
            "#f0b94a"
        } else {
            "#68d89b"
        }
    } else {
        "#c8a156"
    }
}

/// Returns `true` only when the HUD valuation is backed by live Trade2 comparables
/// (`Live Trade2` / `Live Unique`) with at least 1 matched comparable and fresh age metadata
/// (when age is tracked).
pub fn is_hud_market_live_fresh(ch: &HudCraftCard) -> bool {
    matches!(ch.valuation_source.as_str(), "Live Trade2" | "Live Unique")
        && ch.live_comps_count > 0
        && ch
            .surface_age_secs
            .is_none_or(|age| age <= HUD_SURFACE_STALE_SECS)
}

/// Format an honest, compact market confidence badge `(label, hex_color)` for the HUD header.
/// NEVER says `5c` for comparables (avoids confusion with 5 Chaos) and NEVER renders green on
/// stale (`>6h`) or estimate-only (`ML Prior` / `Vendor` / 0 live comps) valuations.
pub fn format_hud_market_badge(ch: &HudCraftCard) -> (String, &'static str) {
    if ch.valuation_source == "Fetching Live…" {
        return ("Fetching…".to_string(), "#88b8ff");
    }
    if ch.valuation_source == "Live Comps Failed" {
        return ("Live failed".to_string(), "#ff7b7b");
    }
    if ch.valuation_source.starts_with("Local") {
        return (ch.valuation_source.clone(), "#7dd3fc");
    }
    if matches!(ch.valuation_source.as_str(), "Live Trade2" | "Live Unique") {
        if let Some(age) = ch.surface_age_secs
            && age > HUD_SURFACE_STALE_SECS
        {
            let hrs = (age as f64 / 3600.0).round().max(6.0) as u64;
            return (format!("{hrs}h old"), "#ff7b7b");
        }
        if ch.live_comps_count == 0 {
            return ("Est. only".to_string(), "#f0b94a");
        }
        return (format!("{} live", ch.live_comps_count), "#34d399");
    }
    ("Est. only".to_string(), "#f0b94a")
}

/// Format the promoted top Hideout Snipe banner `(text, bg_hex, bdr_hex, txt_hex)`.
/// Color-honest: only renders green for `BUY` when `is_hud_market_live_fresh(ch)` is `true`;
/// stale or estimate-only cards render in neutral amber/slate so estimates never pose as
/// guaranteed snipes.
pub fn format_hud_snipe_banner(
    ch: &HudCraftCard,
) -> Option<(String, &'static str, &'static str, &'static str)> {
    let raw = ch.snipe_badge.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    // High-visibility crimson disagreement alert banner (`Ctrl+C` vs `poe2price`)
    if raw.starts_with('⚠') || raw.starts_with("DISAGREE") {
        return Some((raw.to_string(), "#3d0c12", "#f25555", "#ffd6d6"));
    }
    let is_live_fresh = is_hud_market_live_fresh(ch);
    let tier = ch.snipe_tier.unwrap_or_else(|| {
        if raw.starts_with("BUY") {
            1
        } else if raw.starts_with("PASS") {
            -1
        } else {
            0
        }
    });
    let verdict = match tier {
        1 => "BUY",
        0 => "EVEN",
        _ => "PASS",
    };
    let ask_lbl: Option<String> = raw
        .split_once("(Ask ")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ch.listed_ask_div
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| {
                    if v >= 10.0 || (v - v.round()).abs() < 0.05 {
                        format!("{:.0}d", v)
                    } else {
                        format!("{:.1}d", v)
                    }
                })
        });
    let worth = if !ch.ev_str.trim().is_empty() {
        ch.ev_str.trim()
    } else {
        ch.list_price.trim()
    };
    let text = if let Some(ask) = ask_lbl
        && !worth.is_empty()
    {
        if is_live_fresh {
            format!("{verdict} · asks {ask}, worth {worth}")
        } else {
            format!("{verdict} · asks {ask}, est. {worth}")
        }
    } else {
        raw.to_string()
    };
    let (bg, bdr, txt) = match (tier, is_live_fresh) {
        (1, true) => ("#0c3322", "#3ee89b", "#9effd2"),
        (1, false) => ("#242118", "#c8a454", "#f0d694"),
        (0, true) => ("#33270d", "#e0a938", "#ffe08a"),
        (0, false) => ("#1e1d22", "#8a8070", "#cfc5b2"),
        (_, true) => ("#2b1316", "#b84b55", "#f29ca4"),
        (_, false) => ("#1e1a1e", "#8f6b70", "#d4b2b6"),
    };
    Some((text, bg, bdr, txt))
}

/// Format the single merged split stat strip `(ev_cell, sell_cell)` for active crafting moves.
pub fn format_hud_split_strip(ch: &HudCraftCard) -> (String, String) {
    let has_cost = !ch.cost_str.is_empty() && ch.cost_str != "0c" && ch.cost_str != "0.0c";
    let ev_cell = if has_cost {
        format!("EV {} (-{})", ch.ev_str, ch.cost_str)
    } else {
        format!("EV {}", ch.ev_str)
    };
    let sell_cell = format!("Sell {}", ch.list_price);
    (ev_cell, sell_cell)
}

/// Format a subtle fast-sale caption (`Fast 24d`) on `Sell As-Is` cards ONLY when live comps
/// supply a distinct lower floor price than `list_price` (never repeats `list_price`).
pub fn format_hud_fast_sale_caption(ch: &HudCraftCard) -> Option<String> {
    if !ch.is_stop || ch.vendor_for_gold {
        return None;
    }
    let min_d = ch.live_comps_min_d?;
    if !min_d.is_finite() || min_d < 0.5 {
        return None;
    }
    let list_num_d = ch
        .list_price
        .trim()
        .strip_suffix('d')
        .and_then(|s| s.parse::<f64>().ok());
    if let Some(ld) = list_num_d
        && min_d >= ld - 0.05
    {
        return None;
    }
    let fast_str = if min_d >= 10.0 || (min_d - min_d.round()).abs() < 0.05 {
        format!("{:.0}d", min_d)
    } else {
        format!("{:.1}d", min_d)
    };
    if fast_str == ch.list_price.trim() {
        return None;
    }
    Some(format!("Fast {fast_str}"))
}

/// Parsed HIT/MISS odds sub-band with resilient delimiter parsing & `< 35%` high-variance check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudHitMissParts {
    pub left: String,
    pub right: Option<String>,
    pub hit_pct: Option<u8>,
}

impl HudHitMissParts {
    pub fn is_high_variance(&self) -> bool {
        self.hit_pct.is_some_and(|p| p < 35)
    }
}

/// Collapse embedded newlines/control whitespace in single-line HUD mod labels so odd
/// clipboard strings never misalign or clip mid-line in Direct2D.
pub fn sanitize_hud_single_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else if !ch.is_control() {
            prev_space = ch == ' ';
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// Parse a `hit_miss_line` cleanly regardless of whether it uses `·`, `|`, or no delimiter,
/// extracting the leading hit percentage (`0..=100`) for `< 35%` amber high-variance tinting.
pub fn parse_hud_hit_miss_parts(raw: &str) -> Option<HudHitMissParts> {
    let cleaned = sanitize_hud_single_line(raw);
    if cleaned.is_empty() {
        return None;
    }
    let (left_raw, right_opt) = if let Some((l, r)) = cleaned.split_once('·') {
        (l.trim(), Some(r.trim()))
    } else if let Some((l, r)) = cleaned.split_once('|') {
        (l.trim(), Some(r.trim()))
    } else {
        (cleaned.as_str(), None)
    };
    if left_raw.is_empty() {
        return None;
    }
    let hit_pct = left_raw.split('%').next().and_then(|prefix| {
        let num_str: String = prefix
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let trimmed = num_str.trim_matches('.');
        if trimmed.is_empty() {
            None
        } else {
            trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.round().clamp(0.0, 100.0) as u8)
        }
    });
    Some(HudHitMissParts {
        left: left_raw.to_string(),
        right: right_opt.filter(|r| !r.is_empty()).map(str::to_string),
        hit_pct,
    })
}

/// Suppress the `HIT / MISS` strip on `Sell As-Is`, locked, or deterministic moves.
pub fn should_show_hud_hit_miss(ch: &HudCraftCard) -> bool {
    if ch.is_stop || ch.lock_reason.is_some() {
        return false;
    }
    let Some(raw) = ch.hit_miss_line.as_deref() else {
        return false;
    };
    let t = raw.trim();
    if t.is_empty() || (!t.contains('·') && !t.contains('|')) {
        return false;
    }
    if t.starts_with("100%") || t.contains("0% MISS") || t.contains("0% FLOOR") {
        return false;
    }
    true
}

/// Format a crisp, unmistakable Omen short-name badge for 1, 2, or 3 omens
/// (e.g. `["Omen of Sinistral Necromancy"]` -> `Some("+ SINISTRAL NECRO")`).
pub fn format_hud_omen_short_badge(omen_names: &[&str]) -> Option<String> {
    if omen_names.is_empty() {
        return None;
    }
    let has_catalysing = omen_names.iter().any(|n| {
        n.trim()
            .eq_ignore_ascii_case("omen of catalysing exaltation")
    });
    let shorten = |raw: &str| -> String {
        let low = raw.trim().to_ascii_lowercase();
        match low.as_str() {
            "omen of sinistral necromancy" => "SINISTRAL NECRO".to_string(),
            "omen of dextral necromancy" => "DEXTRAL NECRO".to_string(),
            "omen of sinistral crystallisation" => "SINISTRAL CRYST".to_string(),
            "omen of dextral crystallisation" => "DEXTRAL CRYST".to_string(),
            "omen of sinistral exaltation" => "SINISTRAL EXALT".to_string(),
            "omen of dextral exaltation" => "DEXTRAL EXALT".to_string(),
            "omen of greater exaltation" => "GREATER EXALT".to_string(),
            "omen of catalysing exaltation" => "CATALYSING".to_string(),
            "omen of sinistral erasure" => "SINISTRAL ERASURE".to_string(),
            "omen of dextral erasure" => "DEXTRAL ERASURE".to_string(),
            "omen of sinistral annulment" => "SINISTRAL ANNUL".to_string(),
            "omen of dextral annulment" => "DEXTRAL ANNUL".to_string(),
            "omen of abyssal echoes" => "ABYSSAL ECHOES".to_string(),
            "omen of whittling" => "WHITTLING".to_string(),
            "omen of light" => "OMEN OF LIGHT".to_string(),
            "omen of the sovereign" => "ULAMAN".to_string(),
            "omen of the liege" => "AMANAMU".to_string(),
            "omen of the blackblooded" => "KURGAL".to_string(),
            _ => raw
                .trim()
                .replace("Omen of the ", "")
                .replace("Omen of ", "")
                .to_ascii_uppercase(),
        }
    };
    let parts: Vec<String> = omen_names
        .iter()
        .take(3)
        .filter(|n| !(has_catalysing && n.trim().to_ascii_lowercase().ends_with(" catalyst")))
        .map(|n| shorten(n))
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else if parts.len() == 1 {
        Some(format!("+ {}", parts[0]))
    } else {
        Some(format!("+ {}", parts.join(" + ")))
    }
}

/// Card-aware Omen short badge: enriches `Omen of Catalysing Exaltation` with the exact
/// Catalyst short name from `omen_names`, `ch.move_subline`, or `ch.move_name`
/// (e.g. `+ CATALYSING · 20× FLESH`).
pub fn format_hud_omen_short_badge_for_card(
    ch: &HudCraftCard,
    omen_names: &[&str],
) -> Option<String> {
    let base = format_hud_omen_short_badge(omen_names)?;
    let has_catalysing = omen_names.iter().any(|n| {
        n.trim()
            .eq_ignore_ascii_case("omen of catalysing exaltation")
    });
    if !has_catalysing {
        return Some(base);
    }
    let cat_from_icons = omen_names.iter().find_map(|n| {
        let t = n.trim();
        t.strip_suffix(" Catalyst")
            .or_else(|| t.strip_suffix(" catalyst"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });
    let cat_short = cat_from_icons.or_else(|| extract_hud_catalyst_short_name(ch))?;
    Some(base.replace(
        "CATALYSING",
        &format!("CATALYSING · 20× {}", cat_short.to_ascii_uppercase()),
    ))
}

fn extract_hud_catalyst_short_name(ch: &HudCraftCard) -> Option<String> {
    if let Some(sub) = ch.move_subline.as_deref() {
        for marker in ["20× ", "20x ", "20X "] {
            if let Some((_, rest)) = sub.split_once(marker) {
                let head = rest.split("->").next().unwrap_or(rest).trim();
                let short = head
                    .strip_suffix(" Catalyst")
                    .or_else(|| head.strip_suffix(" catalyst"))
                    .unwrap_or(head)
                    .trim();
                if !short.is_empty() {
                    return Some(short.to_string());
                }
            }
        }
    }
    let mv = ch.move_name.trim();
    let low = mv.to_ascii_lowercase();
    if let Some(pos) = low.find(" cat.") {
        let prefix = mv[..pos].trim();
        let last_seg = prefix.rsplit('+').next().unwrap_or(prefix).trim();
        if !last_seg.is_empty() {
            return Some(last_seg.to_string());
        }
    }
    if let Some(pos) = low.find(" catalysing") {
        let prefix = mv[..pos].trim().trim_end_matches('+').trim();
        let last_seg = prefix.rsplit('+').next().unwrap_or(prefix).trim();
        let short = last_seg
            .strip_suffix(" Cat.")
            .or_else(|| last_seg.strip_suffix(" cat."))
            .unwrap_or(last_seg)
            .trim();
        if !short.is_empty() {
            return Some(short.to_string());
        }
    }
    if let Some((_, after)) = mv.split_once('(')
        && let Some((inside, _)) = after.split_once(')')
    {
        let short = inside
            .trim()
            .strip_suffix(" Catalyst")
            .or_else(|| inside.trim().strip_suffix(" catalyst"))
            .unwrap_or(inside.trim())
            .trim();
        if !short.is_empty() {
            return Some(short.to_string());
        }
    }
    None
}

/// Split long 2-Omen or Catalysing pedestal badges cleanly across at most 2 compact lines
/// so the second Omen or Catalyst name (`20× NEURAL`, `SINISTRAL ERASURE`, etc.) is never truncated.
pub fn split_hud_omen_badge_lines(
    badge: &str,
    max_chars_per_line: usize,
) -> (String, Option<String>) {
    let trimmed = sanitize_hud_single_line(badge);
    if trimmed.chars().count() <= max_chars_per_line {
        return (trimmed, None);
    }
    // Prefer splitting a 2-omen badge on the second `" + "` (keeping the leading `"+ "`).
    if let Some(rest) = trimmed.strip_prefix("+ ")
        && let Some((first, second)) = rest.split_once(" + ")
    {
        return (
            format!("+ {}", first.trim()),
            Some(format!("+ {}", second.trim())),
        );
    }
    // Otherwise split a long single Catalysing badge on `" · "` (`+ CATALYSING` / `20× CHAYULA'S`).
    if let Some((first, second)) = trimmed.split_once(" · ") {
        return (first.trim().to_string(), Some(second.trim().to_string()));
    }
    split_unveil_mod_two_lines(&trimmed, max_chars_per_line)
}

/// Split a long single-line unveiled mod string cleanly at a word boundary into at most
/// 2 lines so verbose mods like `"40% increased Energy Shield from Equipped Body Armour"`
/// render fully inside the 2-line Direct2D unveil row without clipping mid-word.
pub fn split_unveil_mod_two_lines(text: &str, max_first_line: usize) -> (String, Option<String>) {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_first_line {
        return (trimmed.to_string(), None);
    }
    let mut split_byte = None;
    let mut char_count = 0usize;
    for (byte_idx, ch) in trimmed.char_indices() {
        if ch.is_whitespace() && char_count <= max_first_line && char_count >= 12 {
            split_byte = Some(byte_idx);
        }
        char_count += 1;
        if char_count > max_first_line && split_byte.is_some() {
            break;
        }
    }
    if let Some(idx) = split_byte {
        let l1 = trimmed[..idx].trim_end().to_string();
        let l2 = trimmed[idx..].trim_start().to_string();
        if !l1.is_empty() && !l2.is_empty() {
            return (l1, Some(l2));
        }
    }
    (trimmed.to_string(), None)
}
