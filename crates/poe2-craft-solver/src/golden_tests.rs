//! Replays the shared golden crafting cases through the item parser, the legality gates, the removal
//! selectors, the transition engine and the Well of Souls draw.

use crate::golden::{Case, Golden};
use crate::orbs::{OrbOp, decode_orb_op, select_remove_indices};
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

/// Write the item as the game's Ctrl+Alt+C text and read it back, so the parser is tested too.
fn setup(golden: &Golden, case: &Case) -> Setup {
    let item = &case.item;
    let (class, stats) = match case.pool.as_str() {
        "Ring" => ("Rings", ""),
        "Amulet" => ("Amulets", ""),
        "Quiver" => ("Quivers", ""),
        "Boots (INT)" => ("Boots", "Energy Shield: 30\n--------\n"),
        other => panic!("no clipboard class for {other}"),
    };
    let mut text = format!(
        "Item Class: {class}\nRarity: Rare\nGolden Case\n{}\n--------\n{stats}Item Level: {}\n--------\n",
        item.base, item.item_level
    );
    assert_eq!(item.rarity, "rare");
    for m in &item.mods {
        let kind = match (m.fractured, m.desecrated) {
            (true, _) => "Fractured ",
            (_, true) => "Desecrated ",
            _ => "",
        };
        let side = if m.side == "prefix" { "Prefix" } else { "Suffix" };
        let tier = golden
            .rows(&case.pool, &m.side)
            .iter()
            .filter(|(group, ilvl, ..)| *group == m.group && *ilvl >= m.ilvl)
            .count()
            .max(1);
        // `(41—45)` in the mod data is shown as `41(41-45)` on an item.
        let mut roll = String::new();
        for (i, part) in m.text.split('(').enumerate() {
            if i > 0 {
                roll.push_str(part.split('—').next().unwrap_or_default());
                roll.push('(');
            }
            roll.push_str(&part.replace('—', "-"));
        }
        text.push_str(&format!("{{ {kind}{side} Modifier \"Golden\" (Tier: {tier}) }}\n{roll}\n"));
    }
    if item.corrupted {
        text.push_str("--------\nCorrupted\n");
    }
    let db = Poe2Db::load_from_str(&golden.pool_json(&case.pool)).expect("pool loads");
    let parsed = parse_poe2_item(&text, &db).expect("item parses");
    assert_eq!(parsed.slot_key, case.pool, "{}", case.id);
    let (st, meta) = state_from_parsed(&parsed);
    let (pools, _) = db.build_mod_pools(&case.pool, item.item_level);
    Setup { parsed, st, meta, pools }
}

fn action(kind: u8, grade_perfect: bool, target_idx: i8) -> Action {
    Action { kind, grade_perfect, target_idx, cost_d: 0.0 }
}

/// Cases the solver has no way to ask, and why.
const CANNOT_EXPRESS: &[(&str, &[&str])] = &[
    (
        "catalyst quality is always taken as 20%",
        &["catalyst_10_life_prefix", "catalyst_40_breach_ring_lightning"],
    ),
    (
        "two mods are only added by Greater and Perfect Exalted Orbs",
        &["exalt_dextral_greater_exaltation_all_res", "group_amulet_second_exalt_draw_respects_the_group"],
    ),
    (
        "the pools merge neighbouring tiers, so one top tier has no entry of its own",
        &[
            "exalt_dextral_t1_fire_res",
            "exalt_sinistral_t1_life",
            "group_amulet_skills_leave_the_pool_together",
            "ilvl_68_all_res_top_tier",
        ],
    ),
    (
        "a Lord's mods without a solver family of their own share one entry",
        &["well_lord_with_exactly_3_mods_is_certain", "well_lord_held_group_leaves_3_of_4"],
    ),
];

