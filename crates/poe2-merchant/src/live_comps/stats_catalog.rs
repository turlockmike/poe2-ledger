//! Dynamic PoE2 1.0 GGG Trade2 static stat catalog (`data/trade2_stats_1_0.json`).
//!
//! Lazily loaded once via [`OnceLock`] (checking `POE2_TRADE2_STATS_PATH` / `data/trade2_stats_1_0.json`
//! first and falling back to the compile-time embedded public catalog), resolving normalized
//! modifier templates to their exact Trade2 stat IDs across `explicit`, `implicit`, `crafted`,
//! `desecrated`, `fractured`, and `pseudo` categories (~92%+ real-world PoE2 1.0 coverage).

#![forbid(unsafe_code)]

use crate::local_model::normalize_mod_key_and_roll;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

const EMBEDDED_TRADE2_STATS_JSON: &str = include_str!("../../../../data/trade2_stats_1_0.json");

const BIT_EXPLICIT: u8 = 1 << 0;
const BIT_IMPLICIT: u8 = 1 << 1;
const BIT_CRAFTED: u8 = 1 << 2;
const BIT_DESECRATED: u8 = 1 << 3;
const BIT_FRACTURED: u8 = 1 << 4;

/// GGG Trade2 stat category prefix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Trade2StatCategory {
    #[default]
    Explicit,
    Implicit,
    Crafted,
    Desecrated,
    Fractured,
    Pseudo,
}

impl Trade2StatCategory {
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Implicit => "implicit",
            Self::Crafted => "crafted",
            Self::Desecrated => "desecrated",
            Self::Fractured => "fractured",
            Self::Pseudo => "pseudo",
        }
    }

    const fn bit(self) -> u8 {
        match self {
            Self::Explicit => BIT_EXPLICIT,
            Self::Implicit => BIT_IMPLICIT,
            Self::Crafted => BIT_CRAFTED,
            Self::Desecrated => BIT_DESECRATED,
            Self::Fractured => BIT_FRACTURED,
            Self::Pseudo => 0,
        }
    }
}

#[derive(Deserialize)]
struct RawTrade2StatsFile {
    #[serde(default)]
    pseudo: HashMap<String, String>,
    #[serde(default)]
    stats: HashMap<String, (String, u8)>,
    #[serde(default)]
    overrides: HashMap<String, HashMap<String, String>>,
}

/// Compact indexed PoE2 1.0 Trade2 stat catalog (`normalized_mod_text -> Trade2 stat ID`).
#[derive(Clone, Debug, Default)]
pub struct Trade2StatCatalog {
    pseudo: HashMap<String, String>,
    stats: HashMap<String, (String, u8)>,
    overrides: HashMap<String, HashMap<String, String>>,
}

static GLOBAL_TRADE2_STATS: OnceLock<Trade2StatCatalog> = OnceLock::new();

/// Normalize a PoE2 modifier string (raw rolled text or `#`-normalized key) into the canonical
/// lowercase lookup key used by `data/trade2_stats_1_0.json`.
pub fn normalize_trade2_stat_text(raw: &str) -> String {
    let (key, _) = normalize_mod_key_and_roll(raw);
    normalize_trade2_template_key(&key)
}

/// Normalize an already `#`-templated modifier key into the lowercase catalog key.
pub(crate) fn normalize_trade2_template_key(key: &str) -> String {
    let replaced = key.replace(" / ", " ").replace('\n', " ");
    let mut collapsed = String::with_capacity(replaced.len());
    let mut last_space = false;
    for ch in replaced.trim().chars() {
        if ch.is_whitespace() {
            if !last_space && !collapsed.is_empty() {
                collapsed.push(' ');
                last_space = true;
            }
        } else {
            collapsed.push(ch.to_ascii_lowercase());
            last_space = false;
        }
    }
    if collapsed.contains("+#") {
        collapsed.replace("+#", "#")
    } else {
        collapsed
    }
}

impl Trade2StatCatalog {
    /// Parse a compact `trade2_stats_1_0.json` payload into an indexed catalog.
    pub fn from_json_str(raw: &str) -> Result<Self> {
        let parsed: RawTrade2StatsFile =
            serde_json::from_str(raw).context("parse trade2_stats_1_0.json")?;
        Ok(Self {
            pseudo: parsed.pseudo,
            stats: parsed.stats,
            overrides: parsed.overrides,
        })
    }

