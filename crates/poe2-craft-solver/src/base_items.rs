//! Data-driven PoE2 1.0 canonical equipable base item table.
//!
//! Embedded at compile time via `include_str!("../../../data/base_items_1_0.json")` so the crate
//! works completely standalone with zero disk configuration, while also supporting an optional
//! JSON override via [`init_base_items_from_file`] or the `POE2_BASE_ITEMS_PATH` environment
//! variable.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const EMBEDDED_BASE_ITEMS_JSON: &str = include_str!("../../../data/base_items_1_0.json");

/// Canonical Q0 stats for one released PoE2 1.0 equipable base item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseItemSpec {
    pub name: String,
    pub item_class: String,
    #[serde(default)]
    pub es: f64,
    #[serde(default)]
    pub ev: f64,
    #[serde(default)]
    pub ar: f64,
    #[serde(default)]
    pub phys_min: f64,
    #[serde(default)]
    pub phys_max: f64,
    #[serde(default)]
    pub aps: f64,
    #[serde(default)]
    pub crit: f64,
}

impl BaseItemSpec {
    /// Base Q0 physical DPS (`0.5 * (phys_min + phys_max) * aps`), or `0.0` for non-weapons.
    pub fn base_phys_dps(&self) -> f64 {
        if self.aps > 0.0 && (self.phys_min > 0.0 || self.phys_max > 0.0) {
            0.5 * (self.phys_min + self.phys_max) * self.aps
        } else {
            0.0
        }
    }
}

#[derive(Deserialize)]
struct RawBaseItemRecord {
    item_class: String,
    #[serde(default)]
    es: f64,
    #[serde(default)]
    ev: f64,
    #[serde(default)]
    ar: f64,
    #[serde(default)]
    phys_min: f64,
    #[serde(default)]
    phys_max: f64,
    #[serde(default)]
    aps: f64,
    #[serde(default)]
    crit: f64,
}

#[derive(Deserialize)]
struct RawBaseItemsFile {
    items: HashMap<String, RawBaseItemRecord>,
}

/// Class-relative defence/pDPS ratio threshold (`>= 92%` of class+profile max) defining a
/// top-tier crafting base dynamically from `base_items_1_0.json` (zero hardcoded base names).
pub const TOP_TIER_BASE_RATIO: f64 = 0.92;

/// Indexed PoE2 1.0 base-item database supporting O(1) case-insensitive lookup, longest
/// word-bounded canonical base extraction, and class-relative base-tier percentiles.
#[derive(Clone, Debug, Default)]
pub struct BaseItemsDb {
    /// All canonical base specs sorted by descending name byte length (tie-broken alphabetically).
    specs: Vec<BaseItemSpec>,
    /// Lowercase canonical base name -> index into `specs`.
    by_lower: HashMap<String, usize>,
    /// `(lowercase_name, spec_idx)` sorted in exact `specs` order (longest-first).
    names_lower_desc: Vec<(String, usize)>,
    /// `(lowercase_item_class, (has_es, has_ev, has_ar)) -> max (es + ev + ar)` in that class & defence profile.
    max_def_by_class_profile: HashMap<(String, (bool, bool, bool)), f64>,
    /// `lowercase_item_class -> max base_phys_dps()` for attack weapon classes.
    max_pdps_by_class: HashMap<String, f64>,
}

