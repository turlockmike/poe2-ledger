//! Built-in HUD color themes, color swatches, PoE2 jewel palette, simulator fixtures,
//! thousands-comma formatters, and pure-Rust threshold editing helpers shared by the
//! native GPUI Companion UI and unit tests.

use crate::web::ThemeUpdatePayload;
use chrono::{DateTime, Utc};
use poe2_core::state::{HudTheme, HudTier, MAX_HUD_TIERS};

#[derive(Debug, Clone)]
pub struct ThemePreset {
    #[allow(dead_code)]
    pub id: &'static str,
    pub name: &'static str,
    pub floor_div: f64,
    pub unit_hint_min_div: f64,
    pub tiers: Vec<HudTier>,
}

/// Restrained dark-fantasy jewel palette for the Donut chart and Stash dots (matches ui/index.html).
pub const DONUT_PALETTE: &[u32] = &[
    0x9c8865, 0x9d5b49, 0x5d8567, 0x527a96, 0xb59867, 0x7b6796, 0x94734d, 0x4f8580, 0x8f606f,
    0x6d7f57,
];

#[derive(Debug, Clone, Copy)]
pub struct SimSlotFixture {
    pub name: &'static str,
    pub qty: u32,
    pub unit_div: f64,
}

/// 6-slot interactive PoE2 stash simulator items (spans 0.04d -> 244d, demonstrating floor,
/// unit hints, and multi-tier color/size scaling).
pub const SIM_ITEMS: &[SimSlotFixture] = &[
    SimSlotFixture {
        name: "Regal Orb",
        qty: 2,
        unit_div: 0.02,
    },
    SimSlotFixture {
        name: "Exalted Orb",
        qty: 18,
        unit_div: 0.025,
    },
    SimSlotFixture {
        name: "Omen of Sinistral Annulment",
        qty: 3,
        unit_div: 0.85,
    },
    SimSlotFixture {
        name: "Divine Orb",
        qty: 14,
        unit_div: 1.00,
    },
    SimSlotFixture {
        name: "Omen of Dextral Erasure",
        qty: 5,
        unit_div: 18.10,
    },
    SimSlotFixture {
        name: "Fracturing Orb",
        qty: 30,
        unit_div: 8.14,
    },
];

pub const COLOR_SWATCHES: &[&str] = &[
    "#adb0ba", "#d8dce6", "#8ea1b5", "#fff078", "#ffd45c", "#ffcf33", "#e8c468", "#ff9138",
    "#4df273", "#2bff88", "#63e6be", "#5ef2d6", "#7ad7ff", "#5ec8ff", "#c09eff", "#f472ff",
    "#ff5c5c", "#ff4d88",
];

pub const EXTRA_TIER_COLORS: &[&str] = &[
    "#ff5c8a", "#64d2ff", "#c084fc", "#ff9f43", "#2dd4bf", "#facc15", "#fb7185", "#a3e635",
    "#818cf8", "#f472b6",
];

pub const TIER_LABEL_PRESETS: &[&str] = &[
    "Low", "Mid", "High", "Divine", "Jackpot", "Mega", "Mirror", "Common", "Notable", "Top",
];

fn tier(label: &str, min_div: f64, color: &str, size: f32) -> HudTier {
    HudTier {
        label: label.to_string(),
        min_div,
        color: color.to_string(),
        size,
    }
}

