//! Regression suite for PoE2 1.0 `Transmute -> Augment -> (if bad: Orb of Alchemy)` crafting
//! fidelity on single-tier bases (Jewels) and tiered gear bases:
//! - Bug 1: Stratified exact without-replacement `evaluate_alchemy_move` (`pool_eval/alchemy.rs`)
//!   giving `Orb of Alchemy` apples-to-apples chase-mod resolution vs `Regal` while keeping
//!   `sum(prob) == 1.0` and `NormalBase` `!is_hit` no-arbitrage protection.
//! - Bug 2: Data-driven Family-Retention orb-grade selection (`moves/magic_grades.rs`) emitting
//!   plain `Orb of Transmutation` / `Orb of Augmentation` / `Regal Orb` / `Exalted Orb` on
//!   single-tier pools (`ilvl 1` Jewels) while preserving `Greater`/`Perfect` grades on tiered gear.
//! - Bug 3: Skip no-op `Omen of Sinistral / Dextral Alchemy` (`3P/1S` / `1P/3S`) on `2P/2S` items.
//! - Bug 4: End-to-end depth-4 Bellman Policy Iteration discovering
//!   `Transmute -> Augment -> (Hit: Regal; Miss: Orb of Alchemy)` on `Normal Sapphire Jewel`.

use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};
use poe2_merchant::craft_advisor::eval::{
    BellmanContext, collect_unique_outcome_texts, compute_policy_continuations,
    score_candidates_with_policy_and_cycles,
};
use poe2_merchant::craft_advisor::moves::{
    MoveGenMode, generate_candidate_moves_with_mode, generate_candidate_moves_with_model,
};
use poe2_merchant::local_model::{LocalFactorModel, ModelOverridesFile};
use poe2_merchant::v3_pricer::{V3PriceSource, V3PriceVerdict};

