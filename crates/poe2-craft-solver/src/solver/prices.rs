//! Dynamic crafting currency price map (`SolverPrices`) and currency alias normalization.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Normalize a currency/essence/omen/bone name into a canonical lowercase price-map key.
#[inline]
pub fn normalize_price_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Dynamic crafting currency price map in Chaos Orbs, backed by live `poe.ninja` prices.
///
/// Missing entries return `None` from [`Self::price_chaos`], allowing the solver to gracefully
/// skip unpriced moves instead of inventing stale hardcoded defaults.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SolverPrices {
    pub cpd: f64,
    pub ex_per_div: f64,
    #[serde(default)]
    pub prices_chaos: HashMap<String, f64>,
}

impl Default for SolverPrices {
    fn default() -> Self {
        Self::empty(22.5, 250.0)
    }
}

impl SolverPrices {
    /// Construct an empty price map with the given Divine exchange rates (zero hardcoded currency prices).
    pub fn empty(chaos_per_div: f64, ex_per_div: f64) -> Self {
        let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
            chaos_per_div
        } else {
            22.5
        };
        let epd = if ex_per_div.is_finite() && ex_per_div > 0.0 {
            ex_per_div
        } else {
            250.0
        };
        Self {
            cpd,
            ex_per_div: epd,
            prices_chaos: HashMap::new(),
        }
    }

    /// Alias for [`Self::empty`] with live Divine exchange rates.
    pub fn from_currency_rates(chaos_per_div: f64, ex_per_div: f64) -> Self {
        Self::empty(chaos_per_div, ex_per_div)
    }

    /// Construct from an arbitrary `(name, chaos_price)` iterator (e.g. a live `poe.ninja` `PriceBook`).
    pub fn from_iter<I, S>(chaos_per_div: f64, ex_per_div: f64, iter: I) -> Self
    where
        I: IntoIterator<Item = (S, f64)>,
        S: AsRef<str>,
    {
        let mut pr = Self::empty(chaos_per_div, ex_per_div);
        for (name, chaos) in iter {
            pr.insert(name.as_ref(), chaos);
        }
        pr
    }

    /// Construct from a `HashMap<String, f64>` of `(currency_name, chaos_price)`.
    pub fn from_map(
        chaos_per_div: f64,
        ex_per_div: f64,
        prices_chaos: HashMap<String, f64>,
    ) -> Self {
        Self::from_iter(chaos_per_div, ex_per_div, prices_chaos)
    }

    /// Insert a single currency price in Chaos Orbs (ignored if non-finite or `<= 0`).
    pub fn insert(&mut self, name: &str, chaos: f64) {
        if chaos.is_finite() && chaos > 0.0 {
            let key = normalize_price_key(name);
            if !key.is_empty() {
                self.prices_chaos.insert(key, chaos);
            }
        }
    }

    /// Builder-style helper for inserting a single currency price in Chaos Orbs.
    pub fn with_price(mut self, name: &str, chaos: f64) -> Self {
        self.insert(name, chaos);
        self
    }

    /// Effective Chaos-per-Divine exchange rate (`>= 1.0`).
    #[inline]
    pub fn effective_cpd(&self) -> f64 {
        if self.cpd.is_finite() && self.cpd > 0.0 {
            self.cpd
        } else {
            22.5
        }
    }

    /// Effective Exalted-per-Divine exchange rate (`>= 1.0`).
    #[inline]
    pub fn effective_epd(&self) -> f64 {
        if self.ex_per_div.is_finite() && self.ex_per_div > 0.0 {
            self.ex_per_div
        } else {
            250.0
        }
    }

    /// Number of live-priced currencies currently loaded in the map.
    #[inline]
    pub fn live_count(&self) -> usize {
        self.prices_chaos.len()
    }

    /// Look up a currency's Chaos price by canonical PoE2 name (case-insensitive).
    /// Returns `None` if unpriced (except `"Chaos Orb"` which is `1.0` Chaos by definition).
    /// Zero-allocation stack path for ASCII currency names `<= 96` bytes.
    #[inline]
    pub fn price_chaos(&self, name: &str) -> Option<f64> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() <= 96 && bytes.is_ascii() {
            let mut buf = [0u8; 96];
            for (dst, &b) in buf.iter_mut().zip(bytes.iter()) {
                *dst = b.to_ascii_lowercase();
            }
            let key = std::str::from_utf8(&buf[..bytes.len()]).ok()?;
            if let Some(&v) = self.prices_chaos.get(key)
                && v.is_finite()
                && v > 0.0
            {
                return Some(v);
            }
            if key == "chaos orb" {
                return Some(1.0);
            }
            return None;
        }
        let key = normalize_price_key(trimmed);
        if let Some(&v) = self.prices_chaos.get(&key)
            && v.is_finite()
            && v > 0.0
        {
            return Some(v);
        }
        if key == "chaos orb" {
            return Some(1.0);
        }
        None
    }

    /// Look up the first available Chaos price among a list of alias names.
    pub fn price_chaos_any(&self, names: &[&str]) -> Option<f64> {
        for &name in names {
            if let Some(v) = self.price_chaos(name) {
                return Some(v);
            }
        }
        None
    }

    /// Look up a currency's Divine price (`price_chaos / effective_cpd`).
    pub fn price_div(&self, name: &str) -> Option<f64> {
        self.price_chaos(name).map(|c| c / self.effective_cpd())
    }

    /// Sum Chaos prices for all required currencies; returns `None` if ANY currency is unpriced.
    pub fn sum_chaos(&self, names: &[&str]) -> Option<f64> {
        let mut total = 0.0f64;
        for &name in names {
            total += self.price_chaos(name)?;
        }
        Some(total)
    }

    /// Deterministic self-contained fixture for unit & regression tests (never used as a live fallback).
    pub fn test_fixture() -> Self {
        Self::from_iter(
            22.5,
            250.0,
            [
                ("Omen of Sinistral Exaltation", 0.90),
                ("Omen of Dextral Exaltation", 1.70),
                ("Omen of Greater Exaltation", 0.87),
                ("Greater Exalted Orb", 1.70),
                ("Perfect Exalted Orb", 36.50),
                ("Omen of Dextral Crystallisation", 8.90),
                ("Omen of Sinistral Crystallisation", 5.20),
                ("Essence of Horror", 5.50),
                ("Bloodvial of Eldra", 5.60),
                ("Bloodvial of Sevira", 11.33),
                ("Bloodvial of Rithva", 2.60),
                ("Bloodvial of Komaki", 8.00),
                ("Incurable Hide", 7.90),
                ("Undying Hide", 78.60),
                ("Scarlet Hide", 0.12),
                ("Auric Gold", 35.00),
                ("Eternal Gold", 120.00),
                ("Vermilion Gold", 0.55),
                ("Sanguine Iron", 20.00),
                ("Sovereign Iron", 95.00),
                ("Crimson Iron", 0.11),
                ("Raw Bloodstone", 3.63),
                ("Bloodstone of Sevira", 12.00),
                ("Omen of Dextral Necromancy", 2.14),
                ("Omen of Sinistral Necromancy", 8.59),
                ("Preserved Rib", 1.35),
                ("Preserved Collarbone", 1.50),
                ("Preserved Jawbone", 1.80),
                ("Preserved Cranium", 3.00),
                ("Ancient Rib", 36.90),
                ("Ancient Collarbone", 39.60),
                ("Ancient Jawbone", 100.80),
                ("Gnawed Rib", 0.50),
                ("Gnawed Collarbone", 1.05),
                ("Gnawed Jawbone", 0.55),
                ("Omen of Abyssal Echoes", 63.00),
                ("Omen of Whittling", 61.00),
                ("Greater Chaos Orb", 2.65),
                ("Perfect Chaos Orb", 33.00),
                ("Orb of Annulment", 4.90),
                ("Omen of Sinistral Annulment", 84.80),
                ("Omen of Dextral Annulment", 106.90),
                ("Omen of the Sovereign", 0.06),
                ("Omen of the Liege", 0.08),
                ("Omen of the Blackblooded", 0.85),
                ("Void Flux", 3.15),
                ("Blazing Flux", 2.25),
                ("Chilling Flux", 2.15),
                ("Crackling Flux", 2.12),
                ("Fracturing Orb", 85.00),
                ("Sanguar Thread", 0.10),
                ("Sanguar Oil", 1.54),
                ("Sanguar Resin", 0.43),
                ("Omen of Light", 227.00),
                ("Omen of Sinistral Erasure", 60.50),
                ("Omen of Dextral Erasure", 80.80),
                ("Perfect Essence of Battle", 10.10),
                ("Perfect Essence of Sorcery", 0.30),
                ("Perfect Essence of the Body", 1.20),
                ("Perfect Essence of Ruin", 1.40),
                ("Perfect Essence of Command", 0.80),
                ("Perfect Essence of Haste", 1.50),
                ("Perfect Essence of Seeking", 1.10),
                ("Perfect Essence of Enhancement", 1.30),
                ("Perfect Essence of Alacrity", 1.00),
                ("Perfect Essence of Abrasion", 1.60),
                ("Perfect Essence of Opulence", 2.10),
                ("Essence of Delirium", 5.00),
                ("Essence of Hysteria", 3.50),
                ("Essence of Insanity", 4.00),
                ("Perfect Essence of the Infinite", 2.50),
                ("Perfect Essence of Electricity", 1.20),
                ("Perfect Essence of Flames", 1.20),
                ("Perfect Essence of Ice", 1.20),
                ("Perfect Essence of Insulation", 0.90),
                ("Perfect Essence of Thawing", 0.90),
                ("Perfect Essence of the Mind", 1.10),
                ("Sovereign Alloy", 3.90),
                ("Expansive Alloy", 1.10),
                ("Prismatic Alloy", 1.20),
                ("Adaptive Alloy", 1.40),
                ("Protective Alloy", 1.30),
                ("Runic Alloy", 1.00),
                ("Celestial Alloy", 1.50),
                ("Cyclonic Alloy", 1.20),
                ("Mystic Alloy", 1.40),
                ("Swift Alloy", 1.30),
                ("Transcendent Alloy", 2.20),
                ("The Runebinder's Alloy", 2.80),
                ("The Runefather's Alloy", 3.20),
                ("Omen of Catalysing Exaltation", 2.30),
                ("Flesh Catalyst", 0.25),
                ("Neural Catalyst", 0.25),
                ("Carapace Catalyst", 0.25),
                ("Reaver Catalyst", 0.25),
                ("Sibilant Catalyst", 0.25),
                ("Skittering Catalyst", 0.25),
                ("Adaptive Catalyst", 0.25),
                ("Chayula's Catalyst", 0.25),
                ("Uul-Netol's Catalyst", 0.25),
                ("Xoph's Catalyst", 0.25),
                ("Tul's Catalyst", 0.25),
                ("Esh's Catalyst", 0.25),
                ("Necrotic Catalyst", 0.77),
                ("Greater Orb of Augmentation", 0.07),
                ("Perfect Orb of Augmentation", 4.37),
                ("Greater Orb of Transmutation", 0.05),
                ("Perfect Orb of Transmutation", 1.20),
                ("Greater Regal Orb", 0.25),
                ("Perfect Regal Orb", 3.35),
                ("Armourer's Scrap", 0.15),
                ("Arcanist's Etcher", 0.80),
                ("Blacksmith's Whetstone", 0.15),
                ("Artificer's Orb", 0.45),
                ("Orb of Alchemy", 0.15),
                ("Greater Essence of Opulence", 3.70),
                ("Greater Essence of Haste", 0.80),
                ("Greater Essence of Alacrity", 0.15),
                ("Greater Essence of Abrasion", 0.50),
                ("Greater Essence of Seeking", 0.50),
                ("Greater Essence of Flames", 0.40),
                ("Greater Essence of Ice", 0.40),
                ("Greater Essence of Electricity", 0.40),
                ("Essence of the Breach", 32.0),
                ("Essence of the Abyss", 4.0),
                ("Essence of the Sanguar", 4.50),
                ("Bloodbound Essence", 4.50),
                ("Bat Idol", 18.0),
                ("Greater Iron Rune", 0.81),
                ("Masterwork Rune", 8.00),
                ("Perfect Iron Rune", 20.47),
                ("Astrid's Creativity", 45.0),
            ],
        )
    }
}

