//! Loader for `crafting_golden_v1.json`: crafting questions with exact answers, worked out from mod
//! data by the `poe2-craftsim` project without using any crafting engine. Vendored unchanged from its
//! `tests/golden`; its README there describes the format. The file is hash-checked, never edited here.
//!
//! Shared by the tests of `poe2-craft-solver` and `poe2-craft-sim`.
#![allow(dead_code)]

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

const JSON: &str = include_str!("crafting_golden_v1.json");
const SHA256: &str = "5228bdeb5a4e0b69708ad053d1eb1094e14293f234969a89b9b1ef1ea6e84bee";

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

impl Golden {
    pub fn load() -> Self {
        let hash: String = Sha256::digest(JSON).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hash, SHA256, "the vendored golden file was changed");
        serde_json::from_str(JSON).expect("golden file parses")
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