/// The solver's action for a case, or why it has none.
fn case_action(case: &Case) -> Result<Action, &'static str> {
    let currency = case.action.currency.as_str();
    let perfect = currency.starts_with("Perfect");
    let pick = |any, prefix, suffix| match case.omen_side() {
        None => any,
        Some("prefix") => prefix,
        Some(_) => suffix,
    };
    if currency.ends_with("Exalted Orb") {
        // Whether an Exalt is legal does not depend on its grade, so the Greater one can stand in.
        if case.action.min_modifier_level == 0 && case.expect.legal.is_none() {
            return Err("only Greater and Perfect Exalted Orbs have an action");
        }
        return Ok(action(pick(ACT_EXALT_P, ACT_EXALT_P, ACT_EXALT_S), perfect, -1));
    }
    if currency.ends_with("Chaos Orb") {
        let whittle = case.has_omen("Whittling");
        if case.omen_side().is_none() {
            return Ok(match (whittle, perfect) {
                (false, _) => action(ACT_CHAOS_1C, false, -1),
                (true, false) => action(ACT_WHITTLE_G, false, 1),
                (true, true) => action(ACT_WHITTLE_P, true, -1),
            });
        }
        let kind = if whittle {
            pick(0, ACT_WHITTLE_ERASURE_P, ACT_WHITTLE_ERASURE_S)
        } else {
            pick(0, ACT_ERASURE_P, ACT_ERASURE_S)
        };
        return Ok(action(kind, perfect, if perfect { -1 } else { 1 }));
    }
    if currency == "Orb of Annulment" {
        if case.has_omen("Omen of Light") {
            return Ok(action(ACT_OMEN_LIGHT, false, -1));
        }
        return Ok(action(pick(ACT_ANNUL, ACT_ANNUL_P, ACT_ANNUL_S), false, -1));
    }
    let (p, s) = match currency.split_once(' ').expect("two words").0 {
        "Ancient" => (ACT_ANCIENT_RIB_P, ACT_ANCIENT_RIB_S),
        "Gnawed" => (ACT_GNAWED_RIB_P, ACT_GNAWED_RIB_S),
        _ => (ACT_RIB_P, ACT_RIB_S),
    };
    Ok(action(pick(p, p, s), false, -1))
}

fn run(s: &Setup, act: &Action) -> Vec<(f64, CraftState)> {
    let mut out = Vec::new();
    transitions(&s.st, act, &s.meta, &s.pools, &mut Vec::new(), &mut Vec::new(), &mut out);
    out
}

fn ids<'a>(cases: impl IntoIterator<Item = &'a Case>) -> Vec<&'a str> {
    let mut out: Vec<&str> = cases.into_iter().map(|c| c.id.as_str()).collect();
    out.sort_unstable();
    out
}

fn wanted(case: &Case) -> f64 {
    case.expect.value.expect("case has a probability")
}

fn slice(s: &Setup, side: u8, floor: u8) -> &[PoolEntry] {
    if side == 0 { s.pools.prefix_slice(floor) } else { s.pools.suffix_slice(floor) }
}

fn blocked_mask(s: &Setup, st: &CraftState, side: u8) -> u64 {
    if side == 0 { st.prefix_blocked_mask_for(s.meta.slot_id) } else { st.suffix_blocked_mask() }
}

/// Whether the pools keep the query's lowest tier apart from the tiers below it.
fn tiers_are_separate(golden: &Golden, case: &Case, s: &Setup) -> bool {
    let query = case.query.as_ref().expect("case has a query");
    ["prefix", "suffix"].iter().zip(0u8..).all(|(name, side)| {
        query.groups.iter().filter_map(|g| Some((g, group_id(&s.pools, side, g)?))).all(|(group, gid)| {
            let rows: f64 = golden
                .rows(&case.pool, name)
                .iter()
                .filter(|(g, ilvl, ..)| g == group && (query.min_ilvl..=case.item.item_level).contains(ilvl))
                .map(|(_, _, weight, _)| weight)
                .sum();
            let entries: f64 = slice(s, side, case.action.min_modifier_level)
                .iter()
                .filter(|e| e.group_id == gid && mod_ilvl(e.mod_u64) >= query.min_ilvl)
                .map(|e| e.weight)
                .sum();
            rows == entries
        })
    })
}

fn group_id(pools: &ModPools, side: u8, group: &str) -> Option<u16> {
    let hash = fnv1a_lower_hash(group);
    pools.fam_hash_to_group[side as usize].iter().find(|&&(h, _)| h == hash).map(|&(_, gid)| gid)
}

