use super::canvas::HudRect;
use super::craft_geometry::*;
use super::craft_text::*;
use super::expedition_card::compute_expedition_row_layout;
use super::unveil_card::*;
use poe2_core::models::PixelBox;

mod scene_snapshots;
pub mod scenes;

fn compute_hud_pedestal_layout(
    col_left: f32,
    col_w: f32,
    top_y: f32,
    omen_count: usize,
    has_omen_badge: bool,
    s: f32,
) -> HudPedestalLayout {
    compute_hud_pedestal_layout_with_badge_lines(
        col_left,
        col_w,
        top_y,
        omen_count,
        if has_omen_badge && omen_count > 0 {
            1
        } else {
            0
        },
        s,
    )
}

#[test]
fn format_hud_market_badge_never_green_on_stale_or_ml_only() {
    let base: poe2_core::models::HudCraftCard = serde_json::from_value(serde_json::json!({
        "item_name": "Test",
        "base_type": "Sekhema Sandals",
        "slot_key": "Boots (INT)",
        "p_filled": 3, "p_max": 3, "s_filled": 2, "s_max": 3,
        "comp_confidence": "HIGH", "local_k_comps": 20,
        "move_name": "Exalt", "net_str": "+2d", "net_is_div": true, "net_positive": true,
        "ev_str": "12d", "ev_is_div": true, "cost_str": "1c", "cost_is_div": false,
        "list_price": "10d", "list_is_div": true, "is_stop": false, "vendor_for_gold": false
    }))
    .unwrap();

    // Fresh Live Trade2 with matches -> GREEN and says `5 live`, NEVER `5c`
    let mut fresh = base.clone();
    fresh.valuation_source = "Live Trade2".into();
    fresh.surface_age_secs = None;
    fresh.live_comps_count = 5;
    fresh.live_comps_min_d = Some(8.0);
    fresh.live_comps_max_d = Some(15.0);
    let (lbl, col) = format_hud_market_badge(&fresh);
    assert_eq!(lbl, "5 live");
    assert!(
        !lbl.contains("5c"),
        "must never confuse comps with chaos: {lbl}"
    );
    assert_eq!(col, "#34d399");
    assert!(is_hud_market_live_fresh(&fresh));

    // Live Trade2 with 0 matches -> AMBER `Est. only`
    let mut extrap = fresh.clone();
    extrap.live_comps_count = 0;
    let (lbl, col) = format_hud_market_badge(&extrap);
    assert_eq!(lbl, "Est. only");
    assert_eq!(col, "#f0b94a");
    assert!(!is_hud_market_live_fresh(&extrap));

    // Stale Live Trade2 (>6h) -> RED/AMBER `7h old` (never green, never `5c`)
    let mut stale = fresh.clone();
    stale.surface_age_secs = Some(25_200);
    let (lbl, col) = format_hud_market_badge(&stale);
    assert_eq!(lbl, "7h old");
    assert!(!lbl.contains("5c"));
    assert_ne!(col, "#34d399");
    assert!(!is_hud_market_live_fresh(&stale));

    // ML Prior only -> AMBER `Est. only` (never green)
    let mut ml_only = base;
    ml_only.valuation_source = "ML Prior".into();
    let (lbl, col) = format_hud_market_badge(&ml_only);
    assert_eq!(lbl, "Est. only");
    assert_ne!(col, "#34d399");
    assert!(!is_hud_market_live_fresh(&ml_only));
}

