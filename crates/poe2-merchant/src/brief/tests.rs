use super::*;
use crate::paths::{PLAYBOOK_FILENAME, trades_path_in_league_dir};
use crate::trades::{TRADES_SCHEMA_VERSION, TradeSource, append_trade_records_dedup};
use std::sync::atomic::{AtomicU64, Ordering};

static BRIEF_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(label: &str) -> Self {
        let n = BRIEF_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "poe2-brief-test-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SAMPLE_FOCUS: &str = "\
Item Class: Foci
Rarity: Rare
Sorrow Weaver
Druidic Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
+82 to maximum Mana (fractured)
85% increased Energy Shield
+49 to maximum Energy Shield (desecrated)
+36% to Cold Resistance
+32% to Fire Resistance
35% reduced Attribute Requirements
--------
Fractured Item";

#[test]
fn craft_brief_captures_flags_legal_moves_lessons_ttl_sales_and_prompt() {
    let tmp = TestDir::new("full");
    let lg_dir = tmp.0.clone();

    // 1) Write craft_lessons.json with 1 active matching, 1 expired matching, 1 active other slot
    let lessons_json = serde_json::json!([
        {
            "id": "focus-es-1",
            "slot": "Focus",
            "lesson": "Focuses under 320 projected ES rarely sell above 20c without +1 Minion or +2 Spell.",
            "expires_utc": "2099-01-01T00:00:00Z",
            "patch": "1.0"
        },
        {
            "id": "focus-expired",
            "slot": "Focus",
            "lesson": "Old expired lesson should be ignored.",
            "expires_utc": "2020-01-01T00:00:00Z",
            "patch": "0.4"
        },
        {
            "id": "boots-only",
            "slot": "Boots (INT)",
            "lesson": "35% MS requires ilvl 82+.",
            "expires_utc": "2099-01-01T00:00:00Z",
            "patch": "1.0"
        },
        {
            "id": "global-rule",
            "slot": "all",
            "lesson": "Never recommend Greater Essences on Rare items.",
            "expires_utc": "2099-01-01T00:00:00Z",
            "patch": "1.0"
        }
    ]);
    fs::write(
        craft_lessons_path(&lg_dir),
        serde_json::to_string_pretty(&lessons_json).unwrap(),
    )
    .unwrap();

    // 2) Write trades.jsonl with 2 Focus sales, 1 Focus buy (ignored), 1 Boots sale (ignored)
    let trades = vec![
        TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id: "t1".into(),
            ts_utc: "2026-12-18T10:00:00Z".into(),
            side: TradeSide::Sell,
            source: TradeSource::Merchant,
            player: "BuyerA".into(),
            item_name: "Grim Ward Druidic Focus".into(),
            item_qty: 1,
            price_amount: 15.0,
            price_currency: "chaos".into(),
            div_value: 0.65,
            chaos_per_div_at_time: 23.0,
            ex_per_div_at_time: 260.0,
            duration_secs: None,
            raw_line: String::new(),
        },
        TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id: "t2".into(),
            ts_utc: "2026-12-19T01:00:00Z".into(),
            side: TradeSide::Sell,
            source: TradeSource::Merchant,
            player: "BuyerB".into(),
            item_name: "Victory Call Tasalian Focus".into(),
            item_qty: 1,
            price_amount: 4.0,
            price_currency: "divine".into(),
            div_value: 4.0,
            chaos_per_div_at_time: 23.0,
            ex_per_div_at_time: 260.0,
            duration_secs: None,
            raw_line: String::new(),
        },
        TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id: "t3".into(),
            ts_utc: "2026-12-19T02:00:00Z".into(),
            side: TradeSide::Buy,
            source: TradeSource::Whisper,
            player: "SellerC".into(),
            item_name: "Base Druidic Focus".into(),
            item_qty: 1,
            price_amount: 5.0,
            price_currency: "chaos".into(),
            div_value: 0.2,
            chaos_per_div_at_time: 23.0,
            ex_per_div_at_time: 260.0,
            duration_secs: None,
            raw_line: String::new(),
        },
        TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id: "t4".into(),
            ts_utc: "2026-12-19T03:00:00Z".into(),
            side: TradeSide::Sell,
            source: TradeSource::Merchant,
            player: "BuyerD".into(),
            item_name: "Storm Stride Sekhema Sandals".into(),
            item_qty: 1,
            price_amount: 12.0,
            price_currency: "divine".into(),
            div_value: 12.0,
            chaos_per_div_at_time: 23.0,
            ex_per_div_at_time: 260.0,
            duration_secs: None,
            raw_line: String::new(),
        },
    ];
    append_trade_records_dedup(&trades_path_in_league_dir(&lg_dir), &trades).unwrap();

    // 3) Write morning_craft_playbook.json with Focus TRAP & Boots GO
    let pb_json = serde_json::json!({
        "updated_utc": "2026-12-19T00:00:00Z",
        "league": "Conquerors of Wraeclast",
        "strategies": [
            {
                "id": "focus_trap",
                "title": "Low-ES Focus Chaos Reroll",
                "verdict": "TRAP",
                "slot": "Focus",
                "ev_div": -2.5,
                "notes": "Never whittle sub-300 ES focuses."
            },
            {
                "id": "boots_go",
                "title": "35% MS Boots Horror",
                "verdict": "GO",
                "slot": "Boots (INT)",
                "ev_div": 12.0
            }
        ]
    });
    fs::write(
        lg_dir.join(PLAYBOOK_FILENAME),
        serde_json::to_string_pretty(&pb_json).unwrap(),
    )
    .unwrap();

    let mut engine = CraftSolverEngine::load_optional(None, None);
    let opts = CraftBriefOptions::offline("Conquerors of Wraeclast", lg_dir);
    let brief = build_craft_brief(SAMPLE_FOCUS, &mut engine, &opts).expect("build brief");

    assert_eq!(brief.schema_version, CRAFT_BRIEF_SCHEMA_VERSION);
    assert_eq!(brief.item.name, "Sorrow Weaver");
    assert_eq!(brief.item.base_type, "Druidic Focus");
    assert_eq!(brief.item.slot_key, "Focus");
    assert_eq!(brief.item.ilvl, 81);
    assert!(brief.item.flags.fractured);
    assert!(brief.item.flags.desecrated);
    assert!(!brief.item.flags.corrupted);
    assert_eq!(brief.item.flags.crafted_mod_cap, 1);
    assert!(!brief.legal_moves.is_empty());
    assert!(
        brief
            .illegal_reasons
            .iter()
            .any(|r| r.category.contains("Forgemarks")),
        "fractured item should block Forgemarks"
    );
    assert!(
        brief
            .illegal_reasons
            .iter()
            .any(|r| r.category.contains("Desecration")),
        "desecrated item should block Desecration"
    );

    // Slot lessons TTL + slot filter
    assert_eq!(brief.slot_lessons.len(), 2);
    assert!(brief.slot_lessons.iter().any(|l| l.id == "focus-es-1"));
    assert!(brief.slot_lessons.iter().any(|l| l.id == "global-rule"));
    assert!(!brief.slot_lessons.iter().any(|l| l.id == "focus-expired"));
    assert!(!brief.slot_lessons.iter().any(|l| l.id == "boots-only"));

    // Recent slot sales (newest first, Focus sells only)
    assert_eq!(brief.recent_sales.len(), 2);
    assert_eq!(brief.recent_sales[0].item_name, "Victory Call Tasalian Focus");
    assert_eq!(brief.recent_sales[0].price_label, "4d");
    assert_eq!(brief.recent_sales[1].item_name, "Grim Ward Druidic Focus");
    assert_eq!(brief.recent_sales[1].price_label, "15c");

    // Playbook match
    assert_eq!(brief.playbook_hits.len(), 1);
    assert_eq!(brief.playbook_hits[0].verdict, "TRAP");

    // Compact prompt sanity
    let prompt = brief.to_compact_prompt();
    assert!(prompt.contains("Sorrow Weaver (Druidic Focus)"));
    assert!(prompt.contains("fractured=true"));
    assert!(prompt.contains("desecrated=true"));
    assert!(prompt.contains("LEGAL MOVES"));
    assert!(prompt.contains("BLOCKED / ILLEGAL"));
    assert!(prompt.contains("Victory Call Tasalian Focus"));
    assert!(prompt.contains("Low-ES Focus Chaos Reroll"));
    assert!(prompt.lines().count() <= 80, "prompt should stay compact");
}