fn sapphire_jewel_and_ring_pdb() -> Result<Poe2Db, String> {
    let raw = r#"{
      "Sapphire Jewel": {
        "prefix": [
          {"family":"MaxEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(10—15)% increased maximum Energy Shield","name":"Shimmering"}
          ]},
          {"family":"SpellDamage","tags":["caster","damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Spell Damage","name":"Runic"}
          ]},
          {"family":"MinionDamage","tags":["minion","damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"Minions deal (8—12)% increased Damage","name":"Commander's"}
          ]},
          {"family":"ElementalDamage","tags":["elemental","damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Elemental Damage","name":"Prismatic"}
          ]},
          {"family":"ColdDamage","tags":["cold","damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Cold Damage","name":"Glacial"}
          ]},
          {"family":"AilmentMag","tags":["ailment"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Magnitude of Ailments you inflict","name":"Noxious"}
          ]},
          {"family":"CurseDuration","tags":["curse"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Curse Duration","name":"Hexing"}
          ]},
          {"family":"DaggerDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Daggers","name":"Stabbing"}
          ]},
          {"family":"WandDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Wands","name":"Wanding"}
          ]},
          {"family":"TrapDamage","tags":["damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Trap Damage","name":"Snaring"}
          ]},
          {"family":"BowDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Bows","name":"Fletching"}
          ]},
          {"family":"MaceDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Maces","name":"Crushing"}
          ]},
          {"family":"AxeDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Axes","name":"Cleaving"}
          ]},
          {"family":"SwordDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Swords","name":"Slashing"}
          ]},
          {"family":"SpearDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Spears","name":"Piercing"}
          ]},
          {"family":"CrossbowDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Crossbows","name":"Bolting"}
          ]},
          {"family":"FlailDamage","tags":["attack"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Damage with Flails","name":"Swinging"}
          ]},
          {"family":"TotemDamage","tags":["damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Totem Damage","name":"Carving"}
          ]},
          {"family":"WarcrySpeed","tags":["speed"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Warcry Speed","name":"Shouting"}
          ]},
          {"family":"ThornsDamage","tags":["damage"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Thorns Damage","name":"Spiked"}
          ]}
        ],
        "suffix": [
          {"family":"MinionCritMulti","tags":["minion","critical"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"Minions have (15—25)% increased Critical Damage Bonus","name":"of Ferocity"}
          ]},
          {"family":"MinionSpeed","tags":["minion","speed"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"Minions have (2—4)% increased Attack and Cast Speed","name":"of Haste"}
          ]},
          {"family":"CritMulti","tags":["critical"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(12—18)% increased Critical Damage Bonus","name":"of Ruin"}
          ]},
          {"family":"ManaOnKill","tags":["mana"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"Recover 1% of maximum Mana on Kill","name":"of Siphoning"}
          ]},
          {"family":"LightRadius","tags":[],"tiers":[
            {"ilvl":1,"weight":1000,"str":"5% increased Light Radius","name":"of Radiance"}
          ]},
          {"family":"CurseActivation","tags":["curse"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(6—10)% faster Curse Activation","name":"of Hexes"}
          ]},
          {"family":"FreezeBuildup","tags":["cold"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(10—20)% increased Freeze Buildup with Quarterstaves","name":"of Frost"}
          ]},
          {"family":"IgniteMag","tags":["fire"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Ignite Magnitude","name":"of Embers"}
          ]},
          {"family":"ShockChance","tags":["lightning"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(10—15)% increased chance to Shock","name":"of Sparks"}
          ]},
          {"family":"BleedDuration","tags":["physical"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Bleeding Duration","name":"of Wounding"}
          ]},
          {"family":"PoisonDuration","tags":["chaos"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Poison Duration","name":"of Venom"}
          ]},
          {"family":"StunDuration","tags":["physical"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Stun Duration","name":"of Impact"}
          ]},
          {"family":"ChillDuration","tags":["cold"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Chill Duration","name":"of Rime"}
          ]},
          {"family":"ShockDuration","tags":["lightning"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Shock Duration","name":"of Static"}
          ]},
          {"family":"IgniteDuration","tags":["fire"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Ignite Duration","name":"of Cinders"}
          ]},
          {"family":"BlindEffect","tags":[],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Blind Effect","name":"of Blinding"}
          ]},
          {"family":"KnockbackDist","tags":[],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Knockback Distance","name":"of Pushing"}
          ]},
          {"family":"PinBuildup","tags":[],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Pin Buildup","name":"of Pinning"}
          ]},
          {"family":"ElectrocuteBuildup","tags":["lightning"],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Electrocute Buildup","name":"of Arcing"}
          ]},
          {"family":"DazeBuildup","tags":[],"tiers":[
            {"ilvl":1,"weight":1000,"str":"(8—12)% increased Daze Buildup","name":"of Dazing"}
          ]}
        ]
      },
      "Ring": {
        "prefix": [
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":600,"str":"+(80—89) to maximum Life","name":"Athlete's"},
            {"ilvl":30,"weight":1000,"str":"+(40—49) to maximum Life","name":"Hale"},
            {"ilvl":1,"weight":1000,"str":"+(10—19) to maximum Life","name":"Healthy"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(70—85) to maximum Mana","name":"Sapphire"},
            {"ilvl":10,"weight":1500,"str":"+(15—25) to maximum Mana","name":"Beryl"}
          ]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Volcano"},
            {"ilvl":20,"weight":1000,"str":"+(15—20)% to Fire Resistance","name":"of the Hearth"}
          ]},
          {"family":"LightRadius","tags":[],"tiers":[
            {"ilvl":1,"weight":2000,"str":"10% increased Light Radius","name":"of Radiance"}
          ]}
        ]
      }
    }"#;
    Poe2Db::load_from_str(raw)
}