pub fn built_in_presets() -> Vec<ThemePreset> {
    vec![
        ThemePreset {
            id: "default",
            name: "PoE2 Default",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Low", 0.0, "#adb0ba", 10.0),
                tier("Mid", 1.0, "#fff078", 12.0),
                tier("High", 5.0, "#4df273", 13.5),
            ],
        },
        ThemePreset {
            id: "lootfilter",
            name: "Loot Filter",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Common", 0.0, "#9aa1ad", 9.5),
                tier("Notable", 0.5, "#ffd45c", 11.5),
                tier("Divine", 5.0, "#ff8c3a", 13.5),
                tier("Jackpot", 25.0, "#ff4d88", 15.5),
            ],
        },
        ThemePreset {
            id: "mirror",
            name: "Mirror Tier",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Low", 0.0, "#8f96a3", 9.5),
                tier("Mid", 0.5, "#e6d28a", 11.0),
                tier("High", 2.0, "#63e6be", 12.5),
                tier("Mega", 10.0, "#5ec8ff", 14.0),
                tier("Mirror", 50.0, "#f472ff", 16.0),
            ],
        },
        ThemePreset {
            id: "contrast",
            name: "High Contrast",
            floor_div: 0.05,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Low", 0.0, "#d8dce6", 10.5),
                tier("Mid", 1.0, "#ffcf33", 12.5),
                tier("High", 5.0, "#2bff88", 14.5),
            ],
        },
        ThemePreset {
            id: "emerald",
            name: "Emerald & Gold",
            floor_div: 0.0,
            unit_hint_min_div: 0.20,
            tiers: vec![
                tier("Low", 0.0, "#9ba39d", 10.0),
                tier("Mid", 1.0, "#e8c468", 12.0),
                tier("High", 5.0, "#3ee68a", 14.0),
            ],
        },
        ThemePreset {
            id: "ice",
            name: "Clean Ice",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Frost", 0.0, "#8ea1b5", 10.0),
                tier("Glacier", 1.0, "#7ad7ff", 12.0),
                tier("Aurora", 5.0, "#5ef2d6", 13.5),
                tier("Crystal", 25.0, "#d8f8ff", 15.0),
            ],
        },
        ThemePreset {
            id: "vaal",
            name: "Vaal Blood",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Ash", 0.0, "#a39598", 10.0),
                tier("Ember", 1.0, "#f5a962", 12.0),
                tier("Crimson", 5.0, "#ff5c5c", 13.5),
                tier("Vaal", 25.0, "#ff2a85", 15.5),
            ],
        },
        ThemePreset {
            id: "breach",
            name: "Breach Violet",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Dusk", 0.0, "#9e95ad", 10.0),
                tier("Rift", 1.0, "#c09eff", 12.0),
                tier("Breach", 5.0, "#e879f9", 13.5),
                tier("Ethereal", 25.0, "#7ef9ff", 15.5),
            ],
        },
        ThemePreset {
            id: "solar",
            name: "Solar Amber",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Stone", 0.0, "#a69d91", 10.0),
                tier("Honey", 1.0, "#f5c969", 12.0),
                tier("Solar", 5.0, "#ff9138", 13.5),
                tier("Sunburst", 25.0, "#fff3a1", 15.5),
            ],
        },
        ThemePreset {
            id: "colorblind",
            name: "Colorblind Safe",
            floor_div: 0.0,
            unit_hint_min_div: 0.25,
            tiers: vec![
                tier("Base", 0.0, "#b8c0cc", 10.0),
                tier("Mid", 1.0, "#56b4e9", 12.0),
                tier("High", 5.0, "#e69f00", 13.5),
                tier("Top", 25.0, "#f0e442", 15.5),
            ],
        },
    ]
}

pub fn parse_hex_u32(hex: &str) -> u32 {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        u32::from_str_radix(clean, 16).unwrap_or(0xadb0ba)
    } else {
        0xadb0ba
    }
}

pub fn suggest_next_threshold(tiers: &[HudTier]) -> f64 {
    let last_val = tiers.last().map(|t| t.min_div).unwrap_or(0.0);
    if tiers.len() <= 1 || last_val < 1.0 {
        1.0
    } else if last_val < 5.0 {
        5.0
    } else if last_val < 25.0 {
        25.0
    } else if last_val < 100.0 {
        100.0
    } else {
        (last_val * 2.0).round()
    }
}

pub fn pick_unused_color(tiers: &[HudTier]) -> String {
    for &c in EXTRA_TIER_COLORS {
        if !tiers.iter().any(|t| t.color.eq_ignore_ascii_case(c)) {
            return c.to_string();
        }
    }
    EXTRA_TIER_COLORS[tiers.len() % EXTRA_TIER_COLORS.len()].to_string()
}

pub fn add_tier(tiers: &mut Vec<HudTier>) -> bool {
    if tiers.len() >= MAX_HUD_TIERS {
        return false;
    }
    let next_min = suggest_next_threshold(tiers);
    let last_sz = tiers.last().map(|t| t.size).unwrap_or(10.0);
    let next_size = (last_sz + 1.5).clamp(8.0, 20.0);
    let defaults = [
        "Low", "Mid", "High", "Jackpot", "Mirror", "Tier 6", "Tier 7", "Tier 8", "Tier 9",
        "Tier 10",
    ];
    let mut label = defaults
        .get(tiers.len())
        .copied()
        .unwrap_or("Tier")
        .to_string();
    if tiers.iter().any(|t| t.label.eq_ignore_ascii_case(&label)) {
        label = format!("Tier {}", tiers.len() + 1);
    }
    tiers.push(HudTier {
        label,
        min_div: next_min,
        color: pick_unused_color(tiers),
        size: next_size,
    });
    true
}