impl BaseItemsDb {
    /// Parse a `base_items_1_0.json` payload into an indexed `BaseItemsDb`.
    pub fn from_json_str(json: &str) -> Result<Self, String> {
        let raw: RawBaseItemsFile =
            serde_json::from_str(json).map_err(|e| format!("base_items json parse error: {e}"))?;

        let mut specs: Vec<BaseItemSpec> = raw
            .items
            .into_iter()
            .filter_map(|(name, rec)| {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Some(BaseItemSpec {
                    name: trimmed.to_string(),
                    item_class: rec.item_class,
                    es: rec.es,
                    ev: rec.ev,
                    ar: rec.ar,
                    phys_min: rec.phys_min,
                    phys_max: rec.phys_max,
                    aps: rec.aps,
                    crit: rec.crit,
                })
            })
            .collect();

        // Sort longest name first so substring scans immediately prefer the most specific base
        // (e.g. "Runeforged Skycrown Tiara" > "Skycrown Tiara", "Ruby Ring" > "Ruby").
        specs.sort_by(|a, b| b.name.len().cmp(&a.name.len()).then_with(|| a.name.cmp(&b.name)));

        let mut by_lower = HashMap::with_capacity(specs.len());
        let mut names_lower_desc = Vec::with_capacity(specs.len());
        let mut max_def_by_class_profile: HashMap<(String, (bool, bool, bool)), f64> =
            HashMap::new();
        let mut max_pdps_by_class: HashMap<String, f64> = HashMap::new();
        for (idx, spec) in specs.iter().enumerate() {
            let low = spec.name.to_ascii_lowercase();
            by_lower.insert(low.clone(), idx);
            names_lower_desc.push((low, idx));

            let ic_low = spec.item_class.trim().to_ascii_lowercase();
            let def_sum = spec.es + spec.ev + spec.ar;
            if def_sum > 0.0 {
                let prof = (spec.es > 0.0, spec.ev > 0.0, spec.ar > 0.0);
                let entry = max_def_by_class_profile.entry((ic_low.clone(), prof)).or_insert(0.0);
                if def_sum > *entry {
                    *entry = def_sum;
                }
            }
            let pdps = spec.base_phys_dps();
            if pdps > 0.0 {
                let entry = max_pdps_by_class.entry(ic_low).or_insert(0.0);
                if pdps > *entry {
                    *entry = pdps;
                }
            }
        }

        Ok(Self {
            specs,
            by_lower,
            names_lower_desc,
            max_def_by_class_profile,
            max_pdps_by_class,
        })
    }