#[test]
fn slot_matches_prevents_quarterstaff_staff_and_crossbow_bow_collisions() {
    assert!(!slot_matches("Staff", "Quarterstaff"));
    assert!(!slot_matches("Quarterstaff", "Staff"));
    assert!(!slot_matches("Bow", "Crossbow"));
    assert!(!slot_matches("Crossbow", "Bow"));
    assert!(slot_matches("Quarterstaff", "Quarterstaff"));
    assert!(slot_matches("Boots", "Boots (INT)"));
    assert!(slot_matches("all", "Quarterstaff"));
}

#[test]
fn live_comp_input_uses_projected_q20_iron_es_unless_corrupted() {
    let engine = CraftSolverEngine::load_optional(None, None);
    let uncorrupted = "\
Item Class: Foci
Rarity: Rare
Eagle Weaver
Tasalian Focus
--------
Energy Shield: 310 (augmented)
--------
Item Level: 82
--------
+88 to maximum Energy Shield
85% increased Energy Shield
+1 to Level of all Minion Skills (desecrated)
+40% to Fire Resistance
+38% to Cold Resistance";
    let parsed = engine.parse_item(uncorrupted).unwrap();
    let inp = live_comp_input_from_parsed(&parsed, "Conquerors of Wraeclast");
    assert!(!inp.corrupted);
    assert!(
        inp.es > 350.0,
        "uncorrupted Focus must project Q20+Iron ES (>350), got {}",
        inp.es
    );

    let corrupted_txt = format!("{uncorrupted}\n--------\nCorrupted");
    let parsed_corr = engine.parse_item(&corrupted_txt).unwrap();
    let inp_corr = live_comp_input_from_parsed(&parsed_corr, "Conquerors of Wraeclast");
    assert!(inp_corr.corrupted);
    assert_eq!(inp_corr.es, 310.0, "corrupted Focus must use exact observed ES");
}