/// The queried share of the ordinary mods that can roll on `st`, straight from the pools.
fn pool_share(case: &Case, s: &Setup, st: &CraftState, sides: &[u8], catalyst: u16) -> f64 {
    let query = case.query.as_ref().expect("case has a query");
    let (open_p, open_s) = st.open_ps_for(&s.meta);
    let (mut total, mut hit) = (0.0, 0.0);
    for &side in sides {
        if [open_p, open_s][side as usize] == 0 {
            continue;
        }
        let (mask, dead) = (blocked_mask(s, st, side), if side == 0 { FAM_DEAD_P } else { FAM_DEAD_S });
        let (held, n) = s.pools.blocked_group_ids(st, &s.meta, side);
        let wanted: Vec<u16> = query.groups.iter().filter_map(|g| group_id(&s.pools, side, g)).collect();
        for e in slice(s, side, 0) {
            let fam = mod_fam(e.mod_u64);
            if held[..n].contains(&e.group_id) || (fam != dead && mask & (1 << fam) != 0) {
                continue;
            }
            let boosted = e.catalyst_mask & catalyst != 0;
            let weight = if boosted { e.weight * CATALYST_20Q_WEIGHT_MULT } else { e.weight };
            total += weight;
            if wanted.contains(&e.group_id) && mod_ilvl(e.mod_u64) >= query.min_ilvl {
                hit += weight;
            }
        }
    }
    hit / total
}

#[test]
fn golden_items_read_back_exactly() {
    let golden = Golden::load_all().remove(0);
    for case in &golden.cases {
        let s = setup(&golden, case);
        assert_eq!(s.parsed.mods.len(), case.item.mods.len(), "{}", case.id);
        for (m, p) in case.item.mods.iter().zip(&s.parsed.mods) {
            assert_eq!(
                (m.side.as_str(), m.group.as_str(), m.ilvl, m.fractured, m.desecrated),
                (p.side.as_str(), p.family.as_str(), p.ilvl, p.fractured, p.desecrated),
                "{}",
                case.id
            );
        }
    }
}