pub fn remove_tier(tiers: &mut Vec<HudTier>, idx: usize) -> bool {
    if idx == 0 || idx >= tiers.len() {
        return false;
    }
    tiers.remove(idx);
    true
}

/// Adjust `tiers[idx].min_div` by `delta` while preserving strict ascending order with neighbors.
pub fn adjust_tier_threshold(tiers: &mut [HudTier], idx: usize, delta: f64) -> bool {
    if idx == 0 || idx >= tiers.len() {
        return false;
    }
    let lo = tiers[idx - 1].min_div + 0.05;
    let hi = tiers
        .get(idx + 1)
        .map(|n| (n.min_div - 0.05).max(lo))
        .unwrap_or(1_000_000.0);
    let next = ((tiers[idx].min_div + delta) * 100.0).round() / 100.0;
    let clamped = next.clamp(lo, hi);
    if (clamped - tiers[idx].min_div).abs() < 1e-6 {
        return false;
    }
    tiers[idx].min_div = clamped;
    true
}

pub fn cycle_tier_label(tiers: &mut [HudTier], idx: usize) {
    if let Some(t) = tiers.get_mut(idx) {
        let pos = TIER_LABEL_PRESETS
            .iter()
            .position(|&p| p.eq_ignore_ascii_case(&t.label));
        let next = pos.map(|i| (i + 1) % TIER_LABEL_PRESETS.len()).unwrap_or(0);
        t.label = TIER_LABEL_PRESETS[next].to_string();
    }
}

pub fn build_theme_payload(
    tiers: &[HudTier],
    unit_hint_min_div: f64,
    floor_div: f64,
) -> ThemeUpdatePayload {
    let mut theme = HudTheme {
        unit_hint_min_div: unit_hint_min_div.max(0.0),
        tiers: tiers.to_vec(),
        ..Default::default()
    };
    theme.sync_legacy_fields();
    ThemeUpdatePayload {
        theme,
        floor_div: floor_div.max(0.0),
    }
}

/// Format an integer with thousands commas (e.g. `832856` -> `"832,856"`).
pub fn fmt_comma_int(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format Divine amounts with thousands commas for values >= 1000 (`2173.99` -> `"2,174"`, `55.1` -> `"55.1"`, `2.55` -> `"2.55"`).
pub fn fmt_div(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let abs = v.abs();
    if abs >= 100.0 {
        fmt_comma_int(v.round() as i64)
    } else if abs >= 10.0 {
        format!("{:.1}", v)
    } else {
        format!("{:.2}", v)
    }
}

/// Format a signed Divine delta (`+42.5` or `-41.1`).
pub fn fmt_div_signed(v: f64) -> String {
    if !v.is_finite() || v.abs() < 0.005 {
        return "0.00".to_string();
    }
    if v > 0.0 {
        format!("+{}", fmt_div(v))
    } else {
        fmt_div(v)
    }
}

/// Format stack price compactly for the in-game slot simulator (`.04`, `.45`, `2.55`, `14.0`, `244`).
pub fn fmt_compact_num(v: f64) -> String {
    let n = v.max(0.0);
    if n >= 100.0 {
        format!("{}", n.round() as u64)
    } else if n >= 10.0 {
        format!("{:.1}", n)
    } else if n >= 1.0 {
        format!("{:.2}", n)
    } else {
        let s = format!("{:.2}", n);
        s.strip_prefix('0').unwrap_or(&s).to_string()
    }
}

/// Format item quantities with exact commas (`1475` -> `"1,475"`).
pub fn fmt_qty(n: u32) -> String {
    fmt_comma_int(n as i64)
}

/// Format axis tick labels (`0`, `800`, `1.6K`, `2.4K`).
pub fn fmt_axis_div(v: f64) -> String {
    if v.abs() < 0.005 {
        "0".to_string()
    } else if v.abs() >= 1000.0 {
        let k = v / 1000.0;
        if (k - k.round()).abs() < 0.05 {
            format!("{}K", k.round() as i64)
        } else {
            format!("{:.1}K", k)
        }
    } else if v.abs() >= 10.0 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.1}", v)
    }
}