#[test]
fn prompt_legal_moves_collapses_catalyse_keeps_whittle_and_hides_none_omen_prefix() {
    let mut moves = vec![BriefLegalMove {
        kind: "STOP".into(),
        name: "Sell As-Is".into(),
        omen: "NONE".into(),
        outcome_summary: "Sell as-is".into(),
        step_cost_d: 0.0,
        step_cost_c: 0.0,
    }];
    for i in 0..12 {
        moves.push(BriefLegalMove {
            kind: "CATALYSE_S".into(),
            name: format!("Catalysing Exalt #{i}"),
            omen: "Omen of Catalysing Exaltation".into(),
            outcome_summary: "Roll Suffix".into(),
            step_cost_d: 0.1 + i as f64 * 0.01,
            step_cost_c: 2.0,
        });
    }
    moves.push(BriefLegalMove {
        kind: "ESSENCE_RARE".into(),
        name: "Perfect Essence of Sorcery".into(),
        omen: "NONE (3/3 Suffixes full)".into(),
        outcome_summary: "[Suffix] +2 to Level of all Spell Skills".into(),
        step_cost_d: 0.5,
        step_cost_c: 11.0,
    });
    moves.push(BriefLegalMove {
        kind: "WHITTLE_P".into(),
        name: "Omen of Whittling + Perfect Chaos".into(),
        omen: "Omen of Whittling".into(),
        outcome_summary: "Remove lowest ilvl mod".into(),
        step_cost_d: 8.5,
        step_cost_c: 191.0,
    });
    moves.push(BriefLegalMove {
        kind: "FRACTURE".into(),
        name: "Fracturing Orb".into(),
        omen: "NONE".into(),
        outcome_summary: "Fracture 1 random mod".into(),
        step_cost_d: 12.0,
        step_cost_c: 270.0,
    });

    let (selected, collapsed) = select_prompt_legal_moves(&moves);
    assert_eq!(collapsed, 11);
    assert!(selected.iter().any(|m| m.kind == "WHITTLE_P"));
    assert!(selected.iter().any(|m| m.kind == "FRACTURE"));
    assert!(selected.iter().any(|m| m.kind == "ESSENCE_RARE"));

    let brief = CraftBrief {
        chaos_per_div: 22.5,
        ex_per_div: 250.0,
        legal_moves: moves,
        ..Default::default()
    };
    let prompt = brief.to_compact_prompt();
    assert!(
        !prompt.contains("[Omen: NONE"),
        "prompt must never print [Omen: NONE ...]:\n{prompt}"
    );
}