    /// Load a `base_items_1_0.json` file from disk.
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let txt = fs::read_to_string(path)
            .map_err(|e| format!("failed reading base items '{}': {e}", path.display()))?;
        Self::from_json_str(&txt)
    }

    /// Number of canonical base items loaded.
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// Whether the database has no entries.
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// Iterate over all loaded base item specs.
    pub fn all(&self) -> &[BaseItemSpec] {
        &self.specs
    }

    /// Lookup a base item by exact name (case-insensitive, stripping `"Exceptional "` /
    /// `"Superior "` prefixes).
    pub fn lookup(&self, name: &str) -> Option<&BaseItemSpec> {
        let clean = strip_base_prefixes(name);
        if clean.is_empty() {
            return None;
        }
        let low = clean.to_ascii_lowercase();
        self.by_lower.get(&low).map(|&idx| &self.specs[idx])
    }

    /// Strip `"Exceptional "` / `"Superior "` prefixes and return the longest canonical base name
    /// matching on word boundaries inside a Normal/Magic/Rare item header line.
    pub fn extract_canonical_base(&self, raw_line: &str) -> Option<&str> {
        self.extract_canonical_base_for_class(raw_line, "")
    }

    /// Like [`Self::extract_canonical_base`], but prefers canonical bases whose `item_class`
    /// matches `item_class` (case-insensitively) when non-empty, preventing cross-class collisions
    /// such as Magic `"Sapphire Sabre"` (`One Hand Swords`) matching `"Sapphire"` (`Jewels`).
    pub fn extract_canonical_base_for_class(&self, raw_line: &str, item_class: &str) -> Option<&str> {
        let clean = strip_base_prefixes(raw_line);
        if clean.is_empty() {
            return None;
        }
        let low = clean.to_ascii_lowercase();
        let ic_trim = item_class.trim();
        if let Some(&idx) = self.by_lower.get(&low) {
            return Some(self.specs[idx].name.as_str());
        }
        if !ic_trim.is_empty() {
            for (needle, idx) in &self.names_lower_desc {
                if self.specs[*idx].item_class.eq_ignore_ascii_case(ic_trim)
                    && needle.len() <= low.len()
                    && contains_word_bounded(&low, needle)
                {
                    return Some(self.specs[*idx].name.as_str());
                }
            }
        }
        for (needle, idx) in &self.names_lower_desc {
            if needle.len() <= low.len() && contains_word_bounded(&low, needle) {
                return Some(self.specs[*idx].name.as_str());
            }
        }
        None
    }

    /// Maximum combined Q0 defence `(es + ev + ar)` for `item_class` matching defence profile
    /// `(has_es, has_ev, has_ar)`, or `0.0` if no bases match.
    pub fn max_def_for_class_profile(
        &self,
        item_class: &str,
        has_es: bool,
        has_ev: bool,
        has_ar: bool,
    ) -> f64 {
        let ic_low = item_class.trim().to_ascii_lowercase();
        self.max_def_by_class_profile
            .get(&(ic_low, (has_es, has_ev, has_ar)))
            .copied()
            .unwrap_or(0.0)
    }

    /// Maximum Q0 base physical DPS for an attack weapon `item_class`, or `0.0` if non-weapon.
    pub fn max_pdps_for_class(&self, item_class: &str) -> f64 {
        let ic_low = item_class.trim().to_ascii_lowercase();
        self.max_pdps_by_class.get(&ic_low).copied().unwrap_or(0.0)
    }

    /// Class-relative base stat ratio in `0.0..=1.0` for `base_name` against the highest Q0 base
    /// in the same `item_class` and defence profile (or weapon class pDPS).
    pub fn base_tier_ratio_by_name(&self, base_name: &str) -> Option<f64> {
        let spec = self.lookup(base_name)?;
        let def_sum = spec.es + spec.ev + spec.ar;
        if def_sum > 0.0 {
            let max_d = self.max_def_for_class_profile(
                &spec.item_class,
                spec.es > 0.0,
                spec.ev > 0.0,
                spec.ar > 0.0,
            );
            if max_d > 0.0 {
                return Some((def_sum / max_d).clamp(0.0, 1.0));
            }
        }
        let pdps = spec.base_phys_dps();
        if pdps > 0.0 {
            let max_p = self.max_pdps_for_class(&spec.item_class);
            if max_p > 0.0 {
                return Some((pdps / max_p).clamp(0.0, 1.0));
            }
        }
        None
    }

    /// True iff `base_name` is in the top tier (`>= 92%` of class+profile max Q0 defence or pDPS).
    pub fn is_top_tier_base_name(&self, base_name: &str) -> bool {
        self.base_tier_ratio_by_name(base_name)
            .is_some_and(|r| r >= TOP_TIER_BASE_RATIO)
    }

    /// Return the highest-Q0-defence (or highest-Q0-pDPS for attack weapons) base spec in the same
    /// `item_class` and `(es > 0, ev > 0, ar > 0)` profile as `base_name` — 100% data-driven from
    /// `base_items_1_0.json` (zero hardcoded base names).
    pub fn top_base_for_name(&self, base_name: &str) -> Option<&BaseItemSpec> {
        let spec = self.lookup(base_name)?;
        let def_sum = spec.es + spec.ev + spec.ar;
        if def_sum > 0.0 {
            let prof = (spec.es > 0.0, spec.ev > 0.0, spec.ar > 0.0);
            return self
                .specs
                .iter()
                .filter(|s| {
                    s.item_class.eq_ignore_ascii_case(&spec.item_class)
                        && (s.es > 0.0, s.ev > 0.0, s.ar > 0.0) == prof
                })
                .max_by(|a, b| {
                    (a.es + a.ev + a.ar)
                        .total_cmp(&(b.es + b.ev + b.ar))
                        .then_with(|| a.name.cmp(&b.name))
                });
        }
        let pdps = spec.base_phys_dps();
        if pdps > 0.0 {
            return self
                .specs
                .iter()
                .filter(|s| s.item_class.eq_ignore_ascii_case(&spec.item_class))
                .max_by(|a, b| {
                    a.base_phys_dps()
                        .total_cmp(&b.base_phys_dps())
                        .then_with(|| a.name.cmp(&b.name))
                });
        }
        None
    }
}

