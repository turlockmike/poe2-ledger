//! Replays the shared golden crafting cases through the parts of this crate that `pcb` and the app use:
//! the item parser, the legality gates and the removal selectors. The odds in the same files are replayed
//! where they are worked out, in `poe2-craft-sim` and in `poe2-merchant`'s craft advisor.

use crate::golden::{Case, Golden};
use crate::orbs::{OrbOp, RemoveSelector, decode_orb_op, select_remove_indices};
use crate::parser::{ParsedItem, parse_poe2_item, state_from_parsed};
use crate::poe2db::Poe2Db;
use crate::solver::*;
use crate::state::*;

struct Setup {
    parsed: ParsedItem,
    st: CraftState,
    meta: ItemMeta,
    pools: ModPools,
}

fn setup(golden: &Golden, case: &Case) -> Setup {
    let db = Poe2Db::load_from_str(&golden.pool_json(&case.pool)).expect("pool loads");
    let parsed = parse_poe2_item(&golden.item_text(case), &db).expect("item parses");
    assert_eq!(parsed.slot_key, case.pool, "{}", case.id);
    let (st, meta) = state_from_parsed(&parsed);
    let (pools, _) = db.build_mod_pools(&case.pool, case.item.item_level);
    Setup { parsed, st, meta, pools }
}

fn for_each_case(mut check: impl FnMut(&Case, Setup)) -> usize {
    let mut n = 0;
    for golden in Golden::load_all() {
        for case in &golden.cases {
            check(case, setup(&golden, case));
            n += 1;
        }
    }
    n
}

#[test]
fn golden_items_read_back_exactly() {
    let n = for_each_case(|case, s| {
        assert_eq!(s.parsed.mods.len(), case.item.mods.len(), "{}", case.id);
        for (m, p) in case.item.mods.iter().zip(&s.parsed.mods) {
            assert_eq!(
                (m.side.as_str(), m.group.as_str(), m.ilvl, m.fractured, m.desecrated),
                (p.side.as_str(), p.family.as_str(), p.ilvl, p.fractured, p.desecrated),
                "{}",
                case.id
            );
            assert!(m.group.split('|').all(|g| s.meta.holds_group(g)), "{}: {}", case.id, m.group);
        }
    });
    assert_eq!(n, 46);
}

/// Every action offered for the item, leaving out "stop".
fn offered(st: &CraftState, meta: &ItemMeta, pools: &ModPools) -> Vec<u8> {
    let mut out = Vec::new();
    legal_actions_with_pools(st, meta, &SolverPrices::test_fixture(), Some(pools), &mut out);
    out.iter().map(|a| a.kind).filter(|&k| k != ACT_STOP).collect()
}

/// Each illegal action is missing, and is offered once the one thing that forbids it is changed.
#[test]
fn golden_illegal_actions_are_not_offered() {
    let mut seen = Vec::new();
    for_each_case(|case, s| {
        if case.expect.legal != Some(false) {
            return;
        }
        seen.push(case.id.clone());
        let now = offered(&s.st, &s.meta, &s.pools);
        let mut meta = s.meta;
        if case.item.corrupted {
            // Nothing at all is offered, so this also answers for Divine Orbs and catalysts, which are not
            // crafting actions here.
            assert!(now.is_empty(), "{}: {now:?}", case.id);
            meta.corrupted = false;
            assert!(!offered(&s.st, &meta, &s.pools).is_empty(), "{}", case.id);
            return;
        }
        let (kinds, st): (&[u8], CraftState) = match case.action.currency.as_str() {
            "Exalted Orb" => {
                let last_suffix = (0..s.st.len as usize).rfind(|&i| mod_side(s.st.mods[i]) == 1).expect("a suffix");
                let both = [ACT_EXALT_S, ACT_EXALT_S2, ACT_CATALYSE_S, ACT_EXALT_P, ACT_EXALT_P2, ACT_CATALYSE_P];
                let kinds = if case.omen_side().is_some() { &both[..3] } else { &both[..] };
                assert!(!now.iter().any(|k| kinds.contains(k)), "{}: {now:?}", case.id);
                (&[ACT_EXALT_S], s.st.with_removed(last_suffix))
            }
            "Ancient Collarbone" => {
                meta.ilvl = 40;
                (&[ACT_ANCIENT_RIB_P, ACT_ANCIENT_RIB_S], s.st)
            }
            "Gnawed Collarbone" => {
                meta.ilvl = 64;
                (&[ACT_GNAWED_RIB_P, ACT_GNAWED_RIB_S], s.st)
            }
            other => panic!("{}: no action for {other}", case.id),
        };
        assert!(!now.iter().any(|k| kinds.contains(k)), "{}: {now:?}", case.id);
        let then = offered(&st, &meta, &s.pools);
        assert!(kinds.iter().all(|k| then.contains(k)), "{}: {then:?}", case.id);
    });
    assert_eq!(seen.len(), 8, "{seen:?}");
}