fn jewel_overrides() -> ModelOverridesFile {
    let mut ov = ModelOverridesFile::default();
    let entries = [
        ("#% increased maximum Energy Shield", 6.0),
        ("#% increased Spell Damage", 5.5),
        ("Minions deal #% increased Damage", 5.0),
        ("#% increased Elemental Damage", 4.5),
        ("Minions have #% increased Critical Damage Bonus", 8.0),
        ("Minions have #% increased Attack and Cast Speed", 7.0),
        ("#% increased Critical Damage Bonus", 4.0),
        ("Recover #% of maximum Mana on Kill", 3.0),
    ];
    let slot_map = ov
        .mod_mult_overrides
        .entry("Sapphire Jewel".to_string())
        .or_default();
    for (pat, mult) in entries {
        slot_map.insert(pat.to_string(), mult);
    }
    ov
}

/// Deterministic jewel valuation oracle matching PoE2 market reality:
/// - Magic jewels sell for base price (~0.002d) until Regaled/Alched into Rare.
/// - Rare jewels carrying chase mods scale sharply (0.55d - 2.40d).
/// - Rare jewels with only filler mods sell for ~0.03d.
fn jewel_price_oracle(texts: &[&str]) -> Vec<Option<f64>> {
    let chase_p = [
        "maximum energy shield",
        "spell damage",
        "minions deal",
        "elemental damage",
    ];
    let chase_s = [
        "critical damage bonus",
        "attack and cast speed",
        "mana on kill",
    ];
    texts
        .iter()
        .map(|txt| {
            let low = txt.to_ascii_lowercase();
            if low.contains("rarity: normal") || low.contains("rarity: magic") {
                return Some(0.002);
            }
            let p_hits = chase_p.iter().filter(|k| low.contains(**k)).count();
            let s_hits = chase_s.iter().filter(|k| low.contains(**k)).count();
            let val = match (p_hits, s_hits) {
                (0, 0) => 0.03,
                (1, 0) => 0.22,
                (0, 1) => 0.25,
                (2, 0) => 0.80,
                (0, 2) => 0.90,
                _ => 1.80,
            };
            Some(val)
        })
        .collect()
}

fn make_verdict(fair_div: f64, source: V3PriceSource) -> V3PriceVerdict {
    V3PriceVerdict {
        fair_div,
        fast_div: fair_div * 0.9,
        as_is_ml_div: fair_div,
        source,
        ..V3PriceVerdict::default()
    }
}

