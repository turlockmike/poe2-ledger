//! Flat L2-cache-resident Monotonic Quantile HistGBDT evaluator (`POE2TR02`: 20 slots x 28 features).

use std::cmp::Ordering;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const MAX_SLOTS: usize = 32;
pub const N_FEATURES: usize = 28;

/// Canonical 28 feature names matching `POE2TR02` binary tree exports.
pub const FEATURE_NAMES: [&str; N_FEATURES] = [
    "es_q20",
    "ev_q20",
    "ar_q20",
    "life",
    "mana",
    "spirit",
    "move_speed",
    "cast_speed",
    "attack_speed",
    "ele_res",
    "chaos_res",
    "all_attr",
    "rarity",
    "charm_slots",
    "minion_lvl",
    "spell_lvl",
    "proj_lvl",
    "melee_lvl",
    "spell_dmg",
    "phys_pct",
    "flat_atk_dmg",
    "bow_proj_dmg",
    "crit_chance",
    "crit_multi",
    "sockets",
    "has_horror",
    "has_cbf_chill",
    "has_cb_immune",
];

/// Human-readable labels for leave-one-out feature price attribution.
pub const FEATURE_LABELS: [&str; N_FEATURES] = [
    "Energy Shield",
    "Evasion Rating",
    "Armour",
    "Max Life",
    "Max Mana / Regen",
    "Spirit",
    "Movement Speed",
    "Cast Speed",
    "Attack / Minion Speed",
    "Elemental Res",
    "Chaos Res",
    "Attributes",
    "Item Rarity",
    "Charm Slots",
    "+Minion Skills",
    "+Spell Skills",
    "+Projectile Skills",
    "+Melee Skills",
    "% Spell / Ele Dmg",
    "% Physical Dmg",
    "Flat Attack Dmg",
    "% Atk / Minion Dmg",
    "Crit Chance",
    "Crit Damage Bonus",
    "Rune Sockets",
    "Horror / Melee Splash / +20%Q",
    "Bloodmark / Mana Cost Eff",
    "Desec / % Max Mana",
];

/// Leave-one-out feature contribution to an item's estimated median Divine price.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceAttr {
    pub feature: String,
    pub label: String,
    pub value: f64,
    pub delta_d: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct TreeNode {
    pub val_or_thr: f64,
    pub left: u32,
    pub right: u32,
    pub is_leaf: u8,
    pub feat: u8,
}

#[derive(Clone, Debug)]
pub struct SingleGbdt {
    pub baseline: f64,
    pub tree_offsets: Vec<u32>,
    pub nodes: Vec<TreeNode>,
}

impl SingleGbdt {
    /// Fuse `K` bagged GBDTs into one flat `SingleGbdt` whose `predict_log(x)` equals the exact
    /// arithmetic average of all `K` models (matching `eval_model.py::export_trees_binary`).
    pub fn fuse_bagged(models: &[SingleGbdt]) -> Self {
        if models.is_empty() {
            return Self {
                baseline: 0.0,
                tree_offsets: Vec::new(),
                nodes: Vec::new(),
            };
        }
        let scale = 1.0 / (models.len() as f64);
        let baseline: f64 = models.iter().map(|m| m.baseline).sum::<f64>() * scale;
        let total_trees: usize = models.iter().map(|m| m.tree_offsets.len()).sum();
        let total_nodes: usize = models.iter().map(|m| m.nodes.len()).sum();
        let mut tree_offsets = Vec::with_capacity(total_trees);
        let mut nodes = Vec::with_capacity(total_nodes);
        for m in models {
            let base_off = nodes.len() as u32;
            for &off in &m.tree_offsets {
                tree_offsets.push(base_off + off);
            }
            for &nd in &m.nodes {
                if nd.is_leaf != 0 {
                    nodes.push(TreeNode {
                        val_or_thr: nd.val_or_thr * scale,
                        left: 0,
                        right: 0,
                        is_leaf: 1,
                        feat: 0,
                    });
                } else {
                    nodes.push(TreeNode {
                        val_or_thr: nd.val_or_thr,
                        left: base_off + nd.left,
                        right: base_off + nd.right,
                        is_leaf: 0,
                        feat: nd.feat,
                    });
                }
            }
        }
        Self {
            baseline,
            tree_offsets,
            nodes,
        }
    }

