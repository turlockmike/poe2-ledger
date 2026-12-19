//! Pure-Rust `poe2db_1_0.json` loader, modifier metadata lookup, and exact PoE2 1.0 weighted pool builder.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parser::{
    classify_universal_mod, extract_midpoint_int, flat_es_by_tier, hyb_es_by_tier, pct_es_by_tier,
};
use crate::solver::{
    CAT_TAG_ATTACK, CAT_TAG_ATTR, CAT_TAG_CASTER, CAT_TAG_CHAOS, CAT_TAG_COLD, CAT_TAG_DEFENCES,
    CAT_TAG_FIRE, CAT_TAG_LIFE, CAT_TAG_LIGHTNING, CAT_TAG_MANA, CAT_TAG_PHYS, CAT_TAG_SPEED,
    EssenceEntry, ModPools, PoolEntry, SlotCapabilities,
};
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
pub struct DesecratedMod {
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub weight_known: bool,
    #[serde(default)]
    pub lord: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
    #[serde(default)]
    pub family: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BloodmarkMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub weight_known: bool,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EssenceMod {
    #[serde(rename = "gen", default)]
    pub side: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub is_alloy: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "str", default)]
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SlotModDb {
    #[serde(default)]
    pub prefix: Vec<ModFamily>,
    #[serde(default)]
    pub suffix: Vec<ModFamily>,
    #[serde(default)]
    pub desecrated_prefix: Vec<DesecratedMod>,
    #[serde(default)]
    pub desecrated_suffix: Vec<DesecratedMod>,
    #[serde(default)]
    pub bloodmark: Vec<BloodmarkMod>,
    #[serde(default)]
    pub essence: Vec<EssenceMod>,
    #[serde(default)]
    pub perfect_essence: Vec<EssenceMod>,
}

#[derive(Clone, Debug)]
pub struct PooledTier {
    pub family: String,
    pub tier: u8,
    pub ilvl: u8,
    pub weight: u32,
    pub text: String,
    pub name: String,
    pub catalyst_mask: u16,
}

/// Map `poe2db_1_0.json` modifier tags to PoE2 1.0 Catalyst tag bitmask.
pub fn tags_to_catalyst_mask(tags: &[String]) -> u16 {
    let mut mask = 0u16;
    for tag in tags {
        match tag.as_str() {
            "life" => mask |= CAT_TAG_LIFE,
            "mana" => mask |= CAT_TAG_MANA,
            "defences" | "armour" | "evasion" | "energy_shield" => mask |= CAT_TAG_DEFENCES,
            "attack" => mask |= CAT_TAG_ATTACK,
            "caster" | "caster_damage" | "caster_speed" => mask |= CAT_TAG_CASTER,
            "speed" => mask |= CAT_TAG_SPEED,
            "attribute" => mask |= CAT_TAG_ATTR,
            "chaos" | "chaos_damage" | "chaos_resistance" => mask |= CAT_TAG_CHAOS,
            "physical" | "physical_damage" => mask |= CAT_TAG_PHYS,
            "fire" | "fire_resistance" => mask |= CAT_TAG_FIRE,
            "cold" | "cold_resistance" => mask |= CAT_TAG_COLD,
            "lightning" | "lightning_resistance" => mask |= CAT_TAG_LIGHTNING,
            _ => {}
        }
    }
    mask
}

/// In-memory `poe2db_1_0.json` modifier database across all 54 equipable PoE2 1.0 slots.
#[derive(Clone, Debug, Default)]
pub struct Poe2Db {
    slots: HashMap<String, SlotModDb>,
    has_capability_tables: bool,
}