#[test]
fn round2_whittle_priority_keeper_guard_no_dup_life_and_reserved_whittle_slots() {
    use poe2_craft_solver::{LegalMoveInfo, ParsedMod};

    // 1) Eagle Weaver: S T5 i11 Spell Crit must beat Perfect Essence of Alacrity for outcome_comps
    let mut eagle = ParsedItem {
        slot_key: "Focus".into(),
        base_type: "Tasalian Focus".into(),
        ilvl: 82,
        energy_shield: 360,
        ..Default::default()
    };
    eagle.mods = vec![
        ParsedMod {
            side: "prefix".into(),
            tier: 1,
            ilvl: 74,
            text: "+105 to maximum Energy Shield".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "prefix".into(),
            tier: 2,
            ilvl: 65,
            text: "90% increased Energy Shield".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "prefix".into(),
            tier: 1,
            ilvl: 65,
            text: "+1 to Level of all Minion Skills".into(),
            desecrated: true,
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 2,
            ilvl: 60,
            text: "+39% to Fire Resistance".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 2,
            ilvl: 60,
            text: "+38% to Cold Resistance".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 5,
            ilvl: 11,
            text: "19% increased Critical Hit Chance for Spells".into(),
            is_good: false,
            ..Default::default()
        },
    ];
    let as_is = live_comp_input_from_parsed(&eagle, "Conquerors of Wraeclast");
    let built = build_live_comp_search_query(&as_is);
    let report = LegalMovesReport {
        item_name: "Eagle Weaver".into(),
        base_type: "Tasalian Focus".into(),
        slot_key: "Focus".into(),
        slot_id: poe2_craft_solver::state::SLOT_FOCUS,
        rarity: "Rare".into(),
        ilvl: 82,
        quality: 20,
        sockets: 1,
        corrupted: false,
        prefixes: 3,
        suffixes: 3,
        max_prefixes: 3,
        max_suffixes: 3,
        has_crafted: false,
        has_fractured: false,
        has_desecrated: true,
        chaos_per_div: 22.5,
        finishing_cost: Default::default(),
        sell_as_is_ev_d: 25.0,
        comp_confidence: Default::default(),
        local_k_comps: 0,
        knn_median_div: None,
        legal_moves: vec![
            LegalMoveInfo {
                kind: "ESSENCE_RARE".into(),
                name: "Perfect Essence of Alacrity".into(),
                omen: "NONE (3/3 Suffixes full)".into(),
                outcome_summary: "[Suffix] (21—25)% increased Cast Speed".into(),
                step_cost_d: 0.4,
                step_cost_c: 9.0,
                ev_1step_d: 10.0,
                net_gain_d: 0.0,
            },
            LegalMoveInfo {
                kind: "WHITTLE_P".into(),
                name: "Omen of Whittling + Perfect Chaos (targets S i11)".into(),
                omen: "Omen of Whittling".into(),
                outcome_summary: "Remove 1 mod & roll replacement (ilvl>=50)".into(),
                step_cost_d: 8.5,
                step_cost_c: 191.0,
                ev_1step_d: 45.0,
                net_gain_d: 11.5,
            },
        ],
        illegal_reasons: Vec::new(),
    };
    let (mv_name, is_ess, _sim) =
        select_outcome_comp_candidate(&eagle, &as_is, &built.query_hash, &report, 10)
            .expect("expected Whittle outcome comp candidate");
    assert!(!is_ess, "Whittle must beat Essence on i11 dead Spell Crit");
    assert!(
        mv_name.contains("Whittling"),
        "expected Whittling candidate, got {mv_name}"
    );

    // 2) Armageddon Band: T1 i18 keeper Minion AS must NEVER be Whittled
    let mut ring = ParsedItem {
        slot_key: "Ring".into(),
        base_type: "Unset Ring".into(),
        ilvl: 82,
        ..Default::default()
    };
    ring.mods = vec![
        ParsedMod {
            side: "prefix".into(),
            tier: 2,
            ilvl: 54,
            text: "+82 to maximum Life".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 1,
            ilvl: 18,
            text: "Minions have 9% increased Attack and Cast Speed".into(),
            is_good: true,
            ..Default::default()
        },
    ];
    let ring_in = live_comp_input_from_parsed(&ring, "Conquerors of Wraeclast");
    let ring_built = build_live_comp_search_query(&ring_in);
    assert!(
        select_whittle_outcome_candidate(&ring, &ring_in, &ring_built.query_hash, &report, 45)
            .is_none(),
        "must NEVER Whittle a T1 keeper mod (i18 Minion AS)"
    );

    // 3) Dead prefix on a Life ring must NOT duplicate `+90 to maximum Life`
    let mut ring_dead_p = ring.clone();
    ring_dead_p.mods.push(ParsedMod {
        side: "prefix".into(),
        tier: 6,
        ilvl: 10,
        text: "+12 to Light Radius".into(),
        is_good: false,
        ..Default::default()
    });
    let rd_in = live_comp_input_from_parsed(&ring_dead_p, "Conquerors of Wraeclast");
    let rd_built = build_live_comp_search_query(&rd_in);
    if let Some((lbl, sim)) = select_whittle_outcome_candidate(
        &ring_dead_p,
        &rd_in,
        &rd_built.query_hash,
        &report,
        45,
    ) {
        assert!(!lbl.contains("hit Life"), "must not duplicate Life: {lbl}");
        let life_lines = sim
            .mods
            .iter()
            .filter(|m| m.to_ascii_lowercase().contains("to maximum life"))
            .count();
        assert_eq!(life_lines, 1, "Life must not be double-stacked: {:?}", sim.mods);
    }

    // 4) Low-impact / un-omened Alloy & caster ManaEff on Quarterstaff are skipped
    assert!(is_low_impact_or_mismatched_essence(
        "(15—20)% increased Physical Damage+(7—10) to all Attributes",
        "NONE",
        true
    ));
    assert!(is_low_impact_or_mismatched_essence(
        "(15—20)% increased Physical Damage+(7—10) to all Attributes",
        "Omen of Sinistral Crystallisation",
        true
    ));
    assert!(is_low_impact_or_mismatched_essence(
        "(18—22)% increased Mana Cost Efficiency",
        "Omen of Dextral Crystallisation",
        true
    ));

    // 5) P1-2: Both WHITTLE_P and WHITTLE_G reserved even with 12x ESSENCE_RARE
    let mut many_moves = vec![BriefLegalMove {
        kind: "STOP".into(),
        name: "Sell As-Is".into(),
        omen: "NONE".into(),
        outcome_summary: "Sell as-is".into(),
        step_cost_d: 0.0,
        step_cost_c: 0.0,
    }];
    for i in 0..14 {
        many_moves.push(BriefLegalMove {
            kind: "ESSENCE_RARE".into(),
            name: format!("Essence #{i}"),
            omen: "NONE (3/3 Suffixes full)".into(),
            outcome_summary: "[Suffix] mod".into(),
            step_cost_d: 0.2 + i as f64 * 0.05,
            step_cost_c: 5.0,
        });
    }
    many_moves.push(BriefLegalMove {
        kind: "WHITTLE_G".into(),
        name: "Omen of Whittling + Greater Chaos".into(),
        omen: "Omen of Whittling".into(),
        outcome_summary: "Remove lowest mod".into(),
        step_cost_d: 6.0,
        step_cost_c: 135.0,
    });
    many_moves.push(BriefLegalMove {
        kind: "WHITTLE_P".into(),
        name: "Omen of Whittling + Perfect Chaos".into(),
        omen: "Omen of Whittling".into(),
        outcome_summary: "Remove lowest mod".into(),
        step_cost_d: 9.0,
        step_cost_c: 202.0,
    });
    let (sel, _) = select_prompt_legal_moves(&many_moves);
    assert!(sel.iter().any(|m| m.kind == "WHITTLE_P"), "WHITTLE_P must be reserved");
    assert!(sel.iter().any(|m| m.kind == "WHITTLE_G"), "WHITTLE_G must be reserved");

    // 6) P2 Polish: Eagle Weaver produces multiple distinct Whittle replacement fallbacks
    //    (Chaos Res -> Int -> Cast Speed) and annotates second-lowest mod ilvl for re-whittling
    let whittle_cands =
        select_whittle_outcome_candidates(&eagle, &as_is, &built.query_hash, &report, 30, true);
    assert!(
        whittle_cands.len() >= 2,
        "expected >=2 Whittle fallback candidates for thin-comp broadening, got {:?}",
        whittle_cands.iter().map(|(l, _)| l).collect::<Vec<_>>()
    );
    assert!(whittle_cands[0].0.contains("Chaos Res"));
    assert!(whittle_cands[1].0.contains("Int"));

    let annotated = annotate_whittle_rewhittle_note(
        &eagle.mods,
        "Omen of Whittling + Perfect Chaos (targets S i11)",
    );
    assert!(
        annotated.contains("targets S i11; next-lowest i60 -> any <i60 miss stays re-whittleable!"),
        "expected second-lowest ilvl annotation, got: {annotated}"
    );
}