    /// Load a compact `trade2_stats_1_0.json` file from disk.
    pub fn load_from_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read trade2 stat catalog {}", path.display()))?;
        Self::from_json_str(&raw)
    }

    /// Number of unique normalized non-pseudo stat templates in the catalog.
    pub fn len(&self) -> usize {
        self.stats.len()
    }

    /// True if the catalog contains no stat entries.
    pub fn is_empty(&self) -> bool {
        self.stats.is_empty() && self.pseudo.is_empty()
    }

    /// Resolve a single normalized key in `self` for `preferred` category.
    fn lookup_exact(&self, norm_key: &str, preferred: Trade2StatCategory) -> Option<String> {
        if preferred == Trade2StatCategory::Pseudo {
            if let Some(id) = self.pseudo.get(norm_key) {
                return Some(id.clone());
            }
            return self.lookup_exact(norm_key, Trade2StatCategory::Explicit);
        }

        let pref_prefix = preferred.prefix();
        if let Some(ov_map) = self.overrides.get(pref_prefix)
            && let Some(suffix) = ov_map.get(norm_key)
        {
            return Some(format!("{pref_prefix}.{suffix}"));
        }

        if let Some((suffix, mask)) = self.stats.get(norm_key) {
            let bit = preferred.bit();
            if *mask & bit != 0 {
                return Some(format!("{pref_prefix}.{suffix}"));
            }
            // Fall back to explicit if present, else first available category in mask.
            if *mask & BIT_EXPLICIT != 0 {
                return Some(format!("explicit.{suffix}"));
            }
            for cat in [
                Trade2StatCategory::Crafted,
                Trade2StatCategory::Desecrated,
                Trade2StatCategory::Implicit,
                Trade2StatCategory::Fractured,
            ] {
                if *mask & cat.bit() != 0 {
                    return Some(format!("{}.{suffix}", cat.prefix()));
                }
            }
        }
        None
    }

    /// Resolve any PoE2 modifier text (raw rolled line or normalized `#`-template) to its exact
    /// GGG Trade2 stat ID (e.g. `"explicit.stat_1004011302"`).
    ///
    /// Applies general PoE2 text normalizations (stripping clipboard tags / inline roll ranges,
    /// `+#` -> `#`, singular/plural trailing `s`, `"an additional "` -> `"# additional "`,
    /// `"reduced "` -> `"increased "` for Trade2 negative-polarity encodings, and `(local)` /
    /// `(jewel)` / `(charm)` parenthetical suffixes only when the bare key is absent).
    pub fn resolve_stat_id(
        &self,
        mod_text: &str,
        preferred: Trade2StatCategory,
    ) -> Option<String> {
        let norm = normalize_trade2_stat_text(mod_text);
        if norm.is_empty() {
            return None;
        }
        self.resolve_normalized_key(&norm, preferred)
    }

    /// Resolve an already-normalized lowercase template key (`normalize_trade2_stat_text`).
    pub fn resolve_normalized_key(
        &self,
        norm: &str,
        preferred: Trade2StatCategory,
    ) -> Option<String> {
        if norm.is_empty() {
            return None;
        }
        if let Some(id) = self.lookup_exact(norm, preferred) {
            return Some(id);
        }
        if let Some(sing) = norm.strip_suffix('s')
            && let Some(id) = self.lookup_exact(sing, preferred)
        {
            return Some(id);
        }
        if norm.contains("an additional ") {
            let num_form = norm.replace("an additional ", "# additional ");
            let plural_form = format!("{num_form}s");
            if let Some(id) = self.lookup_exact(&plural_form, preferred) {
                return Some(id);
            }
            if let Some(id) = self.lookup_exact(&num_form, preferred) {
                return Some(id);
            }
        }
        if norm.contains("reduced ") {
            let inc_form = norm.replace("reduced ", "increased ");
            if let Some(id) = self.lookup_exact(&inc_form, preferred) {
                return Some(id);
            }
        }
        for tag in [" (local)", " (jewel)", " (charm)"] {
            let with_tag = format!("{norm}{tag}");
            if let Some(id) = self.lookup_exact(&with_tag, preferred) {
                return Some(id);
            }
        }
        None
    }
}

/// Lazily load and return the global PoE2 1.0 [`Trade2StatCatalog`].
///
/// Checks `POE2_TRADE2_STATS_PATH` (if set and readable), then `data/trade2_stats_1_0.json`
/// relative to the current working directory, falling back to the embedded public catalog.
pub fn trade2_stat_catalog() -> &'static Trade2StatCatalog {
    GLOBAL_TRADE2_STATS.get_or_init(|| {
        if let Ok(env_path) = std::env::var("POE2_TRADE2_STATS_PATH") {
            let p = Path::new(env_path.trim());
            if p.is_file()
                && let Ok(cat) = Trade2StatCatalog::load_from_file(p)
            {
                return cat;
            }
        }
        let local_path = Path::new("data").join("trade2_stats_1_0.json");
        if local_path.is_file()
            && let Ok(cat) = Trade2StatCatalog::load_from_file(&local_path)
        {
            return cat;
        }
        Trade2StatCatalog::from_json_str(EMBEDDED_TRADE2_STATS_JSON).unwrap_or_default()
    })
}