#[test]
fn snipe_banner_color_honesty_and_strip_helpers() {
    let mut card: poe2_core::models::HudCraftCard = serde_json::from_value(serde_json::json!({
        "item_name": "Woe Stride",
        "base_type": "Sekhema Sandals",
        "slot_key": "Boots (INT)",
        "p_filled": 3, "p_max": 3, "s_filled": 2, "s_max": 3,
        "comp_confidence": "HIGH", "local_k_comps": 12,
        "move_name": "Exalt", "net_str": "+15.7d", "net_is_div": true, "net_positive": true,
        "ev_str": "24.7d", "ev_is_div": true, "cost_str": "18c", "cost_is_div": false,
        "list_price": "9.0d", "list_is_div": true, "is_stop": false, "vendor_for_gold": false,
        "valuation_source": "Live Trade2", "surface_age_secs": 300, "live_comps_count": 6,
        "snipe_badge": "BUY +19.7d (Ask 5d)", "snipe_tier": 1,
        "hit_miss_line": "52% HIT -> 40d · 48% MISS -> 10d"
    }))
    .unwrap();

    // Live fresh BUY -> green banner with readable asks/worth copy
    let (txt, bg, bdr, _) = format_hud_snipe_banner(&card).expect("live buy banner");
    assert_eq!(txt, "BUY · asks 5d, worth 24.7d");
    assert_eq!(bg, "#0c3322");
    assert_eq!(bdr, "#3ee89b");

    // Stale or ML Prior BUY -> NEVER green, honestly labeled `est.`
    let mut est_card = card.clone();
    est_card.valuation_source = "ML Prior".into();
    let (txt, bg, bdr, _) = format_hud_snipe_banner(&est_card).expect("est buy banner");
    assert_eq!(txt, "BUY · asks 5d, est. 24.7d");
    assert_ne!(bg, "#0c3322");
    assert_ne!(bdr, "#3ee89b");

    // Split stat strip merges EV (-cost) and Sell price
    let (ev_cell, sell_cell) = format_hud_split_strip(&card);
    assert_eq!(ev_cell, "EV 24.7d (-18c)");
    assert_eq!(sell_cell, "Sell 9.0d");

    // Probabilistic gamble shows HIT/MISS; deterministic / Sell As-Is suppresses it
    assert!(should_show_hud_hit_miss(&card));
    card.hit_miss_line = Some("100% HIT -> 24d · 0% MISS -> 24d".into());
    assert!(!should_show_hud_hit_miss(&card));
    card.hit_miss_line = Some("52% HIT -> 40d · 48% MISS -> 10d".into());
    card.is_stop = true;
    card.list_price = "28d".into();
    card.live_comps_min_d = Some(24.0);
    assert!(!should_show_hud_hit_miss(&card));
    assert_eq!(
        format_hud_fast_sale_caption(&card).as_deref(),
        Some("Fast 24d")
    );

    // Never repeats list_price when fast floor equals list_price
    card.live_comps_min_d = Some(28.0);
    assert_eq!(format_hud_fast_sale_caption(&card), None);

    // Below min_craft_net_div: crisp amber subline, non-green socket border
    card.min_net_note = Some("Best craft +0.15d < 1.0d min (2x Incurable Hide)".into());
    card.move_subline = Some("Best craft +0.15d < 1.0d min".into());
    let (sub, col) = resolve_hud_craft_subline(&card, false, false, true);
    assert_eq!(sub.as_deref(), Some("Best craft +0.15d < 1.0d min"));
    assert_eq!(col, "#e6a84c");
    assert_eq!(resolve_hud_craft_socket_border(&card), "#d49b42");
}