    #[inline]
    pub fn predict_log(&self, x: &[f64; N_FEATURES]) -> f64 {
        let mut sum = self.baseline;
        let nodes = self.nodes.as_slice();
        for &root in &self.tree_offsets {
            let mut idx = root as usize;
            loop {
                let nd = nodes[idx];
                if nd.is_leaf != 0 {
                    sum += nd.val_or_thr;
                    break;
                }
                let fv = x[nd.feat as usize];
                idx = if fv <= nd.val_or_thr {
                    nd.left as usize
                } else {
                    nd.right as usize
                };
            }
        }
        sum
    }
}

#[derive(Clone, Debug)]
pub struct SlotGbdt {
    pub q25: SingleGbdt,
    pub q50: SingleGbdt,
}

#[derive(Clone, Debug)]
pub struct GbdtBank {
    pub slots: Vec<Option<SlotGbdt>>,
    pub n_features: usize,
}

impl GbdtBank {
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let data = fs::read(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
        Self::load_from_bytes(&data)
    }

    pub fn load_from_bytes(data: &[u8]) -> Result<Self, String> {
        if data.len() < 16 || &data[0..8] != b"POE2TR02" {
            return Err("invalid POE2TR02 magic".to_string());
        }
        let mut pos = 8usize;
        let read_u32 = |p: &mut usize| -> Result<u32, String> {
            if *p + 4 > data.len() {
                return Err("eof u32".into());
            }
            let bytes: [u8; 4] = data[*p..*p + 4]
                .try_into()
                .map_err(|_| "slice u32".to_string())?;
            *p += 4;
            Ok(u32::from_le_bytes(bytes))
        };
        let read_f64 = |p: &mut usize| -> Result<f64, String> {
            if *p + 8 > data.len() {
                return Err("eof f64".into());
            }
            let bytes: [u8; 8] = data[*p..*p + 8]
                .try_into()
                .map_err(|_| "slice f64".to_string())?;
            *p += 8;
            Ok(f64::from_le_bytes(bytes))
        };

        let n_slots = read_u32(&mut pos)? as usize;
        let n_features = read_u32(&mut pos)? as usize;
        if n_features != N_FEATURES {
            return Err(format!(
                "feature count mismatch: file={} rust={}",
                n_features, N_FEATURES
            ));
        }

        let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
        for _ in 0..n_slots {
            let slot_id = read_u32(&mut pos)? as usize;
            let mut pair: Vec<SingleGbdt> = Vec::with_capacity(2);
            for _ in 0..2 {
                let baseline = read_f64(&mut pos)?;
                let n_trees = read_u32(&mut pos)? as usize;
                let n_nodes = read_u32(&mut pos)? as usize;
                let mut tree_offsets = Vec::with_capacity(n_trees);
                for _ in 0..n_trees {
                    let off = read_u32(&mut pos)?;
                    if (off as usize) >= n_nodes {
                        return Err("tree offset oob".into());
                    }
                    tree_offsets.push(off);
                }
                let mut nodes = Vec::with_capacity(n_nodes);
                for _ in 0..n_nodes {
                    if pos + 20 > data.len() {
                        return Err("eof node".into());
                    }
                    let is_leaf = data[pos];
                    let feat = data[pos + 1];
                    let left_b: [u8; 4] = data[pos + 4..pos + 8]
                        .try_into()
                        .map_err(|_| "node left".to_string())?;
                    let right_b: [u8; 4] = data[pos + 8..pos + 12]
                        .try_into()
                        .map_err(|_| "node right".to_string())?;
                    let val_b: [u8; 8] = data[pos + 12..pos + 20]
                        .try_into()
                        .map_err(|_| "node val".to_string())?;
                    let left = u32::from_le_bytes(left_b);
                    let right = u32::from_le_bytes(right_b);
                    let val_or_thr = f64::from_le_bytes(val_b);
                    pos += 20;
                    if is_leaf == 0
                        && ((feat as usize) >= n_features
                            || (left as usize) >= n_nodes
                            || (right as usize) >= n_nodes)
                    {
                        return Err("node child/feat oob".into());
                    }
                    nodes.push(TreeNode {
                        val_or_thr,
                        left,
                        right,
                        is_leaf,
                        feat,
                    });
                }
                pair.push(SingleGbdt {
                    baseline,
                    tree_offsets,
                    nodes,
                });
            }
            if slot_id < MAX_SLOTS {
                let q50 = pair.pop().ok_or_else(|| "missing q50 tree".to_string())?;
                let q25 = pair.pop().ok_or_else(|| "missing q25 tree".to_string())?;
                slots[slot_id] = Some(SlotGbdt { q25, q50 });
            }
        }
        Ok(GbdtBank { slots, n_features })
    }

