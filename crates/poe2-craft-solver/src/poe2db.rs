//! Pure-Rust `poe2db_1_0.json` loader, modifier metadata lookup, and exact PoE2 1.0 weighted pool builder.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parser::{
    classify_universal_mod, extract_midpoint_int, flat_es_by_tier, hyb_es_by_tier, pct_es_by_tier,
};
use crate::solver::{ModPools, PoolEntry};
use crate::state::*;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModTier {
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default = "default_true")]
    pub weight_known: bool,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModFamily {
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tiers: Vec<ModTier>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SlotModDb {
    #[serde(default)]
    pub prefix: Vec<ModFamily>,
    #[serde(default)]
    pub suffix: Vec<ModFamily>,
}

#[derive(Clone, Debug)]
pub struct PooledTier {
    pub family: String,
    pub tier: u8,
    pub ilvl: u8,
    pub weight: u32,
    pub text: String,
    pub name: String,
}

/// In-memory `poe2db_1_0.json` modifier database across all 54 equipable PoE2 1.0 slots.
#[derive(Clone, Debug, Default)]
pub struct Poe2Db {
    slots: HashMap<String, SlotModDb>,
}

impl Poe2Db {
    pub fn empty() -> Self {
        Self {
            slots: HashMap::new(),
        }
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
        Self::load_from_str(&raw)
    }

    pub fn load_from_str(json_str: &str) -> Result<Self, String> {
        let top: HashMap<String, serde_json::Value> =
            serde_json::from_str(json_str).map_err(|e| format!("parse poe2db json: {e}"))?;
        let mut slots = HashMap::with_capacity(top.len());
        for (k, v) in top {
            if k == "_meta" || !v.is_object() {
                continue;
            }
            if let Ok(slot_db) = serde_json::from_value::<SlotModDb>(v) {
                slots.insert(k, slot_db);
            }
        }
        Ok(Self { slots })
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Return `(family, ilvl)` from `poe2db_1_0.json` for a parsed modifier (matching `craft_advisor.py::_lookup_mod_meta`).
    pub fn lookup_mod_meta(
        &self,
        slot_key: &str,
        side: &str,
        name: &str,
        text: &str,
    ) -> (String, u8) {
        let low = text.to_ascii_lowercase();
        if low.contains("effect of socketed augment") {
            return ("EssenceOfHorror".to_string(), 1);
        }
        if let Some(slot) = self.slots.get(slot_key) {
            let fams = if side == "prefix" {
                &slot.prefix
            } else {
                &slot.suffix
            };
            if !name.is_empty() {
                for fam in fams {
                    for t in &fam.tiers {
                        if t.name.eq_ignore_ascii_case(name) {
                            return (fam.family.clone(), t.ilvl);
                        }
                    }
                }
            }
        }
        // Fallback text heuristics matching craft_advisor.py
        if low.contains("movement speed") {
            return (
                "MovementVelocity".to_string(),
                if low.contains("35%") { 82 } else { 65 },
            );
        }
        if low.contains("to maximum energy shield") && !low.contains("increased") {
            return ("BaseLocalDefences".to_string(), 54);
        }
        if low.contains("increased energy shield")
            && !low.contains("recharge")
            && !low.contains("stun")
            && !low.contains("life")
            && !low.contains("mana")
        {
            return ("DefencesPercent".to_string(), 60);
        }
        if low.contains("increased energy shield") && low.contains("stun threshold") {
            return ("DefencesPercentAndStunThreshold".to_string(), 74);
        }
        if low.contains("increased energy shield") && low.contains("maximum life") {
            return ("BaseLocalDefencesAndLife".to_string(), 78);
        }
        if low.contains("increased energy shield") && low.contains("maximum mana") {
            return ("BaseLocalDefencesAndMana".to_string(), 78);
        }
        if low.contains("to maximum life") && !low.contains("increased") {
            return ("IncreasedLife".to_string(), 60);
        }
        if low.contains("to maximum mana") && !low.contains("increased") {
            return ("IncreasedMana".to_string(), 60);
        }
        (String::new(), 0)
    }

    /// Exact PoE2 1.0 weighted pool with Minimum Modifier Level + family retention + unknown-weight guard.
    pub fn build_mod_pool(
        &self,
        slot_key: &str,
        side: &str,
        min_ilvl: u8,
        max_ilvl: u8,
        blocked: &HashSet<String>,
    ) -> (Vec<PooledTier>, usize) {
        let Some(slot) = self.slots.get(slot_key) else {
            return (Vec::new(), 0);
        };
        let fams = if side == "prefix" {
            &slot.prefix
        } else {
            &slot.suffix
        };
        let mut out: Vec<PooledTier> = Vec::new();
        let mut unk = 0usize;

        for fam in fams {
            if blocked.contains(&fam.family) {
                continue;
            }
            let mut all_sorted: Vec<&ModTier> = fam.tiers.iter().collect();
            all_sorted.sort_by_key(|b| std::cmp::Reverse(b.ilvl));
            let tiered: Vec<(u8, &ModTier)> = all_sorted
                .into_iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    if t.ilvl <= max_ilvl {
                        Some(((i + 1).min(15) as u8, t))
                    } else {
                        None
                    }
                })
                .collect();
            if tiered.is_empty() {
                continue;
            }
            let mut kept: Vec<(u8, &ModTier)> = tiered
                .iter()
                .copied()
                .filter(|(_, t)| t.ilvl >= min_ilvl)
                .collect();
            if kept.is_empty() {
                kept.push(tiered[0]); // PoE2 family retention: highest rollable tier stays!
            }
            for (ti, t) in kept {
                if !t.weight_known {
                    unk += 1;
                    continue;
                }
                if t.weight > 0 {
                    out.push(PooledTier {
                        family: fam.family.clone(),
                        tier: ti,
                        ilvl: t.ilvl,
                        weight: t.weight,
                        text: t.text.clone(),
                        name: t.name.clone(),
                    });
                }
            }
        }

        // Uniform prior fallback when poe2db marks many tiers weight_known=false
        if unk > 0 && (out.is_empty() || unk > out.len() * 2) {
            for fam in fams {
                if blocked.contains(&fam.family) {
                    continue;
                }
                let mut all_sorted: Vec<&ModTier> = fam.tiers.iter().collect();
                all_sorted.sort_by_key(|b| std::cmp::Reverse(b.ilvl));
                let tiered: Vec<(u8, &ModTier)> = all_sorted
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, t)| {
                        if t.ilvl <= max_ilvl {
                            Some(((i + 1).min(15) as u8, t))
                        } else {
                            None
                        }
                    })
                    .collect();
                if tiered.is_empty() {
                    continue;
                }
                let mut kept: Vec<(u8, &ModTier)> = tiered
                    .iter()
                    .copied()
                    .filter(|(_, t)| t.ilvl >= min_ilvl)
                    .collect();
                if kept.is_empty() {
                    kept.push(tiered[0]);
                }
                for (ti, t) in kept {
                    if t.weight_known {
                        continue;
                    }
                    out.push(PooledTier {
                        family: fam.family.clone(),
                        tier: ti,
                        ilvl: t.ilvl,
                        weight: 1000,
                        text: t.text.clone(),
                        name: t.name.clone(),
                    });
                }
            }
        }

        (out, unk)
    }

    /// Build compact exact-weight `(ModPools, unk_weights)` for `(slot_key, ilvl)` matching `rust_bridge.py::_build_slot_pools`.
    pub fn build_mod_pools(&self, slot_key: &str, ilvl: u8) -> (ModPools, usize) {
        let (p0, p0_tot, unk_p) = self.build_prefix_entries(slot_key, 0, ilvl);
        let (p35, _, _) = self.build_prefix_entries(slot_key, 35, ilvl);
        let (p50, _, _) = self.build_prefix_entries(slot_key, 50, ilvl);
        let (s0, s0_tot, unk_s) = self.build_suffix_entries(slot_key, 0, ilvl);
        let (s35, _, _) = self.build_suffix_entries(slot_key, 35, ilvl);
        let (s50, _, _) = self.build_suffix_entries(slot_key, 50, ilvl);

        (
            ModPools {
                p0,
                p35,
                p50,
                s0,
                s35,
                s50,
                p0_tot_weight: p0_tot,
                s0_tot_weight: s0_tot,
            },
            unk_p + unk_s,
        )
    }

    fn build_prefix_entries(
        &self,
        slot_key: &str,
        min_ilvl: u8,
        max_ilvl: u8,
    ) -> (Vec<PoolEntry>, f64, usize) {
        let empty = HashSet::new();
        let (pool, unk) = self.build_mod_pool(slot_key, "prefix", min_ilvl, max_ilvl, &empty);
        if pool.is_empty() {
            return (Vec::new(), 0.0, unk);
        }

        struct Bucket {
            w: u64,
            val_sum: u64,
            ilvl_sum: u64,
            fam: &'static str,
            tier: u8,
        }

        let is_es_armour = matches!(
            slot_key,
            "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Focus"
        );
        let mut buckets: HashMap<(&'static str, u8), Bucket> = HashMap::new();
        let mut tot: u64 = 0;

        for m in &pool {
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let w = m.weight as u64;
            let low = m.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&m.text);

            let (bkey, rec_fam, val): ((&'static str, u8), &'static str, u16) =
                if m.family == "MovementVelocity" {
                    let v = if t == 1 {
                        35
                    } else if t == 2 {
                        30
                    } else {
                        25
                    };
                    (("MovementVelocity", t), "MovementVelocity", v)
                } else if is_es_armour && m.family == "BaseLocalDefences" {
                    let v = flat_es_by_tier(slot_key, t);
                    (
                        ("BaseLocalDefences", t.min(2)),
                        "BaseLocalDefences",
                        if v > 0 { v } else { mid_val.max(44) },
                    )
                } else if is_es_armour && m.family == "DefencesPercent" {
                    let v = pct_es_by_tier(t);
                    (
                        ("DefencesPercent", t.min(4)),
                        "DefencesPercent",
                        if v > 0 { v } else { mid_val.max(55) },
                    )
                } else if is_es_armour
                    && matches!(
                        m.family.as_str(),
                        "DefencesPercentAndStunThreshold"
                            | "BaseLocalDefencesAndLife"
                            | "BaseLocalDefencesAndMana"
                    )
                {
                    let static_fam: &'static str = match m.family.as_str() {
                        "DefencesPercentAndStunThreshold" => "DefencesPercentAndStunThreshold",
                        "BaseLocalDefencesAndLife" => "BaseLocalDefencesAndLife",
                        _ => "BaseLocalDefencesAndMana",
                    };
                    let v = hyb_es_by_tier(t);
                    (
                        (static_fam, if t <= 2 { 1 } else { 3 }),
                        static_fam,
                        if v > 0 { v } else { mid_val.max(28) },
                    )
                } else if is_es_armour && slot_key == "Boots (INT)" {
                    (("Dead_P", if mi >= 50 { 1 } else { 3 }), "Dead_P", 0)
                } else {
                    let (cfam, cval) =
                        classify_universal_mod(0, &low, &m.family, t, mid_val, slot_key);
                    if cfam == "Dead_P" {
                        (("Dead_P", if mi >= 50 { 1 } else { 3 }), "Dead_P", 0)
                    } else {
                        let tb = if t <= 2 {
                            1
                        } else if t <= 4 {
                            3
                        } else {
                            5
                        };
                        ((cfam, tb), cfam, cval)
                    }
                };

            tot += w;
            let entry = buckets.entry(bkey).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam: rec_fam,
                tier: t,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
        }

        let mut out: Vec<PoolEntry> = buckets
            .into_values()
            .filter(|b| b.w > 0)
            .map(|b| {
                let avg_val = ((b.val_sum as f64) / (b.w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((b.ilvl_sum as f64) / (b.w as f64)).round().clamp(0.0, 127.0) as u8;
                let fam_id = family_name_to_id(b.fam).unwrap_or(FAM_DEAD_P);
                PoolEntry {
                    weight: b.w as f64,
                    mod_u64: pack_mod(0, fam_id, b.tier.min(15), avg_ilvl, avg_val, 0),
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        (out, tot as f64, unk)
    }

    fn build_suffix_entries(
        &self,
        slot_key: &str,
        min_ilvl: u8,
        max_ilvl: u8,
    ) -> (Vec<PoolEntry>, f64, usize) {
        let empty = HashSet::new();
        let (pool, unk) = self.build_mod_pool(slot_key, "suffix", min_ilvl, max_ilvl, &empty);
        if pool.is_empty() {
            return (Vec::new(), 0.0, unk);
        }

        struct Bucket {
            w: u64,
            val_sum: u64,
            ilvl_sum: u64,
            fam: &'static str,
            tier: u8,
        }

        let is_boots_int = slot_key == "Boots (INT)";
        let mut buckets: HashMap<(&'static str, u8), Bucket> = HashMap::new();
        let mut tot: u64 = 0;

        for m in &pool {
            let low = m.text.to_ascii_lowercase();
            let w = m.weight as u64;
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let hi_flag = u8::from(mi >= 50);

            let (fam, tier, val): (&'static str, u8, u16) = if is_boots_int {
                if low.contains("to fire resistance")
                    || low.contains("to cold resistance")
                    || low.contains("to lightning resistance")
                {
                    if t <= 2 {
                        ("Good_Res_T1", 1, 40)
                    } else if t <= 4 {
                        ("Good_Res", 3, 32)
                    } else {
                        ("Dead_S", 4, 0)
                    }
                } else if low.contains("to intelligence") || low.contains("energy shield recharge")
                {
                    if t <= 3 {
                        ("Good_Int", 2, 28)
                    } else {
                        ("Dead_S", 4, 0)
                    }
                } else {
                    ("Dead_S", 4, 0)
                }
            } else {
                let mid_val = extract_midpoint_int(&m.text);
                let (cfam, cval) =
                    classify_universal_mod(1, &low, &m.family, t, mid_val, slot_key);
                if cfam == "Dead_S" {
                    ("Dead_S", 4, 0)
                } else {
                    let bt = if t <= 2 {
                        1
                    } else if t <= 4 {
                        3
                    } else {
                        t
                    };
                    (cfam, bt, cval)
                }
            };

            tot += w;
            let entry = buckets.entry((fam, hi_flag)).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam,
                tier,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
        }

        let mut out: Vec<PoolEntry> = buckets
            .into_values()
            .filter(|b| b.w > 0)
            .map(|b| {
                let avg_val = ((b.val_sum as f64) / (b.w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((b.ilvl_sum as f64) / (b.w as f64)).round().clamp(0.0, 127.0) as u8;
                let fam_id = family_name_to_id(b.fam).unwrap_or(FAM_DEAD_S);
                PoolEntry {
                    weight: b.w as f64,
                    mod_u64: pack_mod(1, fam_id, b.tier.min(15), avg_ilvl, avg_val, 0),
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        (out, tot as f64, unk)
    }
}