/// Fallback static lookup using the legacy verified Trade2 stat constants when a custom/empty
/// catalog is passed or an entry is absent.
fn fallback_static_stat_id(norm: &str, preferred: Trade2StatCategory) -> Option<String> {
    let base: Option<&'static str> = if norm.contains("level of all minion skills") {
        Some(super::STAT_MINION_LVL_EXP)
    } else if norm.contains("level of all melee skills") {
        Some(super::STAT_MELEE_LVL_EXP)
    } else if norm.contains("level of all spell skills") {
        Some(super::STAT_SPELL_LVL_EXP)
    } else if norm.contains("level of all projectile skills") {
        Some(super::STAT_PROJ_LVL_EXP)
    } else if norm.contains("level of all attack skills") {
        Some(super::STAT_ATTACK_LVL_EXP)
    } else if norm.contains("level of all lightning spell skills") {
        Some(super::STAT_LIGHTNING_SPELL_LVL_EXP)
    } else if norm.contains("level of all fire spell skills") {
        Some(super::STAT_FIRE_SPELL_LVL_EXP)
    } else if norm.contains("level of all cold spell skills") {
        Some(super::STAT_COLD_SPELL_LVL_EXP)
    } else if norm.contains("level of all chaos spell skills") {
        Some(super::STAT_CHAOS_SPELL_LVL_EXP)
    } else if norm.contains("level of all physical spell skills") {
        Some(super::STAT_PHYS_SPELL_LVL_EXP)
    } else if norm.contains("increased movement speed") && !norm.contains("minions") {
        Some(super::STAT_MOVEMENT_SPEED)
    } else if norm.contains("increased cast speed") && !norm.contains("minions") {
        Some(super::STAT_CAST_SPEED_EXP)
    } else if norm.contains("increased attack speed") && !norm.contains("minions") {
        Some(super::STAT_ATK_SPEED_EXP)
    } else if norm.contains("increased spell damage") {
        Some(super::STAT_SPELL_DMG_EXP)
    } else if norm.contains("to spirit") && !norm.contains("increased") {
        Some(super::STAT_SPIRIT_EXP)
    } else if norm.contains("rarity of items found") {
        Some(super::STAT_RARITY_EXP)
    } else if norm.contains("to maximum life") && !norm.contains("minions") {
        Some(super::STAT_LIFE_EXP)
    } else if norm.contains("to chaos resistance") && !norm.contains("minions") {
        Some(super::STAT_CHAOS_RES_EXP)
    } else if norm.contains("to fire resistance") && !norm.contains("minions") {
        Some(super::STAT_FIRE_RES_EXP)
    } else if norm.contains("to cold resistance") && !norm.contains("minions") {
        Some(super::STAT_COLD_RES_EXP)
    } else if norm.contains("to lightning resistance") && !norm.contains("minions") {
        Some(super::STAT_LIGHT_RES_EXP)
    } else if norm.contains("to all elemental resistances") && !norm.contains("minions") {
        Some(super::STAT_ALL_ELE_RES_EXP)
    } else {
        None
    };

    let base_id = base?;
    if preferred == Trade2StatCategory::Desecrated
        && let Some(suffix) = base_id.strip_prefix("explicit.")
    {
        return Some(format!("desecrated.{suffix}"));
    }
    if preferred == Trade2StatCategory::Implicit
        && let Some(suffix) = base_id.strip_prefix("explicit.")
    {
        return Some(format!("implicit.{suffix}"));
    }
    Some(base_id.to_string())
}

/// Resolve a PoE2 modifier string to its GGG Trade2 stat ID using `catalog` if present, falling
/// back to the built-in verified stat constants if `catalog` is `None` or missing the entry.
pub fn resolve_trade2_stat_id_with_catalog(
    catalog: Option<&Trade2StatCatalog>,
    mod_text: &str,
    preferred: Trade2StatCategory,
) -> Option<String> {
    let norm = normalize_trade2_stat_text(mod_text);
    if norm.is_empty() {
        return None;
    }
    if let Some(cat) = catalog
        && let Some(id) = cat.resolve_normalized_key(&norm, preferred)
    {
        return Some(id);
    }
    fallback_static_stat_id(&norm, preferred)
}

/// Resolve a PoE2 modifier string to its GGG Trade2 stat ID using the lazily loaded global PoE2
/// 1.0 stat catalog (with built-in constant fallback).
pub fn resolve_trade2_stat_id(mod_text: &str, preferred: Trade2StatCategory) -> Option<String> {
    resolve_trade2_stat_id_with_catalog(Some(trade2_stat_catalog()), mod_text, preferred)
}