/// Map an [`crate::state::ItemMeta`] to its canonical `base_items_1_0.json` `item_class` string.
pub fn item_class_for_meta(meta: &crate::state::ItemMeta) -> Option<&'static str> {
    use crate::state::*;
    if let Some(sk) = meta.canonical_slot_key() {
        let low = sk.to_ascii_lowercase();
        if low.starts_with("body armour") {
            return Some("Body Armours");
        }
        if low.starts_with("boots") {
            return Some("Boots");
        }
        if low.starts_with("gloves") {
            return Some("Gloves");
        }
        if low.starts_with("helmet") {
            return Some("Helmets");
        }
        if low == "focus" {
            return Some("Foci");
        }
        if low == "buckler" {
            return Some("Bucklers");
        }
        if low.contains("shield") || low == "targe" {
            return Some("Shields");
        }
        if low == "two-hand sword" {
            return Some("Two Hand Swords");
        }
        if low == "one-hand sword" {
            return Some("One Hand Swords");
        }
        if low == "two-hand mace" {
            return Some("Two Hand Maces");
        }
        if low == "one-hand mace" {
            return Some("One Hand Maces");
        }
        if low == "two-hand axe" {
            return Some("Two Hand Axes");
        }
        if low == "one-hand axe" {
            return Some("One Hand Axes");
        }
        if low == "crossbow" {
            return Some("Crossbows");
        }
        if low == "bow" {
            return Some("Bows");
        }
        if low == "quarterstaff" {
            return Some("Quarterstaves");
        }
        if low == "talisman" {
            return Some("Talismans");
        }
        if low == "spear" {
            return Some("Spears");
        }
        if low == "dagger" {
            return Some("Daggers");
        }
        if low == "claw" {
            return Some("Claws");
        }
        if low == "flail" {
            return Some("Flails");
        }
        if low == "trap" || low == "traps" {
            return Some("Traps");
        }
    }
    match meta.slot_id {
        SLOT_BODY => Some("Body Armours"),
        SLOT_BOOTS => Some("Boots"),
        SLOT_GLOVES => Some("Gloves"),
        SLOT_HELMET => Some("Helmets"),
        SLOT_FOCUS => Some("Foci"),
        SLOT_SHIELD => Some("Shields"),
        SLOT_BOW => Some("Bows"),
        SLOT_CROSSBOW => Some("Crossbows"),
        SLOT_QUARTERSTAFF => Some("Quarterstaves"),
        SLOT_SPEAR => Some("Spears"),
        SLOT_SWORD => Some("Two Hand Swords"),
        SLOT_MACE => Some("Two Hand Maces"),
        _ => None,
    }
}

/// Class-relative base stat ratio in `0.0..=1.0` for `meta` against `base_items_db()`.
pub fn base_tier_ratio_for_meta(meta: &crate::state::ItemMeta) -> Option<f64> {
    let ic = item_class_for_meta(meta)?;
    let db = base_items_db();
    let def_sum = (meta.base_es.max(0) + meta.base_ev.max(0) + meta.base_ar.max(0)) as f64;
    if def_sum > 0.0 {
        let max_d = db.max_def_for_class_profile(
            ic,
            meta.base_es > 0,
            meta.base_ev > 0,
            meta.base_ar > 0,
        );
        if max_d > 0.0 {
            return Some((def_sum / max_d).clamp(0.0, 1.0));
        }
    }
    if meta.base_aps > 0.0 && meta.base_phys_avg_dmg > 0.0 {
        let pdps = meta.base_phys_avg_dmg * meta.base_aps;
        let max_p = db.max_pdps_for_class(ic);
        if max_p > 0.0 {
            return Some((pdps / max_p).clamp(0.0, 1.0));
        }
    }
    None
}

/// True iff `meta` is a top-tier base (`base_def >= 0.92 * max_def_in_class_and_profile`)
/// computed dynamically from `base_items_1_0.json` (zero hardcoded base names or thresholds).
pub fn is_top_tier_base(meta: &crate::state::ItemMeta) -> bool {
    base_tier_ratio_for_meta(meta).is_some_and(|r| r >= TOP_TIER_BASE_RATIO)
}

