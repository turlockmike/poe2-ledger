//! Loader for the `crafting_golden_v*.json` files: crafting questions with exact answers, worked out from
//! mod data by the `poe2-craftsim` project without using any crafting engine. Vendored unchanged from its
//! `tests/golden`; its README there describes the format. The files are hash-checked, never edited here.
//!
//! Shared by the tests of `poe2-craft-solver`, `poe2-craft-sim` and `poe2-merchant`.
#![allow(dead_code)]

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

const FILES: [(&str, &str); 2] = [
    (
        include_str!("crafting_golden_v1.json"),
        "5228bdeb5a4e0b69708ad053d1eb1094e14293f234969a89b9b1ef1ea6e84bee",
    ),
    (
        include_str!("crafting_golden_v2.json"),
        "64abdde8f2f9c3eae37ad9d578ff9bccfd1bbefca1b0d1232e86d383a169e0f9",
    ),
];

#[derive(Deserialize)]
pub struct Golden {
    pools: BTreeMap<String, Value>,
    pub cases: Vec<Case>,
}

#[derive(Deserialize)]
pub struct Case {
    pub id: String,
    pub pool: String,
    pub item: Item,
    pub action: Action,
    pub event: Option<String>,
    pub query: Option<Query>,
    pub expect: Expect,
}

#[derive(Deserialize)]
pub struct Item {
    pub base: String,
    pub rarity: String,
    pub item_level: u8,
    pub corrupted: bool,
    pub quality: Option<Quality>,
    pub mods: Vec<HeldMod>,
}

#[derive(Deserialize)]
pub struct Quality {
    pub catalyst: String,
    pub percent: u8,
}

#[derive(Deserialize)]
pub struct HeldMod {
    pub side: String,
    pub group: String,
    pub ilvl: u8,
    pub text: String,
    pub fractured: bool,
    pub desecrated: bool,
}

#[derive(Deserialize)]
pub struct Action {
    pub currency: String,
    pub omens: Vec<String>,
    pub min_modifier_level: u8,
}

#[derive(Deserialize)]
pub struct Query {
    pub groups: Vec<String>,
    #[serde(default)]
    pub min_ilvl: u8,
    #[serde(default)]
    pub text_contains: String,
}

#[derive(Deserialize)]
pub struct Expect {
    pub value: Option<f64>,
    pub legal: Option<bool>,
}

/// A slot with 4 Desecrated-only suffixes, `D1` to `D4`, and 4 ordinary ones, all in groups of their own.
/// From item level 65 a bone offers 1 Desecrated-only mod plus 8% of one on each other choice, so `D1` is
/// offered (1 + 2 x 0.08) / 4 of the time.
pub const FOUR_DESECRATED_ONLY: (&str, f64) = (
    r#"{"Belt": {
        "prefix": [],
        "suffix": [{"family": "O1", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(5—8) to Strength"}]},
                   {"family": "O2", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(5—8) to Dexterity"}]},
                   {"family": "O3", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(5—8) to Intelligence"}]},
                   {"family": "O4", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(6—10)% to Fire Resistance"}]}],
        "desecrated_suffix": [
            {"family": "D1", "lord": "of Ulaman", "ilvl": 65, "weight": 1, "weight_known": false, "str": "(1—2)% increased One"},
            {"family": "D2", "lord": "of Kurgal", "ilvl": 65, "weight": 1, "weight_known": false, "str": "(1—2)% increased Two"},
            {"family": "D3", "lord": "of Amanamu", "ilvl": 65, "weight": 1, "weight_known": false, "str": "(1—2)% increased Three"},
            {"family": "D4", "lord": "of Ulaman", "ilvl": 65, "weight": 1, "weight_known": false, "str": "(1—2)% increased Four"}]
    }}"#,
    0.29,
);

impl Golden {
    /// Every golden file. Each has its own copy of the pools its cases use.
    pub fn load_all() -> Vec<Self> {
        FILES
            .iter()
            .map(|(json, sha256)| {
                let hash: String = Sha256::digest(json).iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(hash, *sha256, "a vendored golden file was changed");
                serde_json::from_str(json).expect("golden file parses")
            })
            .collect()
    }

    /// The case's item as the game's Ctrl+Alt+C text.
    pub fn item_text(&self, case: &Case) -> String {
        let item = &case.item;
        let (class, stats) = match case.pool.as_str() {
            "Ring" => ("Rings", ""),
            "Amulet" => ("Amulets", ""),
            "Belt" => ("Belts", ""),
            "Quiver" => ("Quivers", ""),
            "Boots (INT)" => ("Boots", "Energy Shield: 30\n--------\n"),
            other => panic!("no clipboard class for {other}"),
        };
        let name = match item.rarity.as_str() {
            "rare" => "Rarity: Rare\nGolden Case",
            "normal" => "Rarity: Normal",
            other => panic!("no clipboard header for {other}"),
        };
        let mut text = format!(
            "Item Class: {class}\n{name}\n{}\n--------\n{stats}Item Level: {}\n--------\n",
            item.base, item.item_level
        );
        for m in &item.mods {
            let kind = match (m.fractured, m.desecrated) {
                (true, _) => "Fractured ",
                (_, true) => "Desecrated ",
                _ => "",
            };
            let side = if m.side == "prefix" { "Prefix" } else { "Suffix" };
            let tier = self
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
        text
    }

    /// The slot's mod data as a one-slot `poe2db_1_0.json` document.
    pub fn pool_json(&self, slot: &str) -> String {
        serde_json::json!({ slot: self.pools[slot] }).to_string()
    }

    /// Every ordinary `(group, ilvl, weight, text)` row on one side of a slot.
    pub fn rows(&self, slot: &str, side: &str) -> Vec<(String, u8, f64, String)> {
        let text = |v: &Value, k: &str| v[k].as_str().expect("string field").to_string();
        let mut out = Vec::new();
        for group in self.pools[slot][side].as_array().expect("side") {
            for t in group["tiers"].as_array().expect("tiers") {
                let ilvl = t["ilvl"].as_u64().expect("ilvl") as u8;
                let weight = t["weight"].as_f64().expect("weight");
                out.push((text(group, "family"), ilvl, weight, text(t, "str")));
            }
        }
        out
    }
}

impl Case {
    pub fn has_omen(&self, name: &str) -> bool {
        self.action.omens.iter().any(|o| o.contains(name))
    }

    /// The side a Sinistral or Dextral omen picks.
    pub fn omen_side(&self) -> Option<&'static str> {
        if self.has_omen("Sinistral") {
            Some("prefix")
        } else if self.has_omen("Dextral") {
            Some("suffix")
        } else {
            None
        }
    }

    pub fn held(&self, side: &str) -> usize {
        self.item.mods.iter().filter(|m| m.side == side).count()
    }

    pub fn lord(&self) -> Option<&'static str> {
        [("Sovereign", "Ulaman"), ("Liege", "Amanamu"), ("Blackblooded", "Kurgal")]
            .into_iter()
            .find_map(|(omen, lord)| self.has_omen(omen).then_some(lord))
    }
}

impl Query {
    pub fn matches(&self, group: &str, ilvl: u8, text: &str) -> bool {
        self.groups.iter().any(|g| g == group) && ilvl >= self.min_ilvl && text.contains(&self.text_contains)
    }
}