#[test]
fn golden_illegal_actions_are_not_offered_and_do_nothing() {
    let golden = Golden::load_all().remove(0);
    let mut wrong = Vec::new();
    for case in golden.cases.iter().filter(|c| c.expect.legal == Some(false)) {
        let s = setup(&golden, case);
        let act = case_action(case).expect("illegal cases have an action");
        let mut offered = Vec::new();
        legal_actions_with_pools(&s.st, &s.meta, &SolverPrices::test_fixture(), Some(&s.pools), &mut offered);
        if offered.iter().any(|a| a.kind == act.kind) {
            wrong.push(format!("{}: offered", case.id));
        }
        let out = run(&s, &act);
        if !out.is_empty() {
            wrong.push(format!("{}: {} outcomes", case.id, out.len()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Checks the pools and group rules. Plain Exalted Orbs have no action, and a Chaos Orb's outcomes are
/// cut to the 28 likeliest, so this looks at the pools rather than at [`transitions`].
#[test]
fn golden_added_mods_match_the_pools() {
    let golden = Golden::load_all().remove(0);
    let mut skipped = Vec::new();
    let mut wrong = Vec::new();
    for case in golden.cases.iter().filter(|c| c.event.as_deref() == Some("adds")) {
        let quality = case.item.quality.as_ref();
        if case.has_omen("Greater Exaltation") || quality.is_some_and(|q| q.percent != 20) {
            skipped.push(case);
            continue;
        }
        let s = setup(&golden, case);
        if !tiers_are_separate(&golden, case, &s) {
            skipped.push(case);
            continue;
        }
        let got = if case.action.min_modifier_level > 0 {
            // These two have an action, and each queried tier is the only mod with its token.
            let query = case.query.as_ref().expect("case has a query");
            let side = u8::from(case.omen_side() == Some("suffix"));
            let gid = group_id(&s.pools, side, &query.groups[0]).expect("group is in the pool");
            let is_hit = |tok: u64| {
                let mut same = slice(&s, side, case.action.min_modifier_level).iter().filter(|e| e.mod_u64 == tok).peekable();
                same.peek().is_some() && same.all(|e| e.group_id == gid) && mod_ilvl(tok) >= query.min_ilvl
            };
            run(&s, &case_action(case).expect("graded Exalts have an action"))
                .iter()
                .filter(|(_, o)| o.mods[..o.len as usize].iter().any(|&m| !s.st.mods.contains(&m) && is_hit(m)))
                .map(|(p, _)| p)
                .sum()
        } else if case.action.currency == "Chaos Orb" {
            let OrbOp::Chaos { remove, .. } = decode_orb_op(&case_action(case).expect("Chaos Orbs have an action"), &s.meta)
            else {
                panic!("{}: not a Chaos Orb", case.id)
            };
            let (idx, n, _) = select_remove_indices(&s.st, remove);
            let shares = idx[..n].iter().map(|&i| pool_share(case, &s, &s.st.with_removed(i), &[0, 1], 0));
            shares.sum::<f64>() / n as f64
        } else {
            let sides: &[u8] = match case.omen_side() {
                Some("prefix") => &[0],
                Some(_) => &[1],
                None => &[0, 1],
            };
            let catalyst = quality.map_or(0, |q| {
                CATALYST_SPECS.iter().find(|(_, name)| *name == q.catalyst).expect("catalyst is known").0
            });
            pool_share(case, &s, &s.st, sides, catalyst)
        };
        if (got - wanted(case)).abs() > 1e-12 {
            wrong.push(format!("{}: got {got}, want {}", case.id, wanted(case)));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let mut listed: Vec<&str> = CANNOT_EXPRESS[..3].iter().flat_map(|(_, c)| c.iter().copied()).collect();
    listed.sort_unstable();
    assert_eq!(ids(skipped), listed);
}

#[test]
fn golden_removals_match() {
    let golden = Golden::load_all().remove(0);
    for case in golden.cases.iter().filter(|c| c.event.as_deref() == Some("removes")) {
        let s = setup(&golden, case);
        let act = case_action(case).expect("removals have an action");
        let (OrbOp::Annul { remove } | OrbOp::Chaos { remove, .. }) = decode_orb_op(&act, &s.meta) else {
            panic!("{}: removes nothing", case.id)
        };
        let query = case.query.as_ref().expect("case has a query");
        let queried = |&i: &usize| {
            let (_, hash) = s.meta.root_mod_fam_hashes.iter().find(|(tok, _)| *tok == s.st.mods[i]).expect("held mod");
            query.groups.iter().any(|g| fnv1a_lower_hash(g) == *hash)
        };
        let (idx, n, _) = select_remove_indices(&s.st, remove);
        let hits = idx[..n].iter().filter(|i| queried(i)).count();
        let got = hits as f64 / n as f64;
        assert!((got - wanted(case)).abs() < 1e-12, "{}: got {got}", case.id);
        let total: f64 = run(&s, &act).iter().map(|(p, _)| p).sum();
        assert!((total - 1.0).abs() < 1e-12, "{}: outcomes sum to {total}", case.id);
    }
}

#[test]
fn golden_well_offers_match() {
    let golden = Golden::load_all().remove(0);
    let mut wrong = Vec::new();
    let mut skipped = Vec::new();
    for case in golden.cases.iter().filter(|c| c.event.as_deref() == Some("offers")) {
        let s = setup(&golden, case);
        let query = case.query.as_ref().expect("case has a query");
        let side = u8::from(case.omen_side() == Some("suffix"));
        let lord = case.lord().map(|l| ["Ulaman", "Amanamu", "Kurgal"].iter().position(|x| *x == l).expect("known"));
        let hits: Vec<u64> = match lord {
            None => {
                let gid = group_id(&s.pools, side, &query.groups[0]).expect("group is in the pool");
                slice(&s, side, case.action.min_modifier_level)
                    .iter()
                    .filter(|e| e.group_id == gid)
                    .map(|e| e.mod_u64 | u64::from(FLG_DESEC))
                    .collect()
            }
            Some(l) => {
                let lords = if side == 0 { &s.pools.desec_p_lords } else { &s.pools.desec_s_lords };
                let [only] = lords[l].as_slice() else {
                    skipped.push(case);
                    continue;
                };
                vec![only.mod_u64]
            }
        };
        let (held, n) = s.pools.blocked_group_ids(&s.st, &s.meta, side);
        let mut out = Vec::new();
        // Taking the queried mod whenever it is offered makes its chance the chance of the offer.
        s.pools.unveil_outcomes_with_scorer(
            side,
            blocked_mask(&s, &s.st, side),
            &held[..n],
            &s.meta,
            case.has_omen("Echoes"),
            case.action.min_modifier_level,
            lord,
            |tok| f64::from(u8::from(hits.contains(&tok))),
            &mut out,
        );
        let got: f64 = out.iter().filter(|(_, tok)| hits.contains(tok)).map(|(p, _)| p).sum();
        if (got - wanted(case)).abs() > 1e-12 {
            wrong.push(format!("{}: got {got}, want {}", case.id, wanted(case)));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let mut listed = CANNOT_EXPRESS[3].1.to_vec();
    listed.sort_unstable();
    assert_eq!(ids(skipped), listed);
}

/// After one elemental resistance, the other two are the only ones a second draw can add. Fire, Cold and
/// Lightning share tokens, so the coarse family mask cannot say so: the exact groups must.
#[test]
fn a_held_or_added_mod_blocks_its_own_group() {
    let golden = Golden::load_all().remove(0);
    let elements = ["FireResistance", "ColdResistance", "LightningResistance"];
    let find = |id: &str| golden.cases.iter().find(|c| c.id == id).expect("case exists");
    let share = |s: &Setup, st: &CraftState| {
        let (held, n) = s.pools.blocked_group_ids(st, &s.meta, 1);
        let mut out = Vec::new();
        s.pools.suffix_outcomes_with_groups(35, st.suffix_blocked_mask(), &held[..n], false, &mut out);
        let gids = elements.map(|g| group_id(&s.pools, 1, g).expect("group is in the pool"));
        let is_res = |tok: u64| slice(s, 1, 35).iter().any(|e| e.mod_u64 == tok && gids.contains(&e.group_id));
        out.iter().filter(|(_, tok)| is_res(*tok)).map(|(p, _)| p).sum::<f64>()
    };
    let exact = |held: &[&str]| {
        let rows = golden.rows("Ring", "suffix");
        // A group whose best tier is below the floor keeps that tier.
        let best = |group: &str| rows.iter().filter(|r| r.0 == group && r.1 <= 82).map(|r| r.1).max().unwrap_or(0);
        let open = rows.iter().filter(|(g, ilvl, ..)| {
            (best(g).min(35)..=82).contains(ilvl) && !held.contains(&g.as_str())
        });
        let (mut total, mut hit) = (0.0, 0.0);
        for (group, _, weight, _) in open {
            total += weight;
            hit += if elements.contains(&group.as_str()) { *weight } else { 0.0 };
        }
        hit / total
    };

    let s = setup(&golden, find("exalt_dextral_t1_fire_res"));
    let fire = group_id(&s.pools, 1, "FireResistance").expect("group is in the pool");
    // A token that only Fire has, so the expected answer does not depend on which element rolled.
    let pool = slice(&s, 1, 35);
    let entry = pool
        .iter()
        .find(|e| pool.iter().filter(|o| o.mod_u64 == e.mod_u64).all(|o| o.group_id == fire))
        .expect("Fire has a token of its own");
    let (got, want) = (share(&s, &s.st.with_added(entry.mod_u64)), exact(&elements[..1]));
    let after_adding = (got, want);

    let s = setup(&golden, find("exalt_full_item_is_illegal"));
    let strength = (0..s.st.len as usize).find(|&i| mod_ilvl(s.st.mods[i]) == 74).expect("holds Strength");
    let (got, want) = (share(&s, &s.st.with_removed(strength)), exact(&elements[..2]));
    let ok = |(got, want): (f64, f64)| (got - want).abs() < 1e-12;
    assert!(
        ok(after_adding) && ok((got, want)),
        "(got, want) after adding Fire {after_adding:?}, holding equal Fire and Cold {:?}",
        (got, want)
    );
}