#[test]
fn bug2_and_bug3_single_tier_jewel_uses_plain_orbs_and_skips_bogus_alchemy_omens()
-> Result<(), String> {
    let pdb = sapphire_jewel_and_ring_pdb()?;
    let mut prices = SolverPrices::test_fixture();
    prices.insert("Omen of Sinistral Alchemy", 1.50);
    prices.insert("Omen of Dextral Alchemy", 1.50);
    let model = LocalFactorModel::default();
    let ov = jewel_overrides();
    let verdict = make_verdict(0.002, V3PriceSource::LocalModel);

    // 1. Normal Sapphire Jewel i80: plain Orb of Transmutation ONLY (no Greater/Perfect) +
    //    Orb of Alchemy ONLY (no 3P/1S Sinistral or 1P/3S Dextral Alchemy on 2P/2S Jewel!).
    let normal_jewel = "Item Class: Jewels\nRarity: Normal\nSapphire Jewel\n--------\nItem Level: 80\n";
    let p_norm = parse_poe2_item(normal_jewel, &pdb)?;
    let (m_norm, _) =
        generate_candidate_moves_with_model(&p_norm, normal_jewel, &pdb, &prices, &verdict, &model, &ov);
    let norm_ids: Vec<&str> = m_norm.iter().map(|m| m.move_id.as_str()).collect();
    let trans = m_norm
        .iter()
        .find(|m| m.move_id == "magic_transmute")
        .ok_or_else(|| format!("plain Transmute missing: {norm_ids:?}"))?;
    assert!(
        trans.action_label.starts_with("Orb of Transmutation"),
        "single-tier Jewel must use plain Orb of Transmutation, got: {}",
        trans.action_label
    );
    assert!(!norm_ids.contains(&"magic_transmute_greater"), "must skip Greater Transmute on Jewel");
    assert!(!norm_ids.contains(&"magic_transmute_perfect"), "must skip Perfect Transmute on Jewel");
    assert!(norm_ids.contains(&"magic_alchemy"), "must emit Orb of Alchemy");
    assert!(
        !norm_ids.contains(&"magic_alchemy_sinistral") && !norm_ids.contains(&"magic_alchemy_dextral"),
        "2P/2S Jewel must NEVER emit Sinistral/Dextral Alchemy omens: {norm_ids:?}"
    );

    // 2. Magic 1-mod Sapphire Jewel i80: plain Orb of Augmentation + plain Regal Orb.
    let magic_1 = "Item Class: Jewels\nRarity: Magic\nSapphire Jewel\n--------\nItem Level: 80\n--------\n10% increased Curse Duration\n";
    let p_m1 = parse_poe2_item(magic_1, &pdb)?;
    let (m_m1, _) =
        generate_candidate_moves_with_model(&p_m1, magic_1, &pdb, &prices, &verdict, &model, &ov);
    let aug = m_m1
        .iter()
        .find(|m| m.move_id == "magic_augment")
        .ok_or_else(|| "plain Augment missing".to_string())?;
    assert!(
        aug.action_label.starts_with("Orb of Augmentation"),
        "single-tier Jewel must use plain Orb of Augmentation, got: {}",
        aug.action_label
    );
    assert!(!m_m1.iter().any(|m| m.move_id == "magic_augment_greater"));
    let regal = m_m1
        .iter()
        .find(|m| m.move_id == "magic_regal")
        .ok_or_else(|| "plain Regal missing".to_string())?;
    assert!(
        regal.action_label.starts_with("Regal Orb"),
        "single-tier Jewel must use plain Regal Orb, got: {}",
        regal.action_label
    );
    assert!(!m_m1.iter().any(|m| m.move_id == "magic_regal_greater"));

    // 3. Rare 2-mod Sapphire Jewel i80: plain Exalted Orb (no Greater/Perfect Exalted Orb).
    let rare_2 = "Item Class: Jewels\nRarity: Rare\nTest Jewel\nSapphire Jewel\n--------\nItem Level: 80\n--------\n15% increased maximum Energy Shield\n5% increased Light Radius\n";
    let p_r2 = parse_poe2_item(rare_2, &pdb)?;
    let (m_r2, _) =
        generate_candidate_moves_with_model(&p_r2, rare_2, &pdb, &prices, &verdict, &model, &ov);
    let exalt_p = m_r2
        .iter()
        .find(|m| m.move_id == "exalt_open_p")
        .ok_or_else(|| "plain Exalt P missing".to_string())?;
    assert!(
        exalt_p.action_label.contains("Exalted Orb") && !exalt_p.action_label.contains("Greater Exalted"),
        "single-tier Jewel must use plain Exalted Orb, got: {}",
        exalt_p.action_label
    );
    assert!(!m_r2.iter().any(|m| m.move_id == "perfect_exalt_open_p"));

    // 4. Multi-tier Normal Gold Ring i82: MUST keep Greater/Perfect orbs AND 3P/1S + 1P/3S Alchemy omens!
    let normal_ring = "Item Class: Rings\nRarity: Normal\nGold Ring\n--------\nItem Level: 82\n";
    let p_ring = parse_poe2_item(normal_ring, &pdb)?;
    let (m_ring, _) =
        generate_candidate_moves_with_model(&p_ring, normal_ring, &pdb, &prices, &verdict, &model, &ov);
    let ring_ids: Vec<&str> = m_ring.iter().map(|m| m.move_id.as_str()).collect();
    assert!(ring_ids.contains(&"magic_transmute") && ring_ids.contains(&"magic_transmute_greater"));
    assert!(
        ring_ids.contains(&"magic_alchemy_sinistral") && ring_ids.contains(&"magic_alchemy_dextral"),
        "3P/3S Ring must keep Sinistral/Dextral Alchemy omens when priced: {ring_ids:?}"
    );

    // 5. SolverPrices fallback for Exalted Orb: resolves from ex_per_div on live books, None on empty.
    let empty_pr = SolverPrices::empty(20.0, 200.0);
    assert_eq!(empty_pr.price_chaos("Exalted Orb"), None);
    let non_empty = SolverPrices::empty(20.0, 200.0).with_price("Orb of Alchemy", 0.10);
    let ex_div = non_empty
        .price_div("Exalted Orb")
        .ok_or_else(|| "Exalted Orb fallback missing".to_string())?;
    assert!((ex_div - 1.0 / 200.0).abs() < 1e-9);
    Ok(())
}