#[test]
fn gale_song_open_prefix_two_hand_sword_uses_twosword_category_and_never_queries_impossible_resists() {
    use poe2_craft_solver::{LegalMoveInfo, ParsedMod};

    let mut gale = ParsedItem {
        item_class: "Two Hand Swords".into(),
        slot_key: "Two-Hand Sword".into(),
        name: "Gale Song".into(),
        base_type: "Holy Longsword".into(),
        ilvl: 81,
        phys_dps: 322.0,
        total_dps: 322.0,
        ..Default::default()
    };
    gale.mods = vec![
        ParsedMod {
            side: "prefix".into(),
            tier: 3,
            ilvl: 65,
            text: "61% increased Physical Damage + +140 to Accuracy Rating".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "prefix".into(),
            tier: 4,
            ilvl: 46,
            text: "111% increased Physical Damage".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 6,
            ilvl: 1,
            text: "10% increased Critical Hit Chance".into(),
            is_good: false,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 3,
            ilvl: 55,
            text: "+26 to Dexterity".into(),
            is_good: true,
            ..Default::default()
        },
        ParsedMod {
            side: "suffix".into(),
            tier: 5,
            ilvl: 20,
            text: "Causes 37% increased Stun Buildup".into(),
            is_good: false,
            ..Default::default()
        },
    ];

    let as_is = live_comp_input_from_parsed(&gale, "Conquerors of Wraeclast");
    let built = build_live_comp_search_query(&as_is);
    assert_eq!(
        built.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "weapon.twosword"
    );

    let report = LegalMovesReport {
        item_name: "Gale Song".into(),
        base_type: "Holy Longsword".into(),
        slot_key: "Two-Hand Sword".into(),
        slot_id: poe2_craft_solver::state::SLOT_SWORD,
        rarity: "Rare".into(),
        ilvl: 81,
        quality: 0,
        sockets: 0,
        corrupted: false,
        prefixes: 2,
        suffixes: 3,
        max_prefixes: 3,
        max_suffixes: 3,
        has_crafted: false,
        has_fractured: false,
        has_desecrated: false,
        chaos_per_div: 20.0,
        finishing_cost: Default::default(),
        sell_as_is_ev_d: 0.05,
        comp_confidence: Default::default(),
        local_k_comps: 0,
        knn_median_div: None,
        legal_moves: vec![
            LegalMoveInfo {
                kind: "RIB_P".into(),
                name: "[NO Omen] Preserved Jawbone (Desecrate Prefix)".into(),
                omen: "NONE".into(),
                outcome_summary: "Desecrate open Prefix".into(),
                step_cost_d: 0.02,
                step_cost_c: 0.4,
                ev_1step_d: 0.1,
                net_gain_d: 0.03,
            },
            LegalMoveInfo {
                kind: "ESSENCE_RARE".into(),
                name: "[NO Omen — 3/3 S full] Perfect Essence of Battle".into(),
                omen: "NONE (3/3 Suffixes full)".into(),
                outcome_summary: "[Suffix] +3 to Level of all Attack Skills".into(),
                step_cost_d: 0.2,
                step_cost_c: 4.0,
                ev_1step_d: 0.5,
                net_gain_d: 0.25,
            },
            LegalMoveInfo {
                kind: "WHITTLE_P".into(),
                name: "Omen of Whittling + Perfect Chaos (targets S i1) [WARN: opp side open!]".into(),
                omen: "Omen of Whittling".into(),
                outcome_summary: "Remove lowest ilvl mod".into(),
                step_cost_d: 8.5,
                step_cost_c: 170.0,
                ev_1step_d: 1.0,
                net_gain_d: -7.5,
            },
        ],
        illegal_reasons: Vec::new(),
    };

    // 1) Whittle candidates on a Two-Hand Sword must NEVER suggest ChaosRes / EleRes / CastSpeed
    let whittle_cands =
        select_whittle_outcome_candidates(&gale, &as_is, &built.query_hash, &report, 30, false);
    assert!(!whittle_cands.is_empty(), "expected weapon-legal Whittle candidates");
    for (lbl, sim) in &whittle_cands {
        let q = build_live_comp_search_query(sim);
        assert_eq!(
            q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "weapon.twosword"
        );
        assert!(
            !lbl.contains("Chaos Res") && !lbl.contains("Cold Res") && !lbl.contains("Cast Speed"),
            "attack weapon Whittle must never suggest Armour/Caster mods: {lbl}"
        );
        assert!(
            !q.filter_summary.iter().any(|s| s.contains("ChaosRes") || s.contains("EleRes")),
            "attack weapon Whittle query must never filter on ChaosRes/EleRes: {:?}",
            q.filter_summary
        );
    }

    // 2) Because P=2/3 (opposite side open!), select_outcome_comp_candidates must NOT jump
    //    to risky [WARN: opp side open!] Whittle ahead of deterministic Perfect Essence of Battle
    let (mv_name, is_ess, sim) =
        select_outcome_comp_candidate(&gale, &as_is, &built.query_hash, &report, 50)
            .expect("expected outcome candidate");
    assert!(is_ess, "expected Perfect Essence of Battle before opp-side-open Whittle, got {mv_name}");
    assert!(mv_name.contains("Perfect Essence of Battle"), "got {mv_name}");
    let sim_q = build_live_comp_search_query(&sim);
    assert_eq!(
        sim_q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "weapon.twosword"
    );
    assert!(sim_q.filter_summary.iter().any(|s| s == "+3 Attack"));

    // 3) When no Essences are legal (e.g. already crafted), open-Prefix physical weapon falls back
    //    to Preserved Jawbone DPS projection (+25% DPS) before opp-side-open Whittle
    let mut crafted_report = report.clone();
    crafted_report.has_crafted = true;
    crafted_report.legal_moves.retain(|m| m.kind != "ESSENCE_RARE");
    let (mv2, is_ess2, sim2) =
        select_outcome_comp_candidate(&gale, &as_is, &built.query_hash, &crafted_report, 50)
            .expect("expected Preserved Jawbone fallback");
    assert!(!is_ess2);
    assert!(mv2.contains("Preserved Jawbone"), "expected Preserved Jawbone fallback, got {mv2}");
    assert!(sim2.total_dps > as_is.total_dps, "Jawbone outcome should project higher weapon DPS");
}