#[test]
fn hud_hit_miss_parser_handles_delimiters_high_variance_and_hero_centering() {
    let p_hi =
        parse_hud_hit_miss_parts("24% HIT -> 18d · 76% MISS -> 2.1d").expect("high variance parse");
    assert_eq!(p_hi.hit_pct, Some(24));
    assert!(
        p_hi.is_high_variance(),
        "< 35% must flag high variance amber"
    );
    assert_eq!(p_hi.left, "24% HIT -> 18d");
    assert_eq!(p_hi.right.as_deref(), Some("76% MISS -> 2.1d"));

    let p_safe = parse_hud_hit_miss_parts("67% HIT -> 14.7d | 33% MISS -> 4.2d")
        .expect("pipe delimiter parse");
    assert_eq!(p_safe.hit_pct, Some(67));
    assert!(!p_safe.is_high_variance());
    assert_eq!(p_safe.right.as_deref(), Some("33% MISS -> 4.2d"));

    // Fix 10: decimal percentage ("67.8% HIT") must parse as 68%, NEVER 8%
    let p_dec = parse_hud_hit_miss_parts("67.8% HIT -> 14.7d · 32.2% MISS -> 4.2d")
        .expect("decimal percentage parse");
    assert_eq!(p_dec.hit_pct, Some(68));
    assert!(!p_dec.is_high_variance());

    let p_dec_low = parse_hud_hit_miss_parts("24.4% HIT -> 18d · 75.6% MISS -> 2.1d")
        .expect("low decimal percentage parse");
    assert_eq!(p_dec_low.hit_pct, Some(24));
    assert!(p_dec_low.is_high_variance());

    let p_single =
        parse_hud_hit_miss_parts("Hit 18%\nlong shot").expect("single-line resilient fallback");
    assert_eq!(p_single.hit_pct, Some(18));
    assert!(p_single.is_high_variance());
    assert!(p_single.right.is_none());
    assert!(!p_single.left.contains('\n'));

    // Short and wide hero values both stay strictly inside [col_left + 8, col_left + col_w - 8]
    let (tr_short, orb_short) = compute_centered_hero_x(100.0, 224.0, 2, true, 1.0);
    let (tr_wide, orb_wide) = compute_centered_hero_x(100.0, 224.0, 7, true, 1.0);
    assert!(
        tr_short < tr_wide,
        "wider hero text should shift right edge cleanly"
    );
    assert!(orb_short.unwrap() + 24.0 <= 316.0);
    assert!(orb_wide.unwrap() + 24.0 <= 316.0);
}