/// True iff `base_name` is a top-tier base (`>= 0.92 * max_def` or `max_pdps`) in `base_items_1_0.json`.
pub fn is_top_tier_base_name(base_name: &str) -> bool {
    base_items_db().is_top_tier_base_name(base_name)
}

/// Strip leading `"Exceptional "` and `"Superior "` item-quality prefixes (case-insensitive).
pub fn strip_base_prefixes(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        let low = s.to_ascii_lowercase();
        if low.starts_with("exceptional ") {
            s = s["exceptional".len()..].trim_start();
        } else if low.starts_with("superior ") {
            s = s["superior".len()..].trim_start();
        } else {
            break;
        }
    }
    s
}

fn contains_word_bounded(hay: &str, needle: &str) -> bool {
    if needle.is_empty() || needle.len() > hay.len() {
        return false;
    }
    let bytes = hay.as_bytes();
    let nlen = needle.len();
    let mut start = 0usize;
    while let Some(rel) = hay[start..].find(needle) {
        let pos = start + rel;
        let end = pos + nlen;
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        let step = hay[pos..].chars().next().map_or(1, char::len_utf8);
        start = pos + step;
    }
    false
}

static BASE_ITEMS_DB: OnceLock<BaseItemsDb> = OnceLock::new();

/// Optionally initialize the global base-items database from a custom JSON file on disk before
/// first access. Returns an error if the file cannot be loaded or the DB is already initialized.
pub fn init_base_items_from_file(path: &Path) -> Result<&'static BaseItemsDb, String> {
    let db = BaseItemsDb::load_from_file(path)?;
    BASE_ITEMS_DB
        .set(db)
        .map_err(|_| "base_items_db is already initialized".to_string())?;
    Ok(base_items_db())
}

/// Return the global PoE2 1.0 base-items database.
///
/// If `POE2_BASE_ITEMS_PATH` is set and points to a valid JSON file, that override is loaded;
/// otherwise the compile-time embedded `data/base_items_1_0.json` is parsed once into a static
/// `OnceLock`.
pub fn base_items_db() -> &'static BaseItemsDb {
    BASE_ITEMS_DB.get_or_init(|| {
        if let Ok(override_path) = std::env::var("POE2_BASE_ITEMS_PATH") {
            let p = Path::new(&override_path);
            if p.is_file()
                && let Ok(db) = BaseItemsDb::load_from_file(p)
            {
                return db;
            }
        }
        BaseItemsDb::from_json_str(EMBEDDED_BASE_ITEMS_JSON).unwrap_or_default()
    })
}

/// Lookup a canonical PoE2 1.0 base item by name (case-insensitive, stripping `"Exceptional "` /
/// `"Superior "` prefixes).
pub fn lookup_base(name: &str) -> Option<&'static BaseItemSpec> {
    base_items_db().lookup(name)
}

/// Strip `"Exceptional "` / `"Superior "` and extract the longest canonical PoE2 1.0 base name
/// contained on word boundaries in any Normal/Magic/Rare item header line.
pub fn extract_canonical_base(raw_line: &str) -> Option<&'static str> {
    base_items_db().extract_canonical_base(raw_line)
}

