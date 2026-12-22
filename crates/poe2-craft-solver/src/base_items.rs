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

/// Indexed PoE2 1.0 base-item database supporting O(1) case-insensitive lookup and longest
/// word-bounded canonical base extraction from Normal/Magic item headers.
#[derive(Clone, Debug)]
pub struct BaseItemsDb {
    /// All canonical base specs sorted by descending name byte length (tie-broken alphabetically).
    specs: Vec<BaseItemSpec>,
    /// Lowercase canonical base name -> index into `specs`.
    by_lower: HashMap<String, usize>,
    /// `(lowercase_name, spec_idx)` sorted in exact `specs` order (longest-first).
    names_lower_desc: Vec<(String, usize)>,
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
        for (idx, spec) in specs.iter().enumerate() {
            let low = spec.name.to_ascii_lowercase();
            by_lower.insert(low.clone(), idx);
            names_lower_desc.push((low, idx));
        }

        Ok(Self {
            specs,
            by_lower,
            names_lower_desc,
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
        BaseItemsDb::from_json_str(EMBEDDED_BASE_ITEMS_JSON)
            .expect("embedded data/base_items_1_0.json must be valid JSON")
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
}