/// What the case's currency and omens remove, as the move descriptions and the advisor ask for it.
fn removal(case: &Case, meta: &ItemMeta) -> RemoveSelector {
    let perfect = case.action.currency.starts_with("Perfect");
    let pick = |any, prefix, suffix| match case.omen_side() {
        None => any,
        Some("prefix") => prefix,
        Some(_) => suffix,
    };
    let kind = if case.action.currency == "Orb of Annulment" {
        if case.has_omen("Omen of Light") { ACT_OMEN_LIGHT } else { pick(ACT_ANNUL, ACT_ANNUL_P, ACT_ANNUL_S) }
    } else {
        assert!(case.has_omen("Whittling"), "{}", case.id);
        pick(if perfect { ACT_WHITTLE_P } else { ACT_WHITTLE_G }, ACT_WHITTLE_ERASURE_P, ACT_WHITTLE_ERASURE_S)
    };
    let act = Action { kind, grade_perfect: perfect, target_idx: if perfect { -1 } else { 1 }, cost_d: 0.0 };
    match decode_orb_op(&act, meta) {
        OrbOp::Annul { remove } | OrbOp::Chaos { remove, .. } => remove,
        _ => panic!("{}: removes nothing", case.id),
    }
}

#[test]
fn golden_removals_match() {
    let mut seen = 0;
    for_each_case(|case, s| {
        if case.event.as_deref() != Some("removes") {
            return;
        }
        seen += 1;
        let query = case.query.as_ref().expect("case has a query");
        let (idx, n, _) = select_remove_indices(&s.st, removal(case, &s.meta));
        // The state sorts its mods, so find each one's family by its token.
        let queried = |i: usize| {
            let (_, hash) = s.meta.root_mod_fam_hashes.iter().find(|(tok, _)| *tok == s.st.mods[i]).expect("held mod");
            query.groups.iter().any(|g| fnv1a_lower_hash(g) == *hash)
        };
        let hits = idx[..n].iter().filter(|&&i| queried(i)).count();
        let (got, want) = (hits as f64 / n as f64, case.expect.value.expect("case has a probability"));
        assert!((got - want).abs() < 1e-12, "{}: got {got}, want {want}", case.id);
    });
    assert_eq!(seen, 7);
}

/// A bone's description counts what the Well of Souls can offer: a held mod takes its groups off both sides.
#[test]
fn well_counts_leave_out_the_held_groups() {
    let db = Poe2Db::load_from_str(
        r#"{"Ring": {
            "prefix": [{"family": "IncreasedLife", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(10—19) to maximum Life"}]}],
            "suffix": [{"family": "Strength", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(5—8) to Strength"}]},
                       {"family": "FireResistance", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(6—10)% to Fire Resistance"}]}],
            "desecrated_suffix": [
                {"family": "Strength|Dexterity", "lord": "of Ulaman", "ilvl": 65, "weight": 1, "weight_known": false, "str": "+(9—15) to Strength and Dexterity"},
                {"family": "Dexterity|Intelligence", "lord": "of Kurgal", "ilvl": 65, "weight": 1, "weight_known": false, "str": "+(9—15) to Dexterity and Intelligence"}]
        }}"#,
    )
    .expect("pool loads");
    let counts = |mods: &str| {
        let text = format!(
            "Item Class: Rings\nRarity: Rare\nGolden Case\nRuby Ring\n--------\nItem Level: 82\n--------\n{mods}"
        );
        let (_, meta) = state_from_parsed(&parse_poe2_item(&text, &db).expect("item parses"));
        let (pools, _) = db.build_mod_pools("Ring", 82);
        assert!(pools.has_lord_mod(1, "Ulaman") && !pools.has_lord_mod(1, "Amanamu") && !pools.has_lord_mod(0, "Ulaman"));
        (pools.unveil_pool_counts(0, &meta), pools.unveil_pool_counts(1, &meta))
    };
    assert_eq!(counts("{ Prefix Modifier \"Golden\" (Tier: 1) }\n+15(10-19) to maximum Life\n"), ((0, 0), (2, 2)));
    assert_eq!(counts("{ Suffix Modifier \"Golden\" (Tier: 1) }\n+8(6-10)% to Fire Resistance\n"), ((1, 0), (1, 2)));
    assert_eq!(counts("{ Suffix Modifier \"Golden\" (Tier: 1) }\n+7(5-8) to Strength\n"), ((1, 0), (1, 1)));
    assert_eq!(
        counts("{ Desecrated Suffix Modifier \"Golden\" (Tier: 1) }\n+12(9-15) to Strength and Dexterity\n"),
        ((1, 0), (1, 0))
    );
}
