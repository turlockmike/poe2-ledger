//! Example overlay frames that between them use every part of every card.

use poe2_core::models::HudScene;
use serde_json::{Value, json};

/// `base` with the fields of `changes` on top.
fn with(base: &Value, changes: Value) -> Value {
    let mut out = base.clone();
    let fields = out.as_object_mut().expect("object");
    fields.extend(changes.as_object().expect("object").clone());
    out
}

fn scene(scale: f64, parts: Value) -> HudScene {
    let empty = json!({
        "screen": {"x": 0, "y": 0, "width": 1920, "height": 1080},
        "scale": scale, "labels": [], "summary_lines": [],
    });
    serde_json::from_value(with(&empty, parts)).expect("scene")
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Value {
    json!({"x": x, "y": y, "width": width, "height": height})
}

fn mod_rows() -> Value {
    let row = |tag: &str, text: &str, changes: Value| {
        let base = json!({"slot_tag": tag, "is_prefix": tag.starts_with('P'), "text": text});
        with(&base, changes)
    };
    json!([
        row(
            "P1",
            "+102 to maximum Energy Shield",
            json!({"tier": "T1", "fractured": true})
        ),
        row(
            "P2",
            "98% increased\nEnergy Shield",
            json!({"tier": "T3", "crafted": true})
        ),
        row(
            "P3",
            "Open prefix",
            json!({"empty": true, "is_target": true, "is_fill": true})
        ),
        row(
            "S1",
            "+41% to Chaos Resistance",
            json!({"tier": "T2", "desecrated": true})
        ),
        row(
            "S2",
            "Unrevealed",
            json!({"is_target": true, "is_unveil": true})
        ),
        row(
            "S3",
            "+12% to Cold Resistance",
            json!({"tier": "T8", "is_random_candidate": true})
        ),
    ])
}

fn craft(changes: Value) -> Value {
    let base = json!({
        "item_name": "Dread Pace", "base_type": "Sekhema Sandals", "slot_key": "Boots (INT)",
        "p_filled": 2, "p_max": 3, "s_filled": 3, "s_max": 3,
        "comp_confidence": "HIGH", "local_k_comps": 20, "rarity": "Rare",
        "currency_icon_name": "Perfect Exalted Orb", "move_name": "Perfect Exalt",
        "net_str": "+15.7d", "net_is_div": true, "net_positive": true,
        "ev_str": "24.7d", "ev_is_div": true, "cost_str": "18c", "cost_is_div": false,
        "list_price": "9d", "list_is_div": true, "is_stop": false, "vendor_for_gold": false,
        "valuation_source": "Live Trade2", "live_comps_count": 5, "surface_age_secs": 60,
        "mod_rows": mod_rows(),
    });
    with(&base, changes)
}

/// A frame with a craft card whose anchor is at `x`, `y`.
fn craft_scene(scale: f64, x: i32, y: i32, changes: Value) -> HudScene {
    let card = upgrade(json!({"anchor_x": x, "anchor_y": y, "craft_hud": craft(changes)}));
    scene(scale, json!({"upgrade_card": card}))
}

fn upgrade(changes: Value) -> Value {
    let base = json!({
        "anchor_x": 700, "anchor_y": 500, "verdict": "upgrade", "slot": "Body Armour",
        "item_title": "Corpse Shell", "build_name": "Main build",
        "dps_pct": 4.2, "ehp_pct": -1.7, "elapsed_ms": 12,
    });
    with(&base, changes)
}

fn labels() -> Value {
    let label = |x: i32, text: &str, tier: &str, changes: Value| {
        let base = json!({
            "bounds": rect(x, 200, 70, 70), "text": text, "tier": tier, "highlight": false,
        });
        with(&base, changes)
    };
    json!([
        label(100, "0.4", "Low", json!({})),
        label(
            170,
            "3.1",
            "High",
            json!({"show_div_icon": true, "unit_hint": "0.3 ea"})
        ),
        label(240, "12", "Divine", json!({"show_div_icon": true})),
        label(310, "CUT 8", "Normal", json!({"highlight": true})),
        label(
            380,
            "5",
            "High",
            json!({
                "highlight": true, "color": "#6be4ff", "font_size": 15.0, "show_div_icon": true,
            })
        ),
        label(
            450,
            "0.1",
            "Low",
            json!({
                "color": "#adb0ba", "font_size": 9.0, "dim": true, "show_div_icon": true,
            })
        ),
        label(
            520,
            "?",
            "Low",
            json!({"color": "not a colour", "font_size": 99.0})
        ),
    ])
}

fn unveil(changes: Value) -> Value {
    let choice = |rank: usize, tier: &str, text: &str, mdp: f64| {
        json!({
            "box_index": if rank == 2 { 0 } else { rank }, "rank": rank, "is_best": rank == 1,
            "tier_label": tier, "mod_text": text, "list_price": "12d", "sell_div": 12.0,
            "mdp_ev_div": mdp, "delta_label": "+3d", "ev_div": 12.0,
        })
    };
    let base = json!({
        "item_name": "Dread Pace", "base_type": "Sekhema Sandals", "slot_key": "Boots (INT)",
        "elapsed_ms": 5,
        "choices": [
            choice(1, "T1", "+58 to Dexterity", 15.0),
            choice(2, "D", "40% increased Energy Shield from Equipped Body Armour", 0.0),
            choice(3, "T7", "+20 to maximum Life\n+10 to maximum Mana", 0.0),
        ],
    });
    with(&base, changes)
}

pub fn all() -> Vec<(&'static str, HudScene)> {
    let two_omens = json!([
        "Omen of Sinistral Crystallisation",
        "Omen of Catalysing Exaltation"
    ]);
    let expedition_row = |y: i32, x: i32, total: f64, best: bool| {
        json!({
            "raw_text": "", "matched_name": "Chaos Orb", "quantity": 25, "unit_price_div": 0.05,
            "total_price_div": total, "price_label": format!("{total}d"), "is_each": false,
            "is_best": best, "anchor_box": rect(x, y, 220, 26),
        })
    };
    let badge = |y: i32, changes: Value| {
        let base = json!({
            "bounds": rect(900, y, 260, 64), "label": "KEEP", "color": "#ffd75e",
            "bg_color": "#201508", "font_size": 18.0,
        });
        with(&base, changes)
    };
    vec![
        ("empty", scene(1.0, json!({}))),
        (
            "labels",
            scene(1.0, json!({"labels": labels(), "crop_left": 12})),
        ),
        ("labels at 75%", scene(0.75, json!({"labels": labels()}))),
        (
            "labels with a custom theme",
            scene(
                1.5,
                json!({
                    "labels": labels(),
                    "theme": {
                        "mid_threshold_div": 1.0, "high_threshold_div": 5.0, "unit_hint_min_div": 0.25,
                        "low_color": "#ff0000", "mid_color": "#00ff00", "high_color": "#0000ff",
                        "low_size": 14.0, "mid_size": 30.0, "high_size": 2.0,
                    },
                }),
            ),
        ),
        (
            "summary in the stash header, with a tooltip on top",
            scene(
                1.0,
                json!({
                    "labels": labels(), "summary_lines": ["Tab 41d", "All 120d"],
                    "summary_anchor": rect(400, 60, 240, 30), "crop_left": 12,
                    "cutouts": [rect(150, 180, 160, 60), rect(-20, -20, 80, 80)],
                }),
            ),
        ),
        (
            "summary without a known place",
            scene(1.0, json!({"summary_lines": ["Tab 41d"]})),
        ),
        ("craft", craft_scene(1.0, 600, 500, json!({}))),
        (
            "craft for a jackpot with everything on it",
            craft_scene(
                1.0,
                600,
                500,
                json!({
                    "is_jackpot": true, "omen_icon_names": two_omens,
                    "move_name": "Perfect Exalt (Flesh Catalyst)",
                    "move_subline": "20× Flesh Catalyst -> life",
                    "snipe_badge": "BUY (Ask 5d)", "unveil_pick_hint": "PICK: Flat ES (~31d)",
                    "hit_miss_line": "22% HIT 40d · 78% MISS 3d", "cliff_tip": "Q22% -> 403 ES",
                    "runner_up_name": "Chaos", "runner_up_net": "+3d",
                    "runner_up_icon_name": "Chaos Orb", "warning_short": "THIN DATA",
                }),
            ),
        ),
        (
            "craft for a locked item near the right edge",
            craft_scene(
                1.0,
                1800,
                10,
                json!({
                    "lock_reason": "CORRUPTED", "is_stop": true, "is_jackpot": true,
                    "surface_age_secs": 90000, "item_name": "",
                }),
            ),
        ),
        (
            "craft with one omen",
            craft_scene(
                1.25,
                200,
                1070,
                json!({
                    "omen_icon_name": "Omen of Sinistral Necromancy", "net_positive": false,
                    "net_str": "-120c", "net_is_div": false, "min_net_note": "Below 1d",
                    "hit_miss_line": "60% HIT 14d | 40% MISS 2d", "is_high_variance": false,
                    "warning_short": "THIN DATA",
                }),
            ),
        ),
        (
            "craft without an omen or a mod map",
            craft_scene(
                1.0,
                600,
                500,
                json!({
                    "mod_rows": [], "move_subline": "NO OMEN NEEDED", "currency_icon_name": null,
                    "move_name": "Chayula's Catalysing Perfect Exalt with a very long name",
                    "unveil_pick_hint": "PICK: Flat ES", "valuation_source": "ML Prior",
                    "snipe_badge": "PASS (Ask 25d)", "runner_up_name": "Annul",
                    "runner_up_icon_name": "No Such Orb", "warning_short": "THIN DATA",
                }),
            ),
        ),
        (
            "sell a white base",
            craft_scene(
                1.0,
                600,
                500,
                json!({
                    "mod_rows": [], "rarity": "Normal", "is_stop": true, "live_comps_min_d": 6.0,
                    "runner_up_name": "Alchemy", "cliff_tip": "Q22% -> 403 ES",
                }),
            ),
        ),
        (
            "vendor a blue item",
            craft_scene(
                0.75,
                600,
                500,
                json!({
                    "mod_rows": [{"slot_tag": "S1", "is_prefix": false, "text": "+5 to Strength"}],
                    "rarity": "Magic", "is_stop": true, "vendor_for_gold": true,
                    "list_price": "2c", "list_is_div": false,
                }),
            ),
        ),
        (
            "craft with an echo note",
            craft_scene(
                1.0,
                600,
                500,
                json!({
                    "echo_callout": "ECHOES: YES", "echo_recommended": true,
                    "hit_miss_line": "10% HIT · ", "snipe_badge": "DISAGREE 3d / 30d",
                }),
            ),
        ),
        (
            "upgrade",
            scene(1.0, json!({"upgrade_card": upgrade(json!({}))})),
        ),
        (
            "upgrade with every figure",
            scene(
                1.25,
                json!({"upgrade_card": upgrade(json!({
                    "verdict": "downgrade", "life_delta": 40.0, "es_delta": -120.0,
                    "spirit_delta": 30.0, "price_headline": "LIST: 12d", "price_detail": "5 live",
                    "red_flags": ["Cold resistance 40%", "Strength too low", "not shown"],
                    "anchor_x": 1900, "anchor_y": 0,
                }))}),
            ),
        ),
        (
            "upgrade that is equipped already",
            scene(
                1.0,
                json!({"upgrade_card": upgrade(json!({
                    "verdict": "equipped", "price_headline": "EST: 4d",
                }))}),
            ),
        ),
        (
            "upgrade as a price check",
            scene(
                0.75,
                json!({"upgrade_card": upgrade(json!({
                    "verdict": "price_check", "price_headline": "5-MOD 3d", "price_detail": "Slam it",
                }))}),
            ),
        ),
        (
            "unveil",
            scene(
                1.0,
                json!({"unveil_card": unveil(json!({
                    "verdict_banner": "PICK #1 · +58 to Dexterity", "reroll_ev_div": 8.0,
                    "modal_right_x": 900, "choice_y_centers": [400, 500, 600],
                }))}),
            ),
        ),
        (
            "unveil worth rerolling",
            scene(
                1.0,
                json!({"unveil_card": unveil(json!({
                    "verdict_banner": "REROLL w/ ECHOES · average 20d beats 12d by a wide margin",
                    "reroll_ev_div": 20.0, "recommend_reroll": true, "item_name": "",
                }))}),
            ),
        ),
        (
            "unveil at the reforging bench",
            scene(
                0.75,
                json!({"unveil_card": unveil(json!({
                    "modal_title": "REFORGING BENCH", "reroll_ev_div": 20.0, "modal_right_x": 1900,
                }))}),
            ),
        ),
        (
            "expedition",
            scene(
                1.0,
                json!({"expedition_card": {
                    "title": "", "panel_box": rect(400, 230, 260, 300), "best_value_div": 4.5,
                    "elapsed_ms": 4,
                    "rows": [
                        expedition_row(260, 410, 1.2, false), expedition_row(300, 410, 4.5, true),
                        expedition_row(1078, 1750, 0.2, false),
                    ],
                }}),
            ),
        ),
        (
            "filter badges",
            scene(
                1.0,
                json!({"crop_left": 8, "filter_badges": [
                    badge(100, json!({"icon": "divine", "subline": "3 good mods"})),
                    badge(200, json!({"icon": "star"})),
                    badge(300, json!({"icon": "none", "is_pin": true, "subline": "not shown"})),
                    badge(1050, json!({"icon": "divine", "font_size": 60.0})),
                ]}),
            ),
        ),
    ]
}