impl Poe2Db {
    pub fn empty() -> Self {
        Self {
            slots: HashMap::new(),
            has_capability_tables: false,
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
        let mut has_capability_tables = false;
        for (k, v) in top {
            if k == "_meta" || !v.is_object() {
                continue;
            }
            if let Ok(slot_db) = serde_json::from_value::<SlotModDb>(v) {
                if !slot_db.bloodmark.is_empty()
                    || !slot_db.essence.is_empty()
                    || !slot_db.perfect_essence.is_empty()
                    || !slot_db.desecrated_prefix.is_empty()
                    || !slot_db.desecrated_suffix.is_empty()
                {
                    has_capability_tables = true;
                }
                slots.insert(k, slot_db);
            }
        }
        Ok(Self {
            slots,
            has_capability_tables,
        })
    }

    pub fn slot_db(&self, slot_key: &str) -> Option<&SlotModDb> {
        self.slots.get(slot_key)
    }

    pub fn has_capability_tables(&self) -> bool {
        self.has_capability_tables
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
            let v = extract_midpoint_int(text);
            let ilvl = if v > 0 && v <= 35 { 65 } else { 1 };
            return ("EssenceOfHorror".to_string(), ilvl);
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
            let cat_mask = tags_to_catalyst_mask(&fam.tags);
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
                        catalyst_mask: cat_mask,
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
                let cat_mask = tags_to_catalyst_mask(&fam.tags);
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
                        catalyst_mask: cat_mask,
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
        let (p40, _, _) = self.build_prefix_entries(slot_key, 40, ilvl);
        let (p44, _, _) = self.build_prefix_entries(slot_key, 44, ilvl);
        let (p50, _, _) = self.build_prefix_entries(slot_key, 50, ilvl);
        let (p70, _, _) = self.build_prefix_entries(slot_key, 70, ilvl);
        let (s0, s0_tot, unk_s) = self.build_suffix_entries(slot_key, 0, ilvl);
        let (s35, _, _) = self.build_suffix_entries(slot_key, 35, ilvl);
        let (s40, _, _) = self.build_suffix_entries(slot_key, 40, ilvl);
        let (s44, _, _) = self.build_suffix_entries(slot_key, 44, ilvl);
        let (s50, _, _) = self.build_suffix_entries(slot_key, 50, ilvl);
        let (s70, _, _) = self.build_suffix_entries(slot_key, 70, ilvl);
        let desec_p = self.build_desecrated_entries(slot_key, 0, ilvl);
        let desec_s = self.build_desecrated_entries(slot_key, 1, ilvl);
        let caps = self.build_slot_capabilities(slot_key);
        let tier_table = self.build_tier_table(slot_key);

        (
            ModPools {
                p0,
                p35,
                p40,
                p44,
                p50,
                p70,
                s0,
                s35,
                s40,
                s44,
                s50,
                s70,
                p0_tot_weight: p0_tot,
                s0_tot_weight: s0_tot,
                desec_p,
                desec_s,
                caps,
                tier_table,
            },
            unk_p + unk_s,
        )
    }

    fn build_desecrated_entries(&self, slot_key: &str, side: u8, max_ilvl: u8) -> Vec<PoolEntry> {
        let Some(slot) = self.slots.get(slot_key) else {
            return Vec::new();
        };
        let src = if side == 0 {
            &slot.desecrated_prefix
        } else {
            &slot.desecrated_suffix
        };
        if src.is_empty() {
            return Vec::new();
        }
        let mut buckets: HashMap<(u8, u8), (u64, u64, u64)> = HashMap::new();
        for m in src {
            let mi = if m.ilvl > 0 { m.ilvl } else { 65 };
            if mi > max_ilvl {
                continue;
            }
            let w = (m.weight.max(1)) as u64;
            let low = m.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&m.text);

            let (fam_id, tier, val): (u8, u8, u16) = if low.contains("increased maximum mana") {
                let v = if slot_key_to_id(slot_key) == SLOT_RING {
                    mid_val
                } else {
                    0
                };
                (FAM_DESEC_CB, 1, v)
            } else if low.contains("corrupted blood")
                || low.contains("spirit reservation efficiency")
                || low.contains("onslaught")
                || low.contains("unholy might")
            {
                (FAM_DESEC_CB, 1, 0)
            } else {
                let (cfam, cval) = classify_universal_mod(side, &low, &m.family, 1, mid_val, slot_key);
                let fid = family_name_to_id(cfam).unwrap_or(if side == 0 {
                    FAM_DEAD_P
                } else {
                    FAM_DEAD_S
                });
                let bt = if fid == FAM_DEAD_P || fid == FAM_DEAD_S {
                    4
                } else {
                    1
                };
                (fid, bt, cval)
            };

            let entry = buckets.entry((fam_id, tier)).or_insert((0, 0, 0));
            entry.0 += w;
            entry.1 += w * (val as u64);
            entry.2 += w * (mi as u64);
        }
        let mut out: Vec<PoolEntry> = buckets
            .into_iter()
            .filter(|(_, (w, _, _))| *w > 0)
            .map(|((fam_id, tier), (w, val_sum, ilvl_sum))| {
                let avg_val = ((val_sum as f64) / (w as f64)).round().clamp(0.0, 1023.0) as u16;
                let avg_ilvl = ((ilvl_sum as f64) / (w as f64)).round().clamp(0.0, 127.0) as u8;
                PoolEntry {
                    weight: w as f64,
                    mod_u64: pack_mod(side, fam_id, tier.min(15), avg_ilvl, avg_val, FLG_DESEC),
                    catalyst_mask: 0,
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        out
    }

    pub fn build_slot_capabilities(&self, slot_key: &str) -> SlotCapabilities {
        let slot_id = slot_key_to_id(slot_key);
        if !self.has_capability_tables {
            return SlotCapabilities::fallback(slot_id, Some(slot_key));
        }
        let Some(slot) = self.slots.get(slot_key) else {
            return SlotCapabilities::fallback(slot_id, Some(slot_key));
        };

        let mut caps = SlotCapabilities {
            initialized: true,
            from_poe2db: true,
            has_desecrated_p: !slot.desecrated_prefix.is_empty(),
            has_desecrated_s: !slot.desecrated_suffix.is_empty(),
            ..SlotCapabilities::default()
        };

        // 1 & 2. Dynamically load ALL slot-legal Greater Essences + Perfect Essences / Corrupted Essences / Alloys
        // directly from `poe2db_1_0.json` (deduplicated by (name, side, fam)).
        let mut ess_map: HashMap<(String, u8, u8), EssenceEntry> = HashMap::new();
        let mut push_essence = |e: &EssenceMod, is_greater: bool, is_perfect: bool| {
            let name_trim = e.name.trim();
            if name_trim.is_empty()
                || name_trim.eq_ignore_ascii_case("Essence of the Abyss")
            {
                return;
            }
            let side = if e.side.eq_ignore_ascii_case("prefix") {
                0u8
            } else {
                1u8
            };
            let low = e.text.to_ascii_lowercase();
            let mid_val = extract_midpoint_int(&e.text);
            let tier = if is_perfect { 1u8 } else { 2u8 };
            let (fam_id, val) = if low.contains("effect of socketed augment") {
                (FAM_HORROR, if mid_val > 0 { mid_val } else { 25 })
            } else {
                let (cfam, cval) =
                    classify_universal_mod(side, &low, &e.family, tier, mid_val, slot_key);
                let fid = family_name_to_id(cfam).unwrap_or(if side == 0 {
                    FAM_DEAD_P
                } else {
                    FAM_DEAD_S
                });
                (fid, cval)
            };
            if fam_id == FAM_DEAD_P || fam_id == FAM_DEAD_S {
                return;
            }
            let entry = EssenceEntry {
                name: name_trim.to_string(),
                side,
                fam: fam_id,
                tier,
                ilvl: e.ilvl.max(1),
                val,
                is_greater,
                is_perfect,
                is_alloy: e.is_alloy,
                mod_text: e.text.clone(),
            };
            let key = (name_trim.to_ascii_lowercase(), side, fam_id);
            match ess_map.get_mut(&key) {
                Some(existing) => {
                    if entry.val > existing.val {
                        *existing = entry;
                    }
                }
                None => {
                    ess_map.insert(key, entry);
                }
            }
        };

        for e in &slot.essence {
            if e.name.starts_with("Greater ") {
                push_essence(e, true, false);
            }
        }
        for e in &slot.perfect_essence {
            push_essence(e, false, true);
        }

        let mut essences: Vec<EssenceEntry> = ess_map.into_values().collect();
        essences.sort_by(|a, b| {
            a.side
                .cmp(&b.side)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.fam.cmp(&b.fam))
        });
        caps.essences = essences;

        // 3. Bloodmarks straight from poe2db `bloodmark` table
        if !slot.bloodmark.is_empty() {
            let n = slot.bloodmark.len();
            caps.bloodmark_count = n.min(255) as u8;
            let raw_min = slot
                .bloodmark
                .iter()
                .map(|b| b.ilvl)
                .filter(|&v| v > 0)
                .min()
                .unwrap_or(65);
            // PoE2 1.0: Bloodvial of Sevira (Belts) requires ilvl 75+; Eldra/Rithva/Komaki require 65+
            caps.bloodmark_min_ilvl = if slot_id == SLOT_BELT {
                raw_min.max(75)
            } else {
                raw_min.max(65)
            };

            let mut counts: HashMap<u64, usize> = HashMap::new();
            for bm in &slot.bloodmark {
                let low = bm.text.to_ascii_lowercase();
                let mid = extract_midpoint_int(&bm.text);
                let tok = if low.contains("grants skill: decompose") {
                    pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                } else if low.contains("cannot be frozen")
                    || low.contains("immune to chill")
                    || low.contains("skill reservation efficiency")
                    || low.contains("grants skill:")
                {
                    pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC)
                } else if low.contains("corrupted blood") {
                    pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_FRAC)
                } else if low.contains("charm slot") {
                    pack_mod(1, FAM_CHARM_SLOTS, 1, 65, mid.max(1), FLG_FRAC)
                } else {
                    let (cfam, cval) = classify_universal_mod(1, &low, &bm.family, 1, mid, slot_key);
                    let fid = family_name_to_id(cfam).unwrap_or(FAM_ELDRA_DECOMP);
                    if fid == FAM_DEAD_S {
                        pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC)
                    } else {
                        pack_mod(1, fid, 1, 65, cval, FLG_FRAC)
                    }
                };
                *counts.entry(tok).or_insert(0) += 1;
            }
            let inv = 1.0 / (n as f64);
            let mut outcomes: Vec<(f64, u64)> = counts
                .into_iter()
                .map(|(tok, c)| ((c as f64) * inv, tok))
                .collect();
            outcomes.sort_by_key(|&(_, tok)| tok);
            caps.bloodmark_outcomes = outcomes;
        }