pub fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn fmt_relative_age(ts: Option<DateTime<Utc>>) -> String {
    let Some(t) = ts else {
        return "not yet".to_string();
    };
    let secs = (Utc::now() - t).num_seconds().max(0);
    if secs < 15 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

/// Two-letter monogram fallback when an item icon is missing (`"Divine Orb"` -> `"DO"`).
pub fn item_monogram(name: &str) -> String {
    let mut chars = String::new();
    for word in name.split_whitespace().take(2) {
        if let Some(c) = word.chars().next() {
            chars.push(c.to_ascii_uppercase());
        }
    }
    if chars.is_empty() {
        "?".to_string()
    } else {
        chars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_presets_cover_ten_valid_themes() {
        let presets = built_in_presets();
        assert_eq!(presets.len(), 10);
        for p in &presets {
            assert!(!p.tiers.is_empty());
            assert_eq!(p.tiers[0].min_div, 0.0);
            for w in p.tiers.windows(2) {
                assert!(
                    w[1].min_div > w[0].min_div,
                    "preset {} thresholds must strictly increase",
                    p.id
                );
            }
        }
    }

    #[test]
    fn add_remove_and_adjust_thresholds_enforce_invariants() {
        let mut tiers = built_in_presets()[0].tiers.clone();
        assert_eq!(tiers.len(), 3);

        // Cannot remove base tier 0
        assert!(!remove_tier(&mut tiers, 0));

        // Add up to MAX_HUD_TIERS (10)
        while tiers.len() < MAX_HUD_TIERS {
            assert!(add_tier(&mut tiers));
        }
        assert!(!add_tier(&mut tiers));
        assert_eq!(tiers.len(), MAX_HUD_TIERS);

        // Threshold adjustment stays strictly between neighbors
        assert!(adjust_tier_threshold(&mut tiers, 1, 100.0));
        assert!(tiers[1].min_div < tiers[2].min_div);
        assert!(tiers[1].min_div > tiers[0].min_div);

        // Delete down to 1 single tier
        while tiers.len() > 1 {
            let last = tiers.len() - 1;
            assert!(remove_tier(&mut tiers, last));
        }
        assert_eq!(tiers.len(), 1);
    }

    #[test]
    fn all_ten_presets_pass_backend_theme_validation() {
        for p in built_in_presets() {
            let mut payload = build_theme_payload(&p.tiers, p.unit_hint_min_div, p.floor_div);
            assert!(
                crate::web::validate_and_normalize_theme_payload(&mut payload).is_ok(),
                "preset {} failed theme validation",
                p.id
            );
        }
    }

    #[test]
    fn cargo_manifest_uses_native_gpui_with_zero_webview2_deps() {
        let toml_src = include_str!("../Cargo.toml");
        assert!(toml_src.contains("gpui ="), "expected gpui dependency");
        assert!(!toml_src.contains("wry"), "wry/WebView2 must stay removed");
        assert!(!toml_src.contains("tao"), "tao must stay removed");
    }

    #[test]
    fn thousands_comma_and_axis_formatters_work_cleanly() {
        assert_eq!(fmt_comma_int(0), "0");
        assert_eq!(fmt_comma_int(999), "999");
        assert_eq!(fmt_comma_int(1475), "1,475");
        assert_eq!(fmt_comma_int(832856), "832,856");
        assert_eq!(fmt_comma_int(-12345), "-12,345");
        assert_eq!(fmt_div(2173.99), "2,174");
        assert_eq!(fmt_div(55.14), "55.1");
        assert_eq!(fmt_div(2.55), "2.55");
        assert_eq!(fmt_div_signed(-41.1), "-41.1");
        assert_eq!(fmt_div_signed(12.3), "+12.3");
        assert_eq!(fmt_qty(1475), "1,475");
        assert_eq!(fmt_axis_div(0.0), "0");
        assert_eq!(fmt_axis_div(800.0), "800");
        assert_eq!(fmt_axis_div(1600.0), "1.6K");
        assert_eq!(fmt_axis_div(2000.0), "2K");
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(item_monogram("Divine Orb"), "DO");
    }
}