#[test]
fn bug1_stratified_alchemy_sums_to_one_and_dominates_regal_on_2mod_bad_jewel()
-> Result<(), String> {
    let pdb = sapphire_jewel_and_ring_pdb()?;
    let prices = SolverPrices::test_fixture();
    let model = LocalFactorModel::default();
    let ov = jewel_overrides();
    let verdict = make_verdict(0.002, V3PriceSource::LocalModel);

    let magic_2_bad = "Item Class: Jewels\nRarity: Magic\nSapphire Jewel\n--------\nItem Level: 80\n--------\n10% increased Curse Duration\n5% increased Light Radius\n";
    let parsed = parse_poe2_item(magic_2_bad, &pdb)?;
    let (cands, _) = generate_candidate_moves_with_mode(
        &parsed, magic_2_bad, &pdb, &prices, &verdict, &model, &ov, MoveGenMode::Full,
    );

    let alch = cands
        .iter()
        .find(|m| m.move_id == "magic_alchemy")
        .ok_or_else(|| "magic_alchemy missing".to_string())?;
    let prob_sum: f64 = alch.outcomes.iter().map(|o| o.prob).sum();
    assert!(
        (prob_sum - 1.0).abs() < 1e-3,
        "stratified Alchemy outcome probabilities must sum strictly to 1.0, got {prob_sum}"
    );
    assert!(
        alch.outcomes.len() >= 5 && alch.outcomes.len() <= 12,
        "stratified Alchemy should emit 5..=12 outcomes (double-hit + P/S chases + Mid + Miss), got {}",
        alch.outcomes.len()
    );
    assert!(
        alch.outcomes.iter().any(|o| !o.is_hit && (o.label.starts_with("Mid") || o.label.starts_with("Miss"))),
        "stratified Alchemy must preserve !is_hit on Mid/Miss for NormalBase no-arbitrage safety"
    );

    let collected = collect_unique_outcome_texts(&cands, 96);
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch = jewel_price_oracle(&refs);
    let bellman = BellmanContext {
        root_item_text: magic_2_bad,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &ov,
        depth: 4,
    };
    let policy = compute_policy_continuations(
        &cands, &verdict, 0.01, &collected, &batch, &bellman, jewel_price_oracle,
    );
    let (ranked, _) = score_candidates_with_policy_and_cycles(
        &cands, &verdict, 0.01, &collected, &batch, &policy, true,
    );

    let alch_ranked = ranked
        .iter()
        .find(|m| m.move_id == "magic_alchemy")
        .ok_or_else(|| "ranked alch missing".to_string())?;
    let regal_ranked = ranked
        .iter()
        .find(|m| m.move_id == "magic_regal")
        .ok_or_else(|| "ranked regal missing".to_string())?;
    assert!(
        alch_ranked.ev_div > regal_ranked.ev_div,
        "On 2-mod BAD Sapphire Jewel, 4-mod Orb of Alchemy ({:.4}d) MUST beat 1-draw Regal ({:.4}d)!\nALCH={:?}\nREGAL={:?}",
        alch_ranked.ev_div,
        regal_ranked.ev_div,
        alch_ranked.outcomes.iter().map(|o| (o.prob, o.value_div, &o.label)).collect::<Vec<_>>(),
        regal_ranked.outcomes.iter().map(|o| (o.prob, o.value_div, &o.label)).collect::<Vec<_>>(),
    );
    assert_eq!(ranked[0].move_id, "magic_alchemy");
    Ok(())
}

