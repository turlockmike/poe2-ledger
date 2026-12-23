//! Flat L2-cache-resident Monotonic Quantile HistGBDT evaluator (`POE2TR04`: 20 slots x dynamic features + k-NN local comp density index).

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const MAX_SLOTS: usize = 32;
/// Number of universal base numeric item features (`0..31`) shared across all slots.
pub const N_BASE_FEATURES: usize = 31;
/// Backwards-compatible alias for [`N_BASE_FEATURES`].
pub const N_FEATURES: usize = N_BASE_FEATURES;
/// Legacy `POE2TR02` fixed feature count (28).
pub const LEGACY_N_FEATURES: usize = 28;
/// Upper bound on per-slot feature count (`base + dynamic poe2db mod families`) for stack buffers.
pub const MAX_SLOT_FEATURES: usize = 256;
/// Maximum real training comps stored per slot in the embedded k-NN reference index (`POE2TR04`).
pub const KNN_MAX_SAMPLES_PER_SLOT: usize = 512;
/// Maximum active standardized dimensions stored per slot in the k-NN index (keeps total size ~1 MB).
pub const KNN_MAX_DIMS: usize = 32;
/// Euclidean distance threshold in standardized active-feature space for counting a local comp match.
pub const KNN_DIST_THRESHOLD: f32 = 2.2;
/// Maximum nearest neighbors used to compute `knn_median_div`.
pub const KNN_MEDIAN_TOP_K: usize = 16;

/// Local comp density confidence tier for a specific item in feature space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CompConfidence {
    High,
    Medium,
    #[default]
    Low,
}

impl CompConfidence {
    #[inline]
    pub fn from_k(local_k_comps: u32) -> Self {
        if local_k_comps >= 8 {
            Self::High
        } else if local_k_comps >= 3 {
            Self::Medium
        } else {
            Self::Low
        }
    }

    #[inline]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }
}

/// Result of a fast `<0.5ms` feature-space k-NN local comp density query.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalCompDensity {
    pub local_k_comps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knn_median_div: Option<f64>,
    #[serde(default)]
    pub confidence: CompConfidence,
}

/// Compact per-slot standardized reference index of real training comps (`<= 512 x 32 f32`).
#[derive(Clone, Debug, PartialEq)]
pub struct SlotKnnIndex {
    pub feat_indices: Vec<u16>,
    pub feat_mean: Vec<f32>,
    pub feat_inv_std: Vec<f32>,
    pub n_samples: usize,
    /// Flat row-major `n_samples * feat_indices.len()` pre-standardized feature vectors.
    pub sample_z: Vec<f32>,
    /// Actual Divine price for each stored comp (`len == n_samples`).
    pub sample_price_d: Vec<f32>,
}

impl SlotKnnIndex {
    /// Query local comp density in standardized active-feature space (`<0.05ms` typical).
    pub fn query(&self, x: &[f64]) -> LocalCompDensity {
        let n_dims = self.feat_indices.len();
        if n_dims == 0 || self.n_samples == 0 {
            return LocalCompDensity::default();
        }
        let mut q_z = [0.0f32; KNN_MAX_DIMS];
        let eff_dims = n_dims.min(KNN_MAX_DIMS);
        for (d, q_slot) in q_z.iter_mut().enumerate().take(eff_dims) {
            let fi = self.feat_indices[d] as usize;
            let val = x.get(fi).copied().unwrap_or(0.0) as f32;
            *q_slot = (val - self.feat_mean[d]) * self.feat_inv_std[d];
        }

        // Scale squared L2 radius linearly with active dimensionality (base 8 dims) so 20-32 dim
        // slots (Rings/Amulets/Weapons) don't suffer curse-of-dimensionality while a single
        // missing rare mod (~5.0 z-units -> d2 >= 25.0) still rejects mismatched comps.
        let thr_sq = KNN_DIST_THRESHOLD * KNN_DIST_THRESHOLD * (eff_dims as f32 / 8.0).max(1.0);
        let mut hits: Vec<(f32, f32)> = Vec::new();
        for s in 0..self.n_samples {
            let row = &self.sample_z[s * n_dims..s * n_dims + eff_dims];
            let mut d2 = 0.0f32;
            for d in 0..eff_dims {
                let diff = q_z[d] - row[d];
                d2 += diff * diff;
                if d2 > thr_sq {
                    break;
                }
            }
            if d2 <= thr_sq {
                hits.push((d2, self.sample_price_d[s]));
            }
        }

        let local_k_comps = hits.len() as u32;
        let confidence = CompConfidence::from_k(local_k_comps);
        if hits.is_empty() {
            return LocalCompDensity {
                local_k_comps: 0,
                knn_median_div: None,
                confidence,
            };
        }

        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut top_prices: Vec<f64> = hits
            .iter()
            .take(KNN_MEDIAN_TOP_K)
            .map(|&(_, p)| p as f64)
            .collect();
        top_prices.sort_by(f64::total_cmp);
        let mid = top_prices.len() / 2;
        let med = if top_prices.len() % 2 == 1 {
            top_prices[mid]
        } else {
            0.5 * (top_prices[mid - 1] + top_prices[mid])
        };
        let knn_median_div = Some((med * 100.0).round() * 0.01);

        LocalCompDensity {
            local_k_comps,
            knn_median_div,
            confidence,
        }
    }
}