        caps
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
            catalyst_mask: u16,
        }

        let is_es_armour = matches!(
            slot_key,
            "Boots (INT)" | "Gloves (INT)" | "Helmet (INT)" | "Body Armour (INT)" | "Focus"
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
                    let v = if slot_key == "Body Armour (INT)" {
                        mid_val.max(44)
                    } else {
                        let fv = flat_es_by_tier(slot_key, t);
                        if fv > 0 { fv } else { mid_val.max(44) }
                    };
                    (
                        ("BaseLocalDefences", t.min(2)),
                        "BaseLocalDefences",
                        v,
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
                catalyst_mask: 0,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
            entry.catalyst_mask |= m.catalyst_mask;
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
                    catalyst_mask: b.catalyst_mask,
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
            catalyst_mask: u16,
        }

        let mut buckets: HashMap<(&'static str, u8), Bucket> = HashMap::new();
        let mut tot: u64 = 0;

        for m in &pool {
            let low = m.text.to_ascii_lowercase();
            let w = m.weight as u64;
            let t = m.tier.max(1);
            let mi = if m.ilvl > 0 { m.ilvl } else { 50 };
            let hi_flag = u8::from(mi >= 50);

            let mid_val = extract_midpoint_int(&m.text);
            let (cfam, cval) = classify_universal_mod(1, &low, &m.family, t, mid_val, slot_key);
            let (fam, tier, val): (&'static str, u8, u16) = if cfam == "Dead_S" {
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
            };

            tot += w;
            let entry = buckets.entry((fam, hi_flag)).or_insert(Bucket {
                w: 0,
                val_sum: 0,
                ilvl_sum: 0,
                fam,
                tier,
                catalyst_mask: 0,
            });
            entry.w += w;
            entry.val_sum += w * (val as u64);
            entry.ilvl_sum += w * (mi as u64);
            entry.catalyst_mask |= m.catalyst_mask;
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
                    catalyst_mask: b.catalyst_mask,
                }
            })
            .collect();
        out.sort_by_key(|e| e.mod_u64);
        (out, tot as f64, unk)
    }

    /// Build exact `(side, fam_id, tier, ilvl, val)` tier table directly from `poe2db_1_0.json`
    /// so `ACT_UPGRADE_FM` (+1 tier Upgrading Forgemarks) uses true `poe2db` tier values instead of
    /// a hardcoded multiplier.
    fn build_tier_table(&self, slot_key: &str) -> Vec<(u8, u8, u8, u8, u16)> {
        let Some(slot) = self.slots.get(slot_key) else {
            return Vec::new();
        };
        let mut best: HashMap<(u8, u8, u8), (u8, u16)> = HashMap::new();
        for (side, fams) in [(0u8, &slot.prefix), (1u8, &slot.suffix)] {
            for fam in fams {
                let mut sorted: Vec<&ModTier> = fam.tiers.iter().collect();
                sorted.sort_by_key(|t| std::cmp::Reverse(t.ilvl));
                for (i, t) in sorted.into_iter().enumerate() {
                    let tier = (i + 1).min(15) as u8;
                    let low = t.text.to_ascii_lowercase();
                    let mid = extract_midpoint_int(&t.text);
                    let (cfam, cval) =
                        classify_universal_mod(side, &low, &fam.family, tier, mid, slot_key);
                    let Some(fid) = family_name_to_id(cfam) else {
                        continue;
                    };
                    if fid == FAM_DEAD_P || fid == FAM_DEAD_S {
                        continue;
                    }
                    let key = (side, fid, tier);
                    let entry = best.entry(key).or_insert((t.ilvl, cval));
                    if cval > entry.1 {
                        *entry = (t.ilvl, cval);
                    }
                }
            }
        }
        let mut out: Vec<(u8, u8, u8, u8, u16)> = best
            .into_iter()
            .map(|((side, fid, tier), (ilvl, val))| (side, fid, tier, ilvl, val))
            .collect();
        out.sort_unstable();
        out
    }
}