#[test]
fn hud_pedestal_layout_enlarges_omens_without_overlap_or_clipping() {
    let rects_overlap = |a: HudRect, b: HudRect| -> bool {
        a.left < b.right - 1e-3
            && a.right > b.left + 1e-3
            && a.top < b.bottom - 1e-3
            && a.bottom > b.top + 1e-3
    };

    let col_left = 100.0f32;
    let left_w = 224.0f32;
    let top_y = 60.0f32;

    // 1. Single Omen + Primary (e.g. Omen of Sinistral Necromancy + Ancient Rib)
    for s in [0.75f32, 1.0, 1.5, 2.0] {
        let lay = compute_hud_pedestal_layout(col_left, left_w * s, top_y, 1, true, s);
        assert_eq!(lay.omen_sockets.len(), 1);
        assert_eq!(lay.omen_icons.len(), 1);
        assert_eq!(lay.plus_rects.len(), 1);
        assert!(
            lay.omen_icons[0].width() >= 34.0 * s - 1e-3,
            "single-omen icon must be >= 34px*s (got {})",
            lay.omen_icons[0].width()
        );
        assert!(
            lay.primary_icon.width() >= 44.0 * s - 1e-3,
            "primary icon must be >= 44px*s (got {})",
            lay.primary_icon.width()
        );
        // Strictly inside left pedestal bounds (no overlap with right mod column)
        assert!(lay.omen_sockets[0].left >= col_left + 8.0 * s - 1e-3);
        assert!(lay.primary_socket.right <= col_left + left_w * s - 8.0 * s + 1e-3);
        // Zero overlap between omen socket, '+', and primary socket
        assert!(!rects_overlap(lay.omen_sockets[0], lay.plus_rects[0]));
        assert!(!rects_overlap(lay.plus_rects[0], lay.primary_socket));
        assert!(!rects_overlap(lay.omen_sockets[0], lay.primary_socket));
        let badge = lay.omen_badge_rect.expect("single-omen badge rect");
        assert!(badge.top >= lay.primary_socket.bottom + 3.0 * s - 1e-3);
        assert!(badge.left >= col_left + 8.0 * s - 1e-3);
        assert!(badge.right <= col_left + left_w * s - 8.0 * s + 1e-3);
        assert!((badge.bottom - top_y - lay.total_height).abs() < 1e-2);
    }

    // 2. Two stacked Omens + Primary (e.g. Whittling + Sinistral Erasure + Chaos Orb)
    let lay2 = compute_hud_pedestal_layout(col_left, left_w, top_y, 2, true, 1.0);
    assert_eq!(lay2.omen_sockets.len(), 2);
    assert_eq!(lay2.omen_icons.len(), 2);
    assert_eq!(lay2.plus_rects.len(), 2);
    for (i, &ic) in lay2.omen_icons.iter().enumerate() {
        assert!(
            ic.width() >= 30.0 - 1e-3 && ic.height() >= 30.0 - 1e-3,
            "stacked omen #{i} icon must be >= 30px at s=1.0 (got {}x{})",
            ic.width(),
            ic.height()
        );
    }
    assert!(lay2.omen_sockets[0].left >= col_left + 8.0 - 1e-3);
    assert!(lay2.primary_socket.right <= col_left + left_w - 8.0 + 1e-3);
    assert!(!rects_overlap(lay2.omen_sockets[0], lay2.omen_sockets[1]));
    assert!(!rects_overlap(lay2.omen_sockets[0], lay2.plus_rects[0]));
    assert!(!rects_overlap(lay2.plus_rects[0], lay2.omen_sockets[1]));
    assert!(!rects_overlap(lay2.omen_sockets[1], lay2.plus_rects[1]));
    assert!(!rects_overlap(lay2.plus_rects[1], lay2.primary_socket));

    // 2b. Three stacked Omens/Catalysts + Primary (e.g. Flesh Catalyst + Catalysing +
    //     Greater Exaltation + Perfect Exalted Orb on Corpse Coil)
    for s in [0.75f32, 1.0, 1.5, 2.0] {
        let lay3 = compute_hud_pedestal_layout(col_left, left_w * s, top_y, 3, true, s);
        assert_eq!(lay3.omen_sockets.len(), 3);
        assert_eq!(lay3.omen_icons.len(), 3);
        assert_eq!(lay3.plus_rects.len(), 3);
        for (i, &ic) in lay3.omen_icons.iter().enumerate() {
            assert!(
                ic.width() >= 30.0 * s - 1e-3 && ic.height() >= 30.0 * s - 1e-3,
                "3-icon stacked socket #{i} must be >= 30px*s (got {}x{})",
                ic.width(),
                ic.height()
            );
        }
        assert!(lay3.omen_sockets[0].left >= col_left + 8.0 * s - 1e-3);
        assert!(lay3.primary_socket.right <= col_left + left_w * s - 8.0 * s + 1e-3);
        for i in 0..3 {
            assert!(!rects_overlap(lay3.omen_sockets[i], lay3.plus_rects[i]));
            if i + 1 < 3 {
                assert!(!rects_overlap(lay3.plus_rects[i], lay3.omen_sockets[i + 1]));
                assert!(!rects_overlap(lay3.omen_sockets[i], lay3.omen_sockets[i + 1]));
            } else {
                assert!(!rects_overlap(lay3.plus_rects[i], lay3.primary_socket));
            }
            assert!(!rects_overlap(lay3.omen_sockets[i], lay3.primary_socket));
        }
    }

    // 3. Omen short-name badge formatting
    assert_eq!(
        format_hud_omen_short_badge(&["Omen of Sinistral Necromancy"]).as_deref(),
        Some("+ SINISTRAL NECRO")
    );
    assert_eq!(
        format_hud_omen_short_badge(&["Omen of Abyssal Echoes"]).as_deref(),
        Some("+ ABYSSAL ECHOES")
    );
    assert_eq!(
        format_hud_omen_short_badge(&["Omen of Whittling", "Omen of Sinistral Erasure",])
            .as_deref(),
        Some("+ WHITTLING + SINISTRAL ERASURE")
    );
    assert_eq!(format_hud_omen_short_badge(&[]), None);

    // 4. Card-aware Catalysing Exalt badge includes exact Catalyst name
    let base_cat: poe2_core::models::HudCraftCard = serde_json::from_str(
        r#"{
        "item_name": "Carrion Band",
        "base_type": "Ruby Ring",
        "slot_key": "Ring",
        "p_filled": 2, "p_max": 3, "s_filled": 3, "s_max": 3,
        "comp_confidence": "HIGH", "local_k_comps": 10,
        "move_name": "Flesh Cat. + Catalysing + Gr. Exalt (P)",
        "move_subline": "Apply 20× Flesh Catalyst -> Omen + Exalt",
        "net_str": "+2d", "net_is_div": true, "net_positive": true,
        "ev_str": "2.1d", "ev_is_div": true, "cost_str": "16c", "cost_is_div": false,
        "list_price": "1c", "list_is_div": false, "is_stop": false, "vendor_for_gold": false
    }"#,
    )
    .expect("parse catalysing card");
    assert_eq!(
        format_hud_omen_short_badge_for_card(&base_cat, &["Omen of Catalysing Exaltation"],)
            .as_deref(),
        Some("+ CATALYSING · 20× FLESH")
    );
    // 3-icon Corpse Coil stack: Flesh Catalyst + Catalysing + Greater Exaltation
    let mut corpse_coil_card = base_cat.clone();
    corpse_coil_card.move_name = "Flesh Cat. + Catalysing + Gr. Exaltation + Perf. Exalt".into();
    corpse_coil_card.move_subline = None;
    let cc_badge = format_hud_omen_short_badge_for_card(
        &corpse_coil_card,
        &[
            "Flesh Catalyst",
            "Omen of Catalysing Exaltation",
            "Omen of Greater Exaltation",
        ],
    );
    assert_eq!(
        cc_badge.as_deref(),
        Some("+ CATALYSING · 20× FLESH + GREATER EXALT")
    );
    let (cc_l1, cc_l2) = split_hud_omen_badge_lines(cc_badge.as_deref().unwrap(), 26);
    assert_eq!(cc_l1, "+ CATALYSING · 20× FLESH");
    assert_eq!(cc_l2.as_deref(), Some("+ GREATER EXALT"));

    let mut cat_card_stacked = base_cat;
    cat_card_stacked.move_name = "Neural Catalysing Exalt".into();
    cat_card_stacked.move_subline = None;
    assert_eq!(
        format_hud_omen_short_badge_for_card(
            &cat_card_stacked,
            &[
                "Omen of Sinistral Exaltation",
                "Omen of Catalysing Exaltation"
            ],
        )
        .as_deref(),
        Some("+ SINISTRAL EXALT + CATALYSING · 20× NEURAL")
    );
}