    /// Serialize this bank to the exact `POE2TR02` binary format consumed by `load_from_bytes`
    /// and Python's `FlatBinGbdt`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let n_slots = self.loaded_slot_count() as u32;
        let est_nodes: usize = self
            .slots
            .iter()
            .flatten()
            .map(|s| s.q25.nodes.len() + s.q50.nodes.len())
            .sum();
        let mut buf = Vec::with_capacity(16 + (n_slots as usize) * 36 + est_nodes * 22);
        buf.extend_from_slice(b"POE2TR02");
        buf.extend_from_slice(&n_slots.to_le_bytes());
        buf.extend_from_slice(&(self.n_features as u32).to_le_bytes());

        for (slot_id, entry_opt) in self.slots.iter().enumerate() {
            let Some(entry) = entry_opt else {
                continue;
            };
            buf.extend_from_slice(&(slot_id as u32).to_le_bytes());
            for gbdt in [&entry.q25, &entry.q50] {
                buf.extend_from_slice(&gbdt.baseline.to_le_bytes());
                buf.extend_from_slice(&(gbdt.tree_offsets.len() as u32).to_le_bytes());
                buf.extend_from_slice(&(gbdt.nodes.len() as u32).to_le_bytes());
                for &off in &gbdt.tree_offsets {
                    buf.extend_from_slice(&off.to_le_bytes());
                }
                for nd in &gbdt.nodes {
                    let is_leaf = if nd.is_leaf != 0 { 1u8 } else { 0u8 };
                    let feat = if is_leaf != 0 { 0u8 } else { nd.feat };
                    let left = if is_leaf != 0 { 0u32 } else { nd.left };
                    let right = if is_leaf != 0 { 0u32 } else { nd.right };
                    buf.push(is_leaf);
                    buf.push(feat);
                    buf.extend_from_slice(&0u16.to_le_bytes());
                    buf.extend_from_slice(&left.to_le_bytes());
                    buf.extend_from_slice(&right.to_le_bytes());
                    buf.extend_from_slice(&nd.val_or_thr.to_le_bytes());
                }
            }
        }
        buf
    }

    /// Atomically serialize and write this bank to disk as a `POE2TR02` binary file.
    pub fn save_to_file(&self, path: &Path) -> Result<usize, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create_dir_all {}: {}", parent.display(), e))?;
        }
        let bytes = self.to_bytes();
        let tmp_name = format!(
            ".{}.{}.tmp",
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("gbdt.bin"),
            std::process::id()
        );
        let tmp_path = path.with_file_name(tmp_name);
        fs::write(&tmp_path, &bytes)
            .map_err(|e| format!("write {}: {}", tmp_path.display(), e))?;
        if let Err(e) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "rename {} -> {}: {}",
                tmp_path.display(),
                path.display(),
                e
            ));
        }
        Ok(bytes.len())
    }

    pub fn loaded_slot_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    #[inline]
    pub fn predict(&self, slot_id: usize, x: &[f64; N_FEATURES]) -> Option<(f64, f64)> {
        let entry = self.slots.get(slot_id)?.as_ref()?;
        let p30 = entry.q25.predict_log(x).clamp(0.0, 7.0).exp_m1();
        let p50_raw = entry.q50.predict_log(x).clamp(0.0, 7.0).exp_m1();
        let p50 = if p50_raw > p30 { p50_raw } else { p30 };
        Some((p30, p50))
    }

    /// Leave-one-out feature attribution showing what drives an item's estimated median Divine price.
    pub fn explain_one(
        &self,
        slot_id: usize,
        x: &[f64; N_FEATURES],
        top_k: usize,
    ) -> Vec<PriceAttr> {
        let Some((_, full_v)) = self.predict(slot_id, x) else {
            return Vec::new();
        };
        let mut out: Vec<(usize, PriceAttr)> = Vec::new();
        for (fi, &val) in x.iter().enumerate() {
            if val <= 0.0 {
                continue;
            }
            let mut x_mod = *x;
            x_mod[fi] = 0.0;
            if let Some((_, mod_v)) = self.predict(slot_id, &x_mod) {
                let delta = ((full_v - mod_v) * 100.0).round() * 0.01;
                if delta.abs() >= 0.05 {
                    out.push((
                        fi,
                        PriceAttr {
                            feature: FEATURE_NAMES[fi].to_string(),
                            label: FEATURE_LABELS[fi].to_string(),
                            value: (val * 10.0).round() * 0.1,
                            delta_d: delta,
                        },
                    ));
                }
            }
        }
        out.sort_by(|a, b| {
            b.1.delta_d
                .partial_cmp(&a.1.delta_d)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        out.into_iter().take(top_k).map(|(_, attr)| attr).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_single_gbdt(base: f64, feat: u8, thr: f64, left_v: f64, right_v: f64) -> SingleGbdt {
        SingleGbdt {
            baseline: base,
            tree_offsets: vec![0],
            nodes: vec![
                TreeNode {
                    val_or_thr: thr,
                    left: 1,
                    right: 2,
                    is_leaf: 0,
                    feat,
                },
                TreeNode {
                    val_or_thr: left_v,
                    left: 0,
                    right: 0,
                    is_leaf: 1,
                    feat: 0,
                },
                TreeNode {
                    val_or_thr: right_v,
                    left: 0,
                    right: 0,
                    is_leaf: 1,
                    feat: 0,
                },
            ],
        }
    }

    #[test]
    fn poe2tr02_byte_roundtrip_zero_diff() {
        let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
        let m1 = sample_single_gbdt(0.5, 0, 200.0, -0.2, 0.4);
        let m2 = sample_single_gbdt(0.7, 6, 30.0, -0.1, 0.6);
        let q50 = SingleGbdt::fuse_bagged(&[m1.clone(), m2.clone()]);
        let q25 = sample_single_gbdt(0.3, 0, 200.0, -0.15, 0.25);
        slots[0] = Some(SlotGbdt {
            q25: q25.clone(),
            q50: q50.clone(),
        });
        slots[5] = Some(SlotGbdt { q25, q50 });

        let bank = GbdtBank {
            slots,
            n_features: N_FEATURES,
        };
        let bytes = bank.to_bytes();
        assert_eq!(&bytes[0..8], b"POE2TR02");
        let loaded = GbdtBank::load_from_bytes(&bytes).expect("roundtrip load");
        assert_eq!(loaded.loaded_slot_count(), 2);
        assert_eq!(loaded.n_features, N_FEATURES);

        // Exact 0.000000 prediction diff across probe points and exact bagged average check.
        for es in [0.0, 199.9, 200.0, 200.1, 500.0] {
            for ms in [0.0, 30.0, 35.0] {
                let mut x = [0.0f64; N_FEATURES];
                x[0] = es;
                x[6] = ms;
                let (p30_a, p50_a) = bank.predict(0, &x).unwrap();
                let (p30_b, p50_b) = loaded.predict(0, &x).unwrap();
                assert_eq!(p30_a, p30_b);
                assert_eq!(p50_a, p50_b);
                let expected_q50_log = 0.5 * (m1.predict_log(&x) + m2.predict_log(&x));
                let got_q50_log = loaded.slots[0].as_ref().unwrap().q50.predict_log(&x);
                assert!((expected_q50_log - got_q50_log).abs() < 1e-12);
            }
        }
    }
}