/// Canonical 31 universal base feature names (`0..31`).
pub const FEATURE_NAMES: [&str; N_BASE_FEATURES] = [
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
    "ilvl",
    "open_p",
    "open_s",
];

/// Human-readable labels for the 31 universal base features (armour/jewellery/caster slots).
pub const FEATURE_LABELS: [&str; N_BASE_FEATURES] = [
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
    "Item Level",
    "Open Prefixes",
    "Open Suffixes",
];

/// Return canonical base feature name for `(slot_id, feat_idx)` (Weapons use `total_dps`/`phys_dps`/`ele_dps`
/// instead of `es_q20`/`ev_q20`/`ar_q20`).
pub fn base_feature_name_for_slot(slot_id: u8, fi: usize) -> &'static str {
    if crate::state::is_attack_weapon_slot(slot_id) {
        match fi {
            0 => return "total_dps",
            1 => return "phys_dps",
            2 => return "ele_dps",
            _ => {}
        }
    }
    FEATURE_NAMES.get(fi).copied().unwrap_or("unknown")
}

/// Format a human-readable label for any base or dynamic feature name on `slot_id`.
pub fn feature_label_for_slot(slot_id: u8, fi: usize, feature_name: &str) -> String {
    if crate::state::is_attack_weapon_slot(slot_id) {
        match fi {
            0 => return "Total DPS".to_string(),
            1 => return "Physical DPS".to_string(),
            2 => return "Elemental DPS".to_string(),
            _ => {}
        }
    }
    if fi < N_BASE_FEATURES {
        return FEATURE_LABELS[fi].to_string();
    }
    if let Some(rest) = feature_name.strip_prefix("mod:tpl:") {
        let mut chars = rest.chars();
        return match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => feature_name.to_string(),
        };
    }
    if let Some(rest) = feature_name.strip_prefix("mod:") {
        return rest.to_string();
    }
    feature_name.to_string()
}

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
    pub feat: u16,
}

/// Compact 16-byte L2-cache-friendly tree node (`4` nodes per 64-byte cache line) for slots with `<= 65535` nodes.
#[derive(Clone, Copy, Debug)]
pub struct CompactNode {
    pub val_or_thr: f64,
    pub left: u16,
    pub right: u16,
    pub feat: u16,
    pub is_leaf: u8,
    pub _pad: u8,
}

#[derive(Clone, Debug)]
pub struct SingleGbdt {
    pub baseline: f64,
    pub tree_offsets: Vec<u32>,
    pub nodes: Vec<TreeNode>,
    pub compact_nodes: Vec<CompactNode>,
}

impl SingleGbdt {
    pub fn build_compact_nodes(nodes: &[TreeNode]) -> Vec<CompactNode> {
        if nodes.len() > u16::MAX as usize {
            return Vec::new();
        }
        nodes
            .iter()
            .map(|nd| CompactNode {
                val_or_thr: nd.val_or_thr,
                left: nd.left as u16,
                right: nd.right as u16,
                feat: nd.feat,
                is_leaf: nd.is_leaf,
                _pad: 0,
            })
            .collect()
    }