#[test]
fn poe2_1_0_compact_labels_and_prompt_selection_preserve_whittle_erasure_and_greater_chaos() {
    let mk_mv = |kind: &str, name: &str, omen: &str, cost_d: f64| BriefLegalMove {
        kind: kind.into(),
        name: name.into(),
        omen: omen.into(),
        outcome_summary: format!("Outcome for {kind}"),
        step_cost_d: cost_d,
        step_cost_c: cost_d * 22.5,
    };

    // 1) Crisp compact_label() formatting across all Pass 1-2 PoE2 1.0 action kinds
    let we_s = mk_mv(
        "WHITTLE_ERASURE_S",
        "Omen of Whittling + Dextral Erasure + Greater Chaos (snipes lowest S i11) [100% forced S]",
        "Omen of Whittling + Omen of Dextral Erasure",
        7.5,
    );
    assert_eq!(
        we_s.compact_label(),
        "Whittling + Dextral Erasure + Greater Chaos (snipes lowest S i11) [100% forced S]"
    );

    let we_p = mk_mv(
        "WHITTLE_ERASURE_P",
        "Omen of Whittling + Sinistral Erasure + Perfect Chaos (snipes lowest P i14) [WARN: S open!]",
        "Omen of Whittling + Omen of Sinistral Erasure",
        11.0,
    );
    assert_eq!(
        we_p.compact_label(),
        "Whittling + Sinistral Erasure + Perfect Chaos (snipes lowest P i14) [WARN: S open!]"
    );

    let greater_chaos = mk_mv(
        "CHAOS_1C",
        "Greater Chaos Orb (i35+, preserves 2-mod count)",
        "NONE",
        0.35,
    );
    assert_eq!(greater_chaos.compact_label(), "Greater Chaos (i35+)");

    let perfect_chaos = mk_mv(
        "CHAOS_1C",
        "Perfect Chaos Orb (i50+, preserves 2-mod count)",
        "NONE",
        2.2,
    );
    assert_eq!(perfect_chaos.compact_label(), "Perfect Chaos (i50+)");

    let regular_chaos = mk_mv(
        "CHAOS_1C",
        "Regular 1c Chaos Orb (preserves 2-mod count)",
        "NONE",
        0.04,
    );
    assert_eq!(regular_chaos.compact_label(), "Chaos Orb (1c)");

    let lord_desec = mk_mv(
        "LORD_DESEC",
        "Omen of the Sovereign (Ulaman) + Preserved Collarbone",
        "Omen of the Sovereign",
        1.8,
    );
    assert_eq!(lord_desec.compact_label(), "Omen of the Sovereign (Ulaman)");

    let void_flux = mk_mv(
        "VOID_FLUX",
        "Void Flux (converts 1 explicit Ele Res -> Chaos Res at same tier)",
        "NONE",
        1.2,
    );
    assert_eq!(void_flux.compact_label(), "Void Flux");

    let annul_p = mk_mv(
        "ANNUL_P",
        "Omen of Sinistral Annulment + Orb of Annulment (35.0c — removes 1 random Prefix)",
        "Omen of Sinistral Annulment",
        1.5,
    );
    assert_eq!(annul_p.compact_label(), "Sinistral Annul (Prefix)");

    let annul_s = mk_mv(
        "ANNUL_S",
        "Omen of Dextral Annulment + Orb of Annulment (35.0c — removes 1 random Suffix)",
        "Omen of Dextral Annulment",
        1.5,
    );
    assert_eq!(annul_s.compact_label(), "Dextral Annul (Suffix)");

    // 2) Prompt selection keeps WHITTLE_ERASURE_S, Greater/Perfect Chaos, VOID_FLUX, LORD_DESEC,
    //    and ANNUL_S even when 14 ESSENCE_RARE moves are cheaper!
    let mut moves = vec![mk_mv("STOP", "STOP & SELL AS-IS", "NONE", 0.0)];
    for i in 0..14 {
        moves.push(mk_mv(
            "ESSENCE_RARE",
            &format!("[NO Omen — 3/3 S full] Perfect Essence #{i}"),
            "NONE (3/3 Suffixes full)",
            0.10 + i as f64 * 0.01,
        ));
    }
    moves.push(greater_chaos);
    moves.push(perfect_chaos);
    moves.push(void_flux);
    moves.push(annul_s);
    moves.push(lord_desec);
    moves.push(we_s);

    let (selected, _) = select_prompt_legal_moves(&moves);
    assert!(
        selected.iter().any(|m| m.kind == "WHITTLE_ERASURE_S"),
        "WHITTLE_ERASURE_S must be preserved in prompt selection"
    );
    assert!(
        selected
            .iter()
            .any(|m| m.kind == "CHAOS_1C" && m.compact_label() == "Greater Chaos (i35+)"),
        "Greater Chaos must be preserved in prompt selection"
    );
    assert!(
        selected.iter().any(|m| m.kind == "VOID_FLUX"),
        "VOID_FLUX must be preserved in prompt selection"
    );
    assert!(
        selected.iter().any(|m| m.kind == "LORD_DESEC"),
        "LORD_DESEC must be preserved in prompt selection"
    );
    assert!(
        selected.iter().any(|m| m.kind == "ANNUL_S"),
        "ANNUL_S must be preserved in prompt selection"
    );

    let brief = CraftBrief {
        chaos_per_div: 22.5,
        ex_per_div: 250.0,
        legal_moves: moves,
        ..Default::default()
    };
    let prompt = brief.to_compact_prompt();
    assert!(
        prompt.contains("Whittling + Dextral Erasure + Greater Chaos (snipes lowest S i11) [100% forced S]"),
        "prompt must render WHITTLE_ERASURE_S compact label:\n{prompt}"
    );
    assert!(
        prompt.contains("Greater Chaos (i35+)"),
        "prompt must render Greater Chaos compact label:\n{prompt}"
    );
    assert!(
        prompt.contains("Omen of the Sovereign (Ulaman)"),
        "prompt must render LORD_DESEC compact label:\n{prompt}"
    );
    assert!(
        prompt.contains("Dextral Annul (Suffix)"),
        "prompt must render ANNUL_S compact label:\n{prompt}"
    );
}