#[test]
fn split_unveil_mod_two_lines_wraps_long_equipped_body_armour_mod() {
    let (l1, l2) =
        split_unveil_mod_two_lines("40% increased Energy Shield from Equipped Body Armour", 34);
    assert_eq!(l1, "40% increased Energy Shield from");
    assert_eq!(l2.as_deref(), Some("Equipped Body Armour"));

    let (s1, s2) = split_unveil_mod_two_lines("+131 to maximum Life", 34);
    assert_eq!(s1, "+131 to maximum Life");
    assert!(s2.is_none());

    // 3+ explicit lines must NOT silently drop line 3+ (join/ellipsize cleanly into line 2)
    let (m1, m2) = format_unveil_mod_lines(
        "+45 to maximum Energy Shield\n+24% to Chaos Resistance\n+18% to Fire Resistance",
        34,
    );
    assert_eq!(m1, "+45 to maximum Energy Shield");
    let line2 = m2.expect("line 2 present");
    assert!(line2.contains("Chaos Resistance"), "line2={line2}");
    assert!(
        line2.contains("Fire") || line2.ends_with('…'),
        "line 3 must be joined or ellipsized, never silently dropped: {line2}"
    );
    assert!(line2.chars().count() <= 44, "line2 too long: {line2}");
}

#[test]
fn unveil_reroll_row_and_card_height_behaves_correctly() {
    let mk_choice = |idx: usize, is_best: bool, ev: f64| poe2_core::models::HudUnveilChoice {
        box_index: idx,
        rank: if is_best { 1 } else { 2 },
        is_best,
        tier_label: "T1".into(),
        mod_side: "P".into(),
        mod_text: "Adds 26 to 44 Fire damage to Attacks".into(),
        list_price: format!("{ev:.2}d"),
        sell_div: ev,
        mdp_ev_div: ev,
        delta_label: "+0.50d".into(),
        ev_div: ev,
    };
    let well_reroll = poe2_core::models::HudUnveilCard {
        modal_title: "WELL OF SOULS".into(),
        item_name: "Dread Grip".into(),
        base_type: "Sirenscale Gloves".into(),
        slot_key: "Gloves (INT)".into(),
        ilvl: 82,
        reroll_ev_div: 14.2,
        recommend_reroll: true,
        verdict_banner: "REROLL w/ ECHOES (Avg 14.2d) — Best here #1 only 1.8d!".into(),
        choices: vec![
            mk_choice(1, true, 1.8),
            mk_choice(2, false, 0.9),
            mk_choice(3, false, 0.5),
        ],
        elapsed_ms: 12,
        modal_right_x: Some(1300),
        choice_y_centers: vec![500, 610, 720],
    };
    let row = format_unveil_reroll_row(&well_reroll).expect("reroll row shown");
    assert_eq!(row.left_label, "Echoes Reroll (3 new options)");
    assert_eq!(row.right_value, "Avg 14.2d (+12.4d)");
    assert!(row.highlight_amber);
    let concise = format_unveil_verdict_banner_concise(&well_reroll, true);
    assert!(
        concise.len() < well_reroll.verdict_banner.len(),
        "concise banner should tighten verbose text: {concise}"
    );

    // Keep best -> muted reroll row with negative delta
    let mut well_keep = well_reroll.clone();
    well_keep.reroll_ev_div = 0.40;
    well_keep.recommend_reroll = false;
    well_keep.verdict_banner = "PICK #1 · T1 Fire Dmg (1.80d) — Beats Reroll (~0.40d)".into();
    let row_keep = format_unveil_reroll_row(&well_keep).expect("reroll row shown when keep");
    assert_eq!(row_keep.right_value, "Avg 0.40d (-1.40d)");
    assert!(!row_keep.highlight_amber);
    assert_eq!(
        format_unveil_verdict_banner_concise(&well_keep, true),
        "PICK #1 · T1 Fire Dmg (1.80d) · Beats Reroll"
    );

    // Reforging Bench -> NO reroll row & shorter card height
    let mut forgemark = well_reroll.clone();
    forgemark.modal_title = "REFORGING BENCH".into();
    assert!(format_unveil_reroll_row(&forgemark).is_none());
    let rect_well = compute_unveil_card_rect(&well_reroll, 2560.0, 1440.0, 1.0);
    let rect_fm = compute_unveil_card_rect(&forgemark, 2560.0, 1440.0, 1.0);
    assert!(
        rect_well.height() > rect_fm.height() + 30.0,
        "reroll row must increase card height: well={} fm={}",
        rect_well.height(),
        rect_fm.height()
    );
}