#[test]
fn bug4_normal_and_1mod_sapphire_jewel_discover_transmute_augment_regal_or_alchemy_chain()
-> Result<(), String> {
    let pdb = sapphire_jewel_and_ring_pdb()?;
    let prices = SolverPrices::test_fixture();
    let model = LocalFactorModel::default();
    let ov = jewel_overrides();
    let verdict = make_verdict(0.002, V3PriceSource::LocalModel);

    // 1. Magic 1-mod BAD Sapphire Jewel: plain Orb of Augmentation is #1, chaining
    //    chase hits -> Regal and misses -> Orb of Alchemy.
    let magic_1_bad = "Item Class: Jewels\nRarity: Magic\nSapphire Jewel\n--------\nItem Level: 80\n--------\n10% increased Curse Duration\n";
    let p_m1 = parse_poe2_item(magic_1_bad, &pdb)?;
    let (c1, _) = generate_candidate_moves_with_mode(
        &p_m1, magic_1_bad, &pdb, &prices, &verdict, &model, &ov, MoveGenMode::Full,
    );
    let col1 = collect_unique_outcome_texts(&c1, 96);
    let refs1: Vec<&str> = col1.unique_texts.iter().map(String::as_str).collect();
    let batch1 = jewel_price_oracle(&refs1);
    let bell1 = BellmanContext {
        root_item_text: magic_1_bad,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &ov,
        depth: 4,
    };
    let pol1 = compute_policy_continuations(&c1, &verdict, 0.01, &col1, &batch1, &bell1, jewel_price_oracle);
    let (ranked1, _) = score_candidates_with_policy_and_cycles(&c1, &verdict, 0.01, &col1, &batch1, &pol1, true);
    assert_eq!(ranked1[0].move_id, "magic_augment", "1-mod BAD Jewel must pick plain Augment: {:?}", ranked1[0].short_name);
    let has_regal_hit = ranked1[0].outcomes.iter().any(|o| o.label.contains("-> Regal"));
    let has_alch_miss = ranked1[0].outcomes.iter().any(|o| o.label.contains("-> Orb of Alchemy"));
    assert!(
        has_regal_hit && has_alch_miss,
        "1-mod BAD Jewel Augment must chain hits -> Regal AND misses -> Orb of Alchemy: {:?}",
        ranked1[0].outcomes.iter().map(|o| &o.label).collect::<Vec<_>>()
    );

    // 2. Normal Sapphire Jewel: plain Orb of Transmutation is #1, chaining 1-mod outcomes into
    //    Augment -> (Regal on hit, Orb of Alchemy on miss).
    let normal = "Item Class: Jewels\nRarity: Normal\nSapphire Jewel\n--------\nItem Level: 80\n";
    let p_n = parse_poe2_item(normal, &pdb)?;
    let (cn, _) = generate_candidate_moves_with_mode(
        &p_n, normal, &pdb, &prices, &verdict, &model, &ov, MoveGenMode::Full,
    );
    let coln = collect_unique_outcome_texts(&cn, 96);
    let refsn: Vec<&str> = coln.unique_texts.iter().map(String::as_str).collect();
    let batchn = jewel_price_oracle(&refsn);
    let belln = BellmanContext {
        root_item_text: normal,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &ov,
        depth: 4,
    };
    let poln = compute_policy_continuations(&cn, &verdict, 0.01, &coln, &batchn, &belln, jewel_price_oracle);
    let (rankedn, _) = score_candidates_with_policy_and_cycles(&cn, &verdict, 0.01, &coln, &batchn, &poln, true);
    assert_eq!(rankedn[0].move_id, "magic_transmute", "Normal Jewel must pick plain Transmute");
    let has_aug_chain = rankedn[0].outcomes.iter().any(|o| o.label.contains("-> Augment"));
    assert!(
        has_aug_chain,
        "Normal Jewel Transmute must chain 1-mod Magic outcomes through Augment: {:?}",
        rankedn[0].outcomes.iter().map(|o| &o.label).collect::<Vec<_>>()
    );
    Ok(())
}