#[test]
fn lament_amulet_brief_header_honors_max_ps_2_of_2() {
    let tmp = TestDir::new("lament-amulet");
    let lament_txt = "\
Item Class: Amulets
Rarity: Rare
Blight Pendant
Lament Amulet
--------
Requires: Level 48
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
{ Prefix Modifier \"Marchioness'\" (Tier: 2) }
+43(43-46) to Spirit
{ Prefix Modifier \"Hopeful\" (Tier: 3) — Life }
3(3-4)% increased maximum Life
{ Fractured Suffix Modifier \"of Battle\" (Tier: 1) — Attack }
+3 to Level of all Melee Skills
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance
--------
Fractured Item";

    let mut engine = CraftSolverEngine::load_optional(None, None);
    let opts = CraftBriefOptions::offline("Conquerors of Wraeclast", tmp.0.clone());
    let brief = build_craft_brief(lament_txt, &mut engine, &opts).expect("build Lament brief");

    assert_eq!(brief.item.prefixes, 2);
    assert_eq!(brief.item.max_prefixes, 2, "Lament Amulet must cap max_prefixes at 2");
    assert_eq!(brief.item.suffixes, 2);
    assert_eq!(brief.item.max_suffixes, 3);

    let prompt = brief.to_compact_prompt();
    assert!(
        prompt.contains("P=2/2 S=2/3"),
        "Lament Amulet brief header must show P=2/2 S=2/3:\n{prompt}"
    );
    assert!(
        !prompt.contains("P=2/3"),
        "Lament Amulet brief header must NOT show P=2/3:\n{prompt}"
    );
}

#[test]
fn attack_weapon_brief_shows_dps_instead_of_es() {
    let tmp = TestDir::new("attack-weapon");
    let sword_txt = "\
Item Class: Two Hand Swords
Rarity: Rare
Gale Song
Holy Longsword
--------
Physical Damage: 185-315 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.35
--------
Item Level: 81
--------
61% increased Physical Damage + +140 to Accuracy Rating
111% increased Physical Damage
+26 to Dexterity";

    let mut engine = CraftSolverEngine::load_optional(None, None);
    let opts = CraftBriefOptions::offline("Conquerors of Wraeclast", tmp.0.clone());
    let brief = build_craft_brief(sword_txt, &mut engine, &opts).expect("build sword brief");

    assert!(brief.item.total_dps > 300.0, "expected sword DPS > 300, got {}", brief.item.total_dps);
    assert_eq!(brief.item.current_es, 0);
    assert_eq!(brief.item.projected_es_q20_iron, 0);

    let prompt = brief.to_compact_prompt();
    assert!(
        prompt.contains("STATS: DPS "),
        "Attack weapon brief must show DPS on STATS line:\n{prompt}"
    );
    assert!(
        !prompt.contains("STATS: ES "),
        "Attack weapon brief must NEVER show bogus ES on STATS line:\n{prompt}"
    );
}

#[test]
fn wave_g2_brief_wires_cross_side_essences_and_astrid_socket() {
    assert_eq!(move_action_family("ESSENCE_RARE"), "ESSENCE");
    assert_eq!(move_action_family("ESSENCE_RARE_CROSS_P"), "ESSENCE");
    assert_eq!(move_action_family("ESSENCE_RARE_CROSS_S"), "ESSENCE");
    assert_eq!(move_action_family("SOCKET_ASTRID"), "SOCKET");

    let mk_mv = |kind: &str, name: &str, cost: f64| BriefLegalMove {
        kind: kind.to_string(),
        name: name.to_string(),
        omen: "NONE".to_string(),
        step_cost_d: cost,
        step_cost_c: cost * 25.0,
        outcome_summary: "Adds mod".to_string(),
    };
    let mut moves = vec![
        mk_mv("STOP", "STOP & SELL AS-IS", 0.0),
        mk_mv("SOCKET_ASTRID", "Socket Astrid's Creativity", 0.35),
    ];
    for i in 0..8 {
        moves.push(mk_mv(
            if i % 2 == 0 {
                "ESSENCE_RARE_CROSS_P"
            } else {
                "ESSENCE_RARE_CROSS_S"
            },
            &format!("Cross Essence #{i}"),
            0.05 + (i as f64) * 0.01,
        ));
    }
    for i in 0..10 {
        moves.push(mk_mv("EXALT_P", &format!("Exalt #{i}"), 0.2 + (i as f64) * 0.05));
    }
    let (picked, _) = select_prompt_legal_moves(&moves);
    assert!(
        picked.iter().any(|m| m.kind == "SOCKET_ASTRID"),
        "SOCKET_ASTRID must be guaranteed a prompt slot"
    );
    let cross_ess_cnt = picked
        .iter()
        .filter(|m| {
            matches!(
                m.kind.as_str(),
                "ESSENCE_RARE" | "ESSENCE_RARE_CROSS_P" | "ESSENCE_RARE_CROSS_S"
            )
        })
        .count();
    assert!(
        cross_ess_cnt <= 3,
        "Cross-side rare essences must respect the 3-essence cap in Pass 2a, got {cross_ess_cnt}"
    );
}