#[test]
fn hud_footer_layout_never_overlaps_on_narrow_or_wide_cards() {
    let rects_overlap = |a: HudRect, b: HudRect| -> bool {
        a.left < b.right - 1e-3
            && a.right > b.left + 1e-3
            && a.top < b.bottom - 1e-3
            && a.bottom > b.top + 1e-3
    };
    for s in [0.75f32, 1.0, 1.5] {
        // Wide 2-column card (528*s): side-by-side with explicit gap chips_right <= warn_left
        let wide = compute_hud_footer_layout(100.0, 528.0 * s, 300.0, true, true, s);
        let chips = wide.chips_rect.expect("wide chips");
        let warn = wide.warn_rect.expect("wide warn");
        assert!(!wide.stacked);
        assert!(
            chips.right <= warn.left + 1e-3,
            "wide footer overlap: chips.right={} warn.left={}",
            chips.right,
            warn.left
        );
        assert!(!rects_overlap(chips, warn));

        // Narrow single-column card (260*s): stacked cleanly onto 2 rows, zero overlap!
        let narrow = compute_hud_footer_layout(100.0, 260.0 * s, 300.0, true, true, s);
        let n_chips = narrow.chips_rect.expect("narrow chips");
        let n_warn = narrow.warn_rect.expect("narrow warn");
        assert!(narrow.stacked);
        assert!(
            n_chips.bottom <= n_warn.top + 1e-3,
            "narrow footer overlap: chips.bottom={} warn.top={}",
            n_chips.bottom,
            n_warn.top
        );
        assert!(!rects_overlap(n_chips, n_warn));
        assert!(n_chips.left >= 100.0 + 10.0 * s - 1e-3);
        assert!(n_chips.right <= 100.0 + 260.0 * s - 10.0 * s + 1e-3);
        assert!(n_warn.left >= 100.0 + 10.0 * s - 1e-3);
        assert!(n_warn.right <= 100.0 + 260.0 * s - 10.0 * s + 1e-3);
    }
}