    /// Fuse `K` bagged GBDTs into one flat `SingleGbdt` whose `predict_log(x)` equals the exact
    /// arithmetic average of all `K` models (matching `eval_model.py::export_trees_binary`).
    pub fn fuse_bagged(models: &[SingleGbdt]) -> Self {
        if models.is_empty() {
            return Self {
                baseline: 0.0,
                tree_offsets: Vec::new(),
                nodes: Vec::new(),
                compact_nodes: Vec::new(),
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
        let compact_nodes = Self::build_compact_nodes(&nodes);
        Self {
            baseline,
            tree_offsets,
            nodes,
            compact_nodes,
        }
    }

    #[inline]
    pub fn predict_log(&self, x: &[f64]) -> f64 {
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
                let fv = x.get(nd.feat as usize).copied().unwrap_or(0.0);
                idx = if fv <= nd.val_or_thr {
                    nd.left as usize
                } else {
                    nd.right as usize
                };
            }
        }
        sum
    }

    /// Fast L2-cache-resident evaluation against a fixed `[f64; MAX_SLOT_FEATURES]` stack buffer
    /// using 16-byte `CompactNode`s and 4-tree interleaved traversal to hide L2 latency & branch stalls.
    #[inline]
    pub fn predict_log_256(&self, x: &[f64; MAX_SLOT_FEATURES]) -> f64 {
        if self.compact_nodes.is_empty() {
            return self.predict_log(x);
        }
        let nodes = self.compact_nodes.as_slice();
        let mut s0 = self.baseline;
        let mut s1 = 0.0f64;
        let mut s2 = 0.0f64;
        let mut s3 = 0.0f64;
        let mut chunks = self.tree_offsets.chunks_exact(4);
        for ch in &mut chunks {
            let mut i0 = ch[0] as usize;
            let mut i1 = ch[1] as usize;
            let mut i2 = ch[2] as usize;
            let mut i3 = ch[3] as usize;
            loop {
                let n0 = nodes[i0];
                let n1 = nodes[i1];
                let n2 = nodes[i2];
                let n3 = nodes[i3];
                if (n0.is_leaf & n1.is_leaf & n2.is_leaf & n3.is_leaf) != 0 {
                    s0 += n0.val_or_thr;
                    s1 += n1.val_or_thr;
                    s2 += n2.val_or_thr;
                    s3 += n3.val_or_thr;
                    break;
                }
                if n0.is_leaf == 0 {
                    i0 = if x[(n0.feat as usize) & (MAX_SLOT_FEATURES - 1)] <= n0.val_or_thr {
                        n0.left as usize
                    } else {
                        n0.right as usize
                    };
                }
                if n1.is_leaf == 0 {
                    i1 = if x[(n1.feat as usize) & (MAX_SLOT_FEATURES - 1)] <= n1.val_or_thr {
                        n1.left as usize
                    } else {
                        n1.right as usize
                    };
                }
                if n2.is_leaf == 0 {
                    i2 = if x[(n2.feat as usize) & (MAX_SLOT_FEATURES - 1)] <= n2.val_or_thr {
                        n2.left as usize
                    } else {
                        n2.right as usize
                    };
                }
                if n3.is_leaf == 0 {
                    i3 = if x[(n3.feat as usize) & (MAX_SLOT_FEATURES - 1)] <= n3.val_or_thr {
                        n3.left as usize
                    } else {
                        n3.right as usize
                    };
                }
            }
        }
        let mut sum = (s0 + s1) + (s2 + s3);
        for &root in chunks.remainder() {
            let mut idx = root as usize;
            loop {
                let nd = nodes[idx];
                if nd.is_leaf != 0 {
                    sum += nd.val_or_thr;
                    break;
                }
                let fv = x[(nd.feat as usize) & (MAX_SLOT_FEATURES - 1)];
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
    pub n_features: usize,
    pub feature_names: Vec<String>,
    pub q25: SingleGbdt,
    pub q50: SingleGbdt,
    pub knn: Option<SlotKnnIndex>,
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
        if data.len() < 16 {
            return Err("invalid POE2TR binary: truncated header".to_string());
        }
        let magic = &data[0..8];
        if magic == b"POE2TR04" {
            Self::load_v3_or_v4(data, true)
        } else if magic == b"POE2TR03" {
            Self::load_v3_or_v4(data, false)
        } else if magic == b"POE2TR02" {
            Self::load_v2(data)
        } else {
            Err("invalid POE2TR04/POE2TR03/POE2TR02 magic".to_string())
        }
    }

    fn load_v3_or_v4(data: &[u8], has_knn: bool) -> Result<Self, String> {
        let mut pos = 8usize;
        let read_u16 = |p: &mut usize| -> Result<u16, String> {
            if *p + 2 > data.len() {
                return Err("eof u16".into());
            }
            let bytes: [u8; 2] = data[*p..*p + 2]
                .try_into()
                .map_err(|_| "slice u16".to_string())?;
            *p += 2;
            Ok(u16::from_le_bytes(bytes))
        };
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
        let read_f32 = |p: &mut usize| -> Result<f32, String> {
            if *p + 4 > data.len() {
                return Err("eof f32".into());
            }
            let bytes: [u8; 4] = data[*p..*p + 4]
                .try_into()
                .map_err(|_| "slice f32".to_string())?;
            *p += 4;
            Ok(f32::from_le_bytes(bytes))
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
        let n_base_features = read_u32(&mut pos)? as usize;
        let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();

        for _ in 0..n_slots {
            let slot_id = read_u32(&mut pos)? as usize;
            let slot_n_features = read_u32(&mut pos)? as usize;
            if slot_n_features == 0 || slot_n_features > MAX_SLOT_FEATURES {
                return Err(format!("invalid slot_n_features={slot_n_features}"));
            }
            let mut feature_names = Vec::with_capacity(slot_n_features);
            for _ in 0..slot_n_features {
                let slen = read_u16(&mut pos)? as usize;
                if pos + slen > data.len() {
                    return Err("eof feature_name".into());
                }
                let s = std::str::from_utf8(&data[pos..pos + slen])
                    .map_err(|_| "invalid utf8 feature_name".to_string())?
                    .to_string();
                pos += slen;
                feature_names.push(s);
            }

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
                    let feat = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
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
                        && ((feat as usize) >= slot_n_features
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
                let compact_nodes = SingleGbdt::build_compact_nodes(&nodes);
                pair.push(SingleGbdt {
                    baseline,
                    tree_offsets,
                    nodes,
                    compact_nodes,
                });
            }
            let knn = if has_knn {
                let knn_n_dims = read_u16(&mut pos)? as usize;
                let knn_n_samples = read_u32(&mut pos)? as usize;
                if knn_n_dims > KNN_MAX_DIMS || knn_n_samples > KNN_MAX_SAMPLES_PER_SLOT * 4 {
                    return Err(format!(
                        "invalid knn index dims={knn_n_dims} samples={knn_n_samples}"
                    ));
                }
                if knn_n_dims > 0 && knn_n_samples > 0 {
                    let mut feat_indices = Vec::with_capacity(knn_n_dims);
                    for _ in 0..knn_n_dims {
                        let fi = read_u16(&mut pos)?;
                        if (fi as usize) >= slot_n_features {
                            return Err("knn feat_idx oob".into());
                        }
                        feat_indices.push(fi);
                    }
                    let mut feat_mean = Vec::with_capacity(knn_n_dims);
                    for _ in 0..knn_n_dims {
                        feat_mean.push(read_f32(&mut pos)?);
                    }
                    let mut feat_inv_std = Vec::with_capacity(knn_n_dims);
                    for _ in 0..knn_n_dims {
                        feat_inv_std.push(read_f32(&mut pos)?);
                    }
                    let total_z = knn_n_samples * knn_n_dims;
                    let mut sample_z = Vec::with_capacity(total_z);
                    for _ in 0..total_z {
                        sample_z.push(read_f32(&mut pos)?);
                    }
                    let mut sample_price_d = Vec::with_capacity(knn_n_samples);
                    for _ in 0..knn_n_samples {
                        sample_price_d.push(read_f32(&mut pos)?);
                    }
                    Some(SlotKnnIndex {
                        feat_indices,
                        feat_mean,
                        feat_inv_std,
                        n_samples: knn_n_samples,
                        sample_z,
                        sample_price_d,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            if slot_id < MAX_SLOTS {
                let q50 = pair.pop().ok_or_else(|| "missing q50 tree".to_string())?;
                let q25 = pair.pop().ok_or_else(|| "missing q25 tree".to_string())?;
                slots[slot_id] = Some(SlotGbdt {
                    n_features: slot_n_features,
                    feature_names,
                    q25,
                    q50,
                    knn,
                });
            }
        }
        Ok(GbdtBank {
            slots,
            n_features: n_base_features,
        })
    }

    fn load_v2(data: &[u8]) -> Result<Self, String> {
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
        if n_features != LEGACY_N_FEATURES && n_features != N_BASE_FEATURES {
            return Err(format!(
                "legacy feature count mismatch: file={n_features}"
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
                    let feat = data[pos + 1] as u16;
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
                let compact_nodes = SingleGbdt::build_compact_nodes(&nodes);
                pair.push(SingleGbdt {
                    baseline,
                    tree_offsets,
                    nodes,
                    compact_nodes,
                });
            }
            if slot_id < MAX_SLOTS {
                let q50 = pair.pop().ok_or_else(|| "missing q50 tree".to_string())?;
                let q25 = pair.pop().ok_or_else(|| "missing q25 tree".to_string())?;
                let feature_names = (0..n_features)
                    .map(|fi| base_feature_name_for_slot(slot_id as u8, fi).to_string())
                    .collect();
                slots[slot_id] = Some(SlotGbdt {
                    n_features,
                    feature_names,
                    q25,
                    q50,
                    knn: None,
                });
            }
        }
        Ok(GbdtBank { slots, n_features })
    }

    /// Serialize this bank to the self-describing `POE2TR04` binary format (including embedded
    /// per-slot k-NN local comp density indices) consumed by `load_from_bytes` and Python's `FlatBinGbdt`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let n_slots = self.loaded_slot_count() as u32;
        let est_nodes: usize = self
            .slots
            .iter()
            .flatten()
            .map(|s| s.q25.nodes.len() + s.q50.nodes.len())
            .sum();
        let mut buf = Vec::with_capacity(64 + (n_slots as usize) * 2048 + est_nodes * 22);
        buf.extend_from_slice(b"POE2TR04");
        buf.extend_from_slice(&n_slots.to_le_bytes());
        buf.extend_from_slice(&(self.n_features as u32).to_le_bytes());

        for (slot_id, entry_opt) in self.slots.iter().enumerate() {
            let Some(entry) = entry_opt else {
                continue;
            };
            buf.extend_from_slice(&(slot_id as u32).to_le_bytes());
            buf.extend_from_slice(&(entry.n_features as u32).to_le_bytes());
            for fi in 0..entry.n_features {
                let name = entry
                    .feature_names
                    .get(fi)
                    .map(|s| s.as_str())
                    .unwrap_or_else(|| base_feature_name_for_slot(slot_id as u8, fi));
                let nb = name.as_bytes();
                let slen = nb.len().min(u16::MAX as usize) as u16;
                buf.extend_from_slice(&slen.to_le_bytes());
                buf.extend_from_slice(&nb[..slen as usize]);
            }
            for gbdt in [&entry.q25, &entry.q50] {
                buf.extend_from_slice(&gbdt.baseline.to_le_bytes());
                buf.extend_from_slice(&(gbdt.tree_offsets.len() as u32).to_le_bytes());
                buf.extend_from_slice(&(gbdt.nodes.len() as u32).to_le_bytes());
                for &off in &gbdt.tree_offsets {
                    buf.extend_from_slice(&off.to_le_bytes());
                }
                for nd in &gbdt.nodes {
                    let is_leaf = if nd.is_leaf != 0 { 1u8 } else { 0u8 };
                    let feat = if is_leaf != 0 { 0u16 } else { nd.feat };
                    let left = if is_leaf != 0 { 0u32 } else { nd.left };
                    let right = if is_leaf != 0 { 0u32 } else { nd.right };
                    buf.push(is_leaf);
                    buf.push(0u8);
                    buf.extend_from_slice(&feat.to_le_bytes());
                    buf.extend_from_slice(&left.to_le_bytes());
                    buf.extend_from_slice(&right.to_le_bytes());
                    buf.extend_from_slice(&nd.val_or_thr.to_le_bytes());
                }
            }
            if let Some(ref knn) = entry.knn
                && !knn.feat_indices.is_empty()
                && knn.n_samples > 0
            {
                let n_dims = knn.feat_indices.len().min(u16::MAX as usize) as u16;
                buf.extend_from_slice(&n_dims.to_le_bytes());
                buf.extend_from_slice(&(knn.n_samples as u32).to_le_bytes());
                for &fi in &knn.feat_indices[..n_dims as usize] {
                    buf.extend_from_slice(&fi.to_le_bytes());
                }
                for &m in &knn.feat_mean[..n_dims as usize] {
                    buf.extend_from_slice(&m.to_le_bytes());
                }
                for &s in &knn.feat_inv_std[..n_dims as usize] {
                    buf.extend_from_slice(&s.to_le_bytes());
                }
                for &z in &knn.sample_z[..knn.n_samples * (n_dims as usize)] {
                    buf.extend_from_slice(&z.to_le_bytes());
                }
                for &p in &knn.sample_price_d[..knn.n_samples] {
                    buf.extend_from_slice(&p.to_le_bytes());
                }
            } else {
                buf.extend_from_slice(&0u16.to_le_bytes());
                buf.extend_from_slice(&0u32.to_le_bytes());
            }
        }
        buf
    }

    /// Atomically serialize and write this bank to disk as a `POE2TR03` binary file.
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

    /// Number of features expected by the loaded model for `slot_id`.
    #[inline]
    pub fn slot_n_features(&self, slot_id: usize) -> Option<usize> {
        self.slots.get(slot_id)?.as_ref().map(|s| s.n_features)
    }

    /// Ordered feature names for `slot_id`, if loaded.
    pub fn slot_feature_names(&self, slot_id: usize) -> Option<&[String]> {
        self.slots
            .get(slot_id)?
            .as_ref()
            .map(|s| s.feature_names.as_slice())
    }

    #[inline]
    pub fn predict(&self, slot_id: usize, x: &[f64]) -> Option<(f64, f64)> {
        let entry = self.slots.get(slot_id)?.as_ref()?;
        let p30 = entry.q25.predict_log(x).clamp(0.0, 7.0).exp_m1();
        let p50_raw = entry.q50.predict_log(x).clamp(0.0, 7.0).exp_m1();
        let p50 = if p50_raw > p30 { p50_raw } else { p30 };
        Some((p30, p50))
    }

    #[inline]
    pub fn predict_256(&self, slot_id: usize, x: &[f64; MAX_SLOT_FEATURES]) -> Option<(f64, f64)> {
        let entry = self.slots.get(slot_id)?.as_ref()?;
        let p30 = entry.q25.predict_log_256(x).clamp(0.0, 7.0).exp_m1();
        let p50_raw = entry.q50.predict_log_256(x).clamp(0.0, 7.0).exp_m1();
        let p50 = if p50_raw > p30 { p50_raw } else { p30 };
        Some((p30, p50))
    }

    /// Fast median-only prediction for inner Expectimax leaves (skips `q25` 150-tree ensemble).
    #[inline]
    pub fn predict_q50_256(&self, slot_id: usize, x: &[f64; MAX_SLOT_FEATURES]) -> Option<f64> {
        let entry = self.slots.get(slot_id)?.as_ref()?;
        Some(entry.q50.predict_log_256(x).clamp(0.0, 7.0).exp_m1())
    }

    /// Fast `<0.5ms` feature-space k-NN local comp density query for `(slot_id, feat_vec)`.
    pub fn local_comp_density(&self, slot_id: usize, x: &[f64]) -> LocalCompDensity {
        self.slots
            .get(slot_id)
            .and_then(|s| s.as_ref())
            .and_then(|entry| entry.knn.as_ref())
            .map(|knn| knn.query(x))
            .unwrap_or_default()
    }

    /// Leave-one-out feature attribution showing what drives an item's estimated median Divine price.
    pub fn explain_one(&self, slot_id: usize, x: &[f64], top_k: usize) -> Vec<PriceAttr> {
        let Some(entry) = self.slots.get(slot_id).and_then(|s| s.as_ref()) else {
            return Vec::new();
        };
        let n_len = x.len().min(entry.n_features).min(MAX_SLOT_FEATURES);
        let mut x_mod = [0.0f64; MAX_SLOT_FEATURES];
        x_mod[..n_len].copy_from_slice(&x[..n_len]);
        let Some((_, full_v)) = self.predict_256(slot_id, &x_mod) else {
            return Vec::new();
        };
        let mut out: Vec<(usize, PriceAttr)> = Vec::new();
        for fi in 0..n_len {
            let val = x_mod[fi];
            if val <= 0.0 {
                continue;
            }
            x_mod[fi] = 0.0;
            if let Some((_, mod_v)) = self.predict_256(slot_id, &x_mod) {
                let delta = ((full_v - mod_v) * 100.0).round() * 0.01;
                if delta.abs() >= 0.05 {
                    let fname = entry
                        .feature_names
                        .get(fi)
                        .map(|s| s.as_str())
                        .unwrap_or_else(|| base_feature_name_for_slot(slot_id as u8, fi));
                    out.push((
                        fi,
                        PriceAttr {
                            feature: fname.to_string(),
                            label: feature_label_for_slot(slot_id as u8, fi, fname),
                            value: (val * 10.0).round() * 0.1,
                            delta_d: delta,
                        },
                    ));
                }
            }
            x_mod[fi] = val;
        }
        out.sort_by(|a, b| {
            b.1.delta_d
                .total_cmp(&a.1.delta_d)
                .then_with(|| a.0.cmp(&b.0))
        });
        out.into_iter().take(top_k).map(|(_, attr)| attr).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_single_gbdt(base: f64, feat: u16, thr: f64, left_v: f64, right_v: f64) -> SingleGbdt {
        let nodes = vec![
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
        ];
        let compact_nodes = SingleGbdt::build_compact_nodes(&nodes);
        SingleGbdt {
            baseline: base,
            tree_offsets: vec![0],
            nodes,
            compact_nodes,
        }
    }

    #[test]
    fn poe2tr03_byte_roundtrip_zero_diff() {
        let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
        let m1 = sample_single_gbdt(0.5, 0, 200.0, -0.2, 0.4);
        let m2 = sample_single_gbdt(0.7, 6, 30.0, -0.1, 0.6);
        let q50 = SingleGbdt::fuse_bagged(&[m1.clone(), m2.clone()]);
        let q25 = sample_single_gbdt(0.3, 0, 200.0, -0.15, 0.25);
        let mut fnames0: Vec<String> = FEATURE_NAMES.iter().map(|s| s.to_string()).collect();
        fnames0.push("mod:MovementVelocity".to_string());
        slots[0] = Some(SlotGbdt {
            n_features: fnames0.len(),
            feature_names: fnames0,
            q25: q25.clone(),
            q50: q50.clone(),
            knn: Some(SlotKnnIndex {
                feat_indices: vec![0, 6],
                feat_mean: vec![200.0, 25.0],
                feat_inv_std: vec![0.01, 0.1],
                n_samples: 2,
                sample_z: vec![0.0, 0.5, 1.0, 1.0],
                sample_price_d: vec![3.5, 9.0],
            }),
        });
        let mut fnames5: Vec<String> = FEATURE_NAMES.iter().map(|s| s.to_string()).collect();
        fnames5.push("mod:tpl:minions have #% increased maximum life".to_string());
        slots[5] = Some(SlotGbdt {
            n_features: fnames5.len(),
            feature_names: fnames5,
            q25,
            q50,
            knn: None,
        });

        let bank = GbdtBank {
            slots,
            n_features: N_BASE_FEATURES,
        };
        let bytes = bank.to_bytes();
        assert_eq!(&bytes[0..8], b"POE2TR04");
        let loaded = GbdtBank::load_from_bytes(&bytes).expect("roundtrip load");
        assert_eq!(loaded.loaded_slot_count(), 2);
        assert_eq!(loaded.n_features, N_BASE_FEATURES);
        assert_eq!(loaded.slot_n_features(0), Some(N_BASE_FEATURES + 1));
        assert_eq!(
            loaded.slot_feature_names(5).unwrap().last().unwrap(),
            "mod:tpl:minions have #% increased maximum life"
        );
        assert_eq!(
            loaded.slots[0].as_ref().unwrap().knn,
            bank.slots[0].as_ref().unwrap().knn
        );
        assert!(loaded.slots[5].as_ref().unwrap().knn.is_none());

        // Exact 0.000000 prediction diff across probe points and exact bagged average check.
        for es in [0.0, 199.9, 200.0, 200.1, 500.0] {
            for ms in [0.0, 30.0, 35.0] {
                let mut x = vec![0.0f64; N_BASE_FEATURES + 1];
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