/// Like [`extract_canonical_base`], preferring canonical bases whose `item_class` matches `item_class`.
pub fn extract_canonical_base_for_class(raw_line: &str, item_class: &str) -> Option<&'static str> {
    base_items_db().extract_canonical_base_for_class(raw_line, item_class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_full_poe2_1_0_base_table() {
        let db = base_items_db();
        assert!(
            db.len() >= 300,
            "expected >= 300 PoE2 1.0 equipable bases, got {}",
            db.len()
        );
        assert!(
            db.len() >= 1500,
            "expected full PoE2 1.0 equipable catalog (~1800 bases), got {}",
            db.len()
        );
    }

    #[test]
    fn verifies_exact_q0_es_ev_ar_and_weapon_lookups() {
        // Pure-ES Helmets
        let twilight = lookup_base("Twilight Tiara").expect("Twilight Tiara");
        assert_eq!(twilight.item_class, "Helmets");
        assert_eq!(twilight.es, 84.0);

        let skycrown = lookup_base("Skycrown Tiara").expect("Skycrown Tiara");
        assert_eq!(skycrown.item_class, "Helmets");
        assert_eq!(skycrown.es, 90.0);

        let kamasan = lookup_base("Kamasan Tiara").expect("Kamasan Tiara");
        assert_eq!(kamasan.item_class, "Helmets");
        assert_eq!(kamasan.es, 103.0);

        let ancestral = lookup_base("Ancestral Tiara").expect("Ancestral Tiara");
        assert_eq!(ancestral.item_class, "Helmets");
        assert_eq!(ancestral.es, 109.0);

        // Pure-ES Focus (PoE2 1.0 Q0 ES verified against RePoE 1.0.0.2.8 + live market)
        let tasalian = lookup_base("Tasalian Focus").expect("Tasalian Focus");
        assert_eq!(tasalian.item_class, "Foci");
        assert_eq!(tasalian.es, 91.0);

        // Pure-ES Boots
        assert_eq!(lookup_base("Sekhema Sandals").unwrap().es, 83.0);
        assert_eq!(lookup_base("Sandsworn Sandals").unwrap().es, 78.0);
        assert_eq!(lookup_base("Luxurious Slippers").unwrap().es, 73.0);
        assert_eq!(lookup_base("Bound Sandals").unwrap().es, 68.0);

        // Pure-ES Gloves & Body Armour
        assert_eq!(lookup_base("Sirenscale Gloves").unwrap().es, 54.0);
        assert_eq!(lookup_base("Vaal Gloves").unwrap().es, 51.0);
        assert_eq!(lookup_base("Grim Gloves").unwrap().es, 45.0);
        assert_eq!(lookup_base("Vile Robe").unwrap().es, 171.0);

        // EV / AR / Hybrid bases
        let cuffs = lookup_base("Adherent Cuffs").expect("Adherent Cuffs");
        assert_eq!(cuffs.item_class, "Gloves");
        assert_eq!(cuffs.es, 27.0);
        assert_eq!(cuffs.ar, 98.0);

        let gauntlets = lookup_base("Ancient Gauntlets").expect("Ancient Gauntlets");
        assert_eq!(gauntlets.ev, 81.0);
        assert_eq!(gauntlets.ar, 89.0);

        // Weapon stats
        let gemini = lookup_base("Gemini Bow").expect("Gemini Bow");
        assert_eq!(gemini.item_class, "Bows");
        assert_eq!(gemini.phys_min, 39.0);
        assert_eq!(gemini.phys_max, 72.0);
        assert!((gemini.aps - 1.15).abs() < 1e-6);
        assert!((gemini.crit - 5.0).abs() < 1e-6);
        assert!(gemini.base_phys_dps() > 60.0);

        // Jewellery + Prefix-stripped & case-insensitive lookup
        assert_eq!(lookup_base("Mnemonic Ring").unwrap().item_class, "Rings");
        assert_eq!(lookup_base("Exceptional Skycrown Tiara").unwrap().es, 90.0);
        assert_eq!(lookup_base("superior sekhema sandals").unwrap().es, 83.0);
        assert!(lookup_base("Unknown Custom Hood").is_none());
    }

    #[test]
    fn extracts_canonical_base_from_magic_normal_and_exceptional_headers() {
        let cases = [
            ("Hoarder's Skycrown Tiara of Expulsion", Some("Skycrown Tiara")),
            ("Blazing Twilight Tiara of the Maelstrom", Some("Twilight Tiara")),
            ("Unfaltering Kamasan Tiara", Some("Kamasan Tiara")),
            ("Mazarine Skycrown Tiara of Archaeology", Some("Skycrown Tiara")),
            ("Exceptional Skycrown Tiara", Some("Skycrown Tiara")),
            ("Superior Exceptional Sekhema Sandals", Some("Sekhema Sandals")),
            ("Tasalian Focus", Some("Tasalian Focus")),
            ("Mnemonic Ring", Some("Mnemonic Ring")),
            ("Blazing Ruby Ring of Expulsion", Some("Ruby Ring")),
            ("Blazing Fists of Stone of Expulsion", Some("Fists of Stone")),
            ("Blazing Runeforged Skycrown Tiara of Archaeology", Some("Runeforged Skycrown Tiara")),
            ("Unknown Custom Hood", None),
            ("Blistering Unknown Boots of Speed", None),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                extract_canonical_base(raw),
                expected,
                "extract_canonical_base({raw:?})"
            );
        }
    }

    #[test]
    fn custom_json_override_parses_cleanly() {
        let json = r#"{
            "items": {
                "Custom Tiara": {"item_class": "Helmets", "es": 111},
                "Custom Bow": {"item_class": "Bows", "phys_min": 50, "phys_max": 100, "aps": 1.5, "crit": 6.5}
            }
        }"#;
        let db = BaseItemsDb::from_json_str(json).expect("parse custom override json");
        assert_eq!(db.len(), 2);
        assert_eq!(db.lookup("Exceptional Custom Tiara").unwrap().es, 111.0);
        assert_eq!(
            db.extract_canonical_base("Blazing Custom Bow of Mastery"),
            Some("Custom Bow")
        );
    }

    #[test]
    fn poe2_1_0_1_enriched_amulets_and_runeforged_exquisite_vest() {
        let crimson = lookup_base("Enriched Crimson Amulet")
            .expect("Enriched Crimson Amulet must exist in base_items_1_0.json");
        assert_eq!(crimson.item_class, "Amulets");
        assert_eq!(
            extract_canonical_base("Exceptional Enriched Crimson Amulet"),
            Some("Enriched Crimson Amulet")
        );

        let bloodstone = lookup_base("Enriched Bloodstone Amulet")
            .expect("Enriched Bloodstone Amulet must exist in base_items_1_0.json");
        assert_eq!(bloodstone.item_class, "Amulets");
        assert_eq!(
            extract_canonical_base("Superior Enriched Bloodstone Amulet"),
            Some("Enriched Bloodstone Amulet")
        );

        // PoE2 1.0.1: Runeforged Exquisite Vest grants 340 Evasion (was 187) and 0 ES (fixed ES bug).
        let vest = lookup_base("Runeforged Exquisite Vest")
            .expect("Runeforged Exquisite Vest must exist in base_items_1_0.json");
        assert_eq!(vest.item_class, "Body Armours");
        assert_eq!(vest.ev, 340.0);
        assert_eq!(vest.es, 0.0);

        // PoE2 1.0.1 Verisium Unique Runeforged weapon upgrade bases (verified from WeaponTypes.datc64)
        for (nm, cls, pmin, pmax, crit) in [
            ("Runeforged Piercing Crossbow", "Crossbows", 27.0, 129.0, 12.0),
            ("Runeforged Shortsword", "One Hand Swords", 74.0, 110.0, 5.0),
            ("Runeforged Sanctuary Sword", "One Hand Swords", 57.0, 95.0, 5.0),
            ("Runeforged Glass Shank", "Daggers", 30.0, 56.0, 15.0),
            ("Runeforged Crone Knife", "Daggers", 27.0, 55.0, 17.0),
            ("Runeforged Bloodletting Dagger", "Daggers", 20.0, 53.0, 16.0),
        ] {
            let b = lookup_base(nm).unwrap_or_else(|| panic!("{nm} must exist in base_items_1_0.json"));
            assert_eq!(b.item_class, cls, "{nm} item_class");
            assert_eq!(b.phys_min, pmin, "{nm} phys_min");
            assert_eq!(b.phys_max, pmax, "{nm} phys_max");
            assert!((b.crit - crit).abs() < 1e-6, "{nm} crit");
        }
    }
}