#[test]
fn hud_no_omen_pill_and_multiline_badges_and_long_action_height() {
    // 1. 0-omen [NO Omen] move renders NO OMEN NEEDED pill in pedestal slot and suppresses duplicate subline
    let no_omen_card: poe2_core::models::HudCraftCard = serde_json::from_value(serde_json::json!({
        "item_name": "Horror Boots",
        "base_type": "Sekhema Sandals",
        "slot_key": "Boots (INT)",
        "p_filled": 3, "p_max": 3, "s_filled": 3, "s_max": 3,
        "comp_confidence": "HIGH", "local_k_comps": 10,
        "move_name": "Essence of Horror",
        "move_subline": "NO OMEN NEEDED",
        "net_str": "+8.0d", "net_is_div": true, "net_positive": true,
        "ev_str": "18.0d", "ev_is_div": true, "cost_str": "0.4d", "cost_is_div": true,
        "list_price": "10d", "list_is_div": true, "is_stop": false, "vendor_for_gold": false
    }))
    .unwrap();
    assert_eq!(
        resolve_hud_no_omen_pill(&no_omen_card, &[]),
        Some("NO OMEN NEEDED")
    );
    let (sub, _) = resolve_hud_craft_subline(&no_omen_card, false, false, true);
    assert_eq!(
        sub, None,
        "must not duplicate NO OMEN NEEDED in subline when in pedestal pill"
    );
    let ped = compute_hud_pedestal_layout_with_badge_lines(100.0, 224.0, 60.0, 0, 1, 1.0);
    assert!(
        ped.omen_badge_rect.is_some(),
        "0-omen pedestal must allocate badge rect for NO OMEN NEEDED"
    );

    // 2. Catalysing Exalt on 2P/3S with NO side omen surfaces NO SIDE OMEN NEEDED in subline
    let mut cat_card = no_omen_card.clone();
    cat_card.p_filled = 2;
    cat_card.s_filled = 3;
    cat_card.omen_icon_names = vec!["Omen of Catalysing Exaltation".into()];
    cat_card.move_name = "Flesh Catalysing Exalt".into();
    cat_card.move_subline = Some("Apply 20× Flesh Catalyst -> Omen + Exalt".into());
    let (cat_sub, _) = resolve_hud_craft_subline(&cat_card, false, false, true);
    assert_eq!(cat_sub.as_deref(), Some("NO SIDE OMEN NEEDED"));

    // 3. Long 2-omen Catalysing badge splits cleanly across 2 lines without truncating Catalyst name
    let (b1, b2) = split_hud_omen_badge_lines("+ SINISTRAL EXALT + CATALYSING · 20× NEURAL", 26);
    assert_eq!(b1, "+ SINISTRAL EXALT");
    assert_eq!(b2.as_deref(), Some("+ CATALYSING · 20× NEURAL"));
    let ped2 = compute_hud_pedestal_layout_with_badge_lines(100.0, 224.0, 60.0, 2, 2, 1.0);
    assert!(ped2.omen_badge_rect.unwrap().height() >= 28.0);

    // 4. Long uppercase action name gets >= 36px height budget so 2-3 lines never clip
    let (short_h, short_sm) = compute_hud_action_height("EXALT", 224.0, 1.0);
    assert!(!short_sm && short_h >= 20.0);
    let (long_h, long_sm) =
        compute_hud_action_height("CHAYULA'S CATALYSING PERF EXALT", 224.0, 1.0);
    assert!(long_sm);
    assert!(
        long_h >= 36.0,
        "long action height must accommodate wrapped lines: {long_h}"
    );
}

#[test]
fn expedition_row_layout_places_badges_and_clamps_to_viewport_edges() {
    let normal_row = poe2_core::models::ExpeditionRewardRow {
        raw_text: "25 Chaos Orb".into(),
        matched_name: "Chaos Orb".into(),
        quantity: Some(25),
        unit_price_div: 0.05,
        total_price_div: 1.25,
        price_label: "1.2d".into(),
        is_each: false,
        is_best: false,
        anchor_box: PixelBox::new(410, 240, 220, 26),
    };
    let lay = compute_expedition_row_layout(&normal_row, 2560.0, 1440.0, 1.0);
    assert!(lay.row_highlight_rect.is_none());
    assert!(lay.best_badge_rect.is_none());
    // Placed at anchor_box.x + anchor_box.width + 12 = 642, vertically centered at y = 253
    assert!((lay.price_pill_rect.left - 642.0).abs() < 1e-3);
    let cy = (lay.price_pill_rect.top + lay.price_pill_rect.bottom) * 0.5;
    assert!((cy - 253.0).abs() < 1e-3);

    // Best row gets highlight border + non-overlapping "★ BEST" badge
    let best_row = poe2_core::models::ExpeditionRewardRow {
        raw_text: "3x Divine Orb".into(),
        matched_name: "Divine Orb".into(),
        quantity: Some(3),
        unit_price_div: 1.0,
        total_price_div: 3.0,
        price_label: "3.0d".into(),
        is_each: false,
        is_best: true,
        anchor_box: PixelBox::new(410, 290, 220, 26),
    };
    let blay = compute_expedition_row_layout(&best_row, 2560.0, 1440.0, 1.0);
    let hl = blay.row_highlight_rect.expect("best highlight border");
    let best_badge = blay.best_badge_rect.expect("best badge rect");
    assert!(hl.left < 410.0 && hl.right > 630.0);
    assert!(blay.price_pill_rect.right < best_badge.left);

    // Near right & bottom viewport edges -> strictly clamped inside [6, viewport - 6] with zero overlap
    let edge_row = poe2_core::models::ExpeditionRewardRow {
        raw_text: "?x Divine Orb".into(),
        matched_name: "Divine Orb".into(),
        quantity: None,
        unit_price_div: 1.0,
        total_price_div: 1.0,
        price_label: "1.0d each".into(),
        is_each: true,
        is_best: true,
        anchor_box: PixelBox::new(1780, 1068, 130, 24),
    };
    let elay = compute_expedition_row_layout(&edge_row, 1920.0, 1080.0, 1.0);
    let e_best = elay.best_badge_rect.expect("edge best badge");
    let e_hl = elay.row_highlight_rect.expect("edge highlight");
    assert!(elay.price_pill_rect.left >= 6.0 && e_best.right <= 1914.0);
    assert!(elay.price_pill_rect.top >= 6.0 && elay.price_pill_rect.bottom <= 1074.0);
    assert!(e_best.top >= 6.0 && e_best.bottom <= 1074.0);
    assert!(elay.price_pill_rect.right < e_best.left);
    assert!(e_hl.right <= 1914.0 && e_hl.bottom <= 1074.0);
}
