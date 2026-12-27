//! Customizable Item Filter Overlay engine for Path of Exile 2.
//!
//! Loads the shipped PoE2 base-item & normal mod-tier database (`data/items/filter-db.json`),
//! parses hovered tooltips (OCR lines) or `Ctrl+C` clipboard text into structured items with
//! resolved defense profiles and exact mod tiers (`T1`, `T2`, ...) without requiring the Alt key,
//! and evaluates user-defined filter rules to produce custom HUD overlay badges & slot pins.

use crate::market::atomic_write_json;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

// ----------------------------------------------------------------------------- Database Schema

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilterDbFile {
    #[allow(dead_code)]
    schema_version: u32,
    #[serde(default)]
    patch: String,
    bases: Vec<BaseItemDef>,
    mod_groups: HashMap<String, Vec<ModTierDef>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseItemDef {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "c")]
    pub item_class: String,
    #[serde(rename = "m")]
    pub mod_group: String,
    #[serde(rename = "ar", default)]
    pub armour: bool,
    #[serde(rename = "ev", default)]
    pub evasion: bool,
    #[serde(rename = "es", default)]
    pub energy_shield: bool,
    #[serde(rename = "wd", default)]
    pub ward: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatLineDef {
    pub tpl: String,
    pub r: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModTierDef {
    /// `"P"` = prefix, `"S"` = suffix
    #[serde(rename = "s")]
    pub side: String,
    #[serde(rename = "n")]
    pub name: String,
    /// `1` = T1 (best), `2` = T2, ...
    #[serde(rename = "t")]
    pub tier: u8,
    #[serde(rename = "g", default)]
    pub tags: Vec<String>,
    #[serde(rename = "l")]
    pub lines: Vec<StatLineDef>,
}

/// In-memory indexed PoE2 base-item & mod-tier database.
#[derive(Default)]
pub struct FilterDb {
    pub patch: String,
    pub bases: Vec<BaseItemDef>,
    /// Bases sorted by descending name length for greedy substring matching in Magic titles.
    bases_by_len: Vec<(String, usize)>,
    pub mod_groups: HashMap<String, Vec<ModTierDef>>,
    /// Distinct sorted item classes present in `bases`.
    pub item_classes: Vec<String>,
}

impl FilterDb {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        let file: FilterDbFile = serde_json::from_str(&raw)?;
        let mut bases_by_len: Vec<(String, usize)> = file
            .bases
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.to_ascii_lowercase(), i))
            .collect();
        bases_by_len.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

        let mut class_set: HashSet<String> = HashSet::new();
        for b in &file.bases {
            class_set.insert(b.item_class.clone());
        }
        let mut item_classes: Vec<String> = class_set.into_iter().collect();
        item_classes.sort();

        Ok(Self {
            patch: file.patch,
            bases: file.bases,
            bases_by_len,
            mod_groups: file.mod_groups,
            item_classes,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.bases.is_empty()
    }

    /// Find the longest matching base item name inside `text` (case-insensitive, word-bounded).
    pub fn find_base_in_text(&self, text: &str) -> Option<&BaseItemDef> {
        let low = normalize_spaces(&text.to_ascii_lowercase());
        if low.is_empty() {
            return None;
        }
        for (needle, idx) in &self.bases_by_len {
            if let Some(pos) = low.find(needle.as_str()) {
                let before_ok = pos == 0 || !low.as_bytes()[pos - 1].is_ascii_alphanumeric();
                let end = pos + needle.len();
                let after_ok = end == low.len() || !low.as_bytes()[end].is_ascii_alphanumeric();
                if before_ok && after_ok {
                    return Some(&self.bases[*idx]);
                }
            }
        }
        None
    }

    pub fn mods_for_group(&self, group: &str) -> &[ModTierDef] {
        self.mod_groups
            .get(group)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

// ----------------------------------------------------------------------------- User Filter Rule Schema

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemRarity {
    Normal,
    Magic,
    Rare,
    Unique,
}

impl ItemRarity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Magic => "Magic",
            Self::Rare => "Rare",
            Self::Unique => "Unique",
        }
    }

    pub fn from_header_kind(kind: &str) -> Option<Self> {
        let low = kind.to_ascii_lowercase();
        if low.contains("magic") {
            Some(Self::Magic)
        } else if low.contains("rare") {
            Some(Self::Rare)
        } else if low.contains("unique") {
            Some(Self::Unique)
        } else if low.contains("white") || low.contains("normal") {
            Some(Self::Normal)
        } else {
            None
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "normal" | "white" => Some(Self::Normal),
            "magic" => Some(Self::Magic),
            "rare" => Some(Self::Rare),
            "unique" => Some(Self::Unique),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriState {
    #[default]
    Any,
    Required,
    Forbidden,
}

impl TriState {
    pub fn cycle(self) -> Self {
        match self {
            Self::Any => Self::Required,
            Self::Required => Self::Forbidden,
            Self::Forbidden => Self::Any,
        }
    }

    pub fn matches(self, present: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Required => present,
            Self::Forbidden => !present,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DefenseFilter {
    pub armour: TriState,
    pub evasion: TriState,
    pub energy_shield: TriState,
    pub ward: TriState,
}

impl DefenseFilter {
    pub fn pure_es() -> Self {
        Self {
            armour: TriState::Forbidden,
            evasion: TriState::Forbidden,
            energy_shield: TriState::Required,
            ward: TriState::Any,
        }
    }

    pub fn pure_armour() -> Self {
        Self {
            armour: TriState::Required,
            evasion: TriState::Forbidden,
            energy_shield: TriState::Forbidden,
            ward: TriState::Any,
        }
    }

    pub fn pure_evasion() -> Self {
        Self {
            armour: TriState::Forbidden,
            evasion: TriState::Required,
            energy_shield: TriState::Forbidden,
            ward: TriState::Any,
        }
    }

    pub fn is_unconstrained(&self) -> bool {
        self.armour == TriState::Any
            && self.evasion == TriState::Any
            && self.energy_shield == TriState::Any
            && self.ward == TriState::Any
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AffixSideFilter {
    #[default]
    Any,
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModCategory {
    AnyResistance,
    ElementalResistance,
    FireResistance,
    ColdResistance,
    LightningResistance,
    ChaosResistance,
    AnyDefence,
    EnergyShield,
    Armour,
    Evasion,
    Life,
    Mana,
    Attribute,
    Speed,
    Critical,
    Caster,
    Attack,
    Damage,
    Minion,
    GemLevel,
    ItemRarity,
    Spirit,
    CustomText,
}

impl ModCategory {
    pub const ALL: &'static [Self] = &[
        Self::AnyResistance,
        Self::ElementalResistance,
        Self::FireResistance,
        Self::ColdResistance,
        Self::LightningResistance,
        Self::ChaosResistance,
        Self::AnyDefence,
        Self::EnergyShield,
        Self::Armour,
        Self::Evasion,
        Self::Life,
        Self::Mana,
        Self::Attribute,
        Self::Speed,
        Self::Critical,
        Self::Caster,
        Self::Attack,
        Self::Damage,
        Self::Minion,
        Self::GemLevel,
        Self::ItemRarity,
        Self::Spirit,
        Self::CustomText,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::AnyResistance => "Any Resistance",
            Self::ElementalResistance => "Elemental Res",
            Self::FireResistance => "Fire Resistance",
            Self::ColdResistance => "Cold Resistance",
            Self::LightningResistance => "Lightning Res",
            Self::ChaosResistance => "Chaos Resistance",
            Self::AnyDefence => "Any Defensive Mod",
            Self::EnergyShield => "Energy Shield Mod",
            Self::Armour => "Armour Mod",
            Self::Evasion => "Evasion Mod",
            Self::Life => "Life / Regen",
            Self::Mana => "Mana",
            Self::Attribute => "Attributes (Str/Dex/Int)",
            Self::Speed => "Speed (Move/Atk/Cast)",
            Self::Critical => "Critical Strike",
            Self::Caster => "Caster / Spell",
            Self::Attack => "Attack / Accuracy",
            Self::Damage => "Damage",
            Self::Minion => "Minion",
            Self::GemLevel => "+Level of Skills",
            Self::ItemRarity => "Item Rarity (IIR)",
            Self::Spirit => "Spirit",
            Self::CustomText => "Custom Text Match",
        }
    }

    pub fn matches_mod(&self, m: &ResolvedMod, custom_text: &str) -> bool {
        let has_tag = |t: &str| m.tags.iter().any(|x| x == t);
        let low = m.raw_text.to_ascii_lowercase();
        match self {
            Self::AnyResistance => {
                has_tag("resistance")
                    || has_tag("elemental_resistance")
                    || has_tag("chaos_resistance")
                    || low.contains("resistance")
            }
            Self::ElementalResistance => {
                has_tag("elemental_resistance")
                    || has_tag("fire_resistance")
                    || has_tag("cold_resistance")
                    || has_tag("lightning_resistance")
                    || low.contains("elemental resistance")
            }
            Self::FireResistance => has_tag("fire_resistance") || low.contains("fire resistance"),
            Self::ColdResistance => has_tag("cold_resistance") || low.contains("cold resistance"),
            Self::LightningResistance => {
                has_tag("lightning_resistance") || low.contains("lightning resistance")
            }
            Self::ChaosResistance => {
                has_tag("chaos_resistance") || low.contains("chaos resistance")
            }
            Self::AnyDefence => {
                has_tag("defences")
                    || has_tag("energy_shield")
                    || has_tag("armour")
                    || has_tag("evasion")
                    || has_tag("ward")
                    || ((low.contains("energy shield")
                        || low.contains("armour")
                        || low.contains("evasion"))
                        && !low.contains("reduced"))
            }
            Self::EnergyShield => has_tag("energy_shield") || low.contains("energy shield"),
            Self::Armour => has_tag("armour") || low.contains("armour"),
            Self::Evasion => has_tag("evasion") || low.contains("evasion"),
            Self::Life => has_tag("life") || low.contains("maximum life") || low.contains("life regeneration"),
            Self::Mana => has_tag("mana") || low.contains("maximum mana") || low.contains("mana regeneration"),
            Self::Attribute => {
                has_tag("attribute")
                    || low.contains("to strength")
                    || low.contains("to dexterity")
                    || low.contains("to intelligence")
                    || low.contains("to all attributes")
            }
            Self::Speed => {
                has_tag("speed")
                    || low.contains("movement speed")
                    || low.contains("attack speed")
                    || low.contains("cast speed")
            }
            Self::Critical => has_tag("critical") || low.contains("critical"),
            Self::Caster => has_tag("caster") || low.contains("spell"),
            Self::Attack => has_tag("attack") || low.contains("attack") || low.contains("accuracy"),
            Self::Damage => has_tag("damage") || low.contains("damage"),
            Self::Minion => has_tag("minion") || low.contains("minion"),
            Self::GemLevel => has_tag("gem") || low.contains("to level of all"),
            Self::ItemRarity => has_tag("drop") || low.contains("rarity of items"),
            Self::Spirit => has_tag("spirit") || low.contains("to spirit"),
            Self::CustomText => {
                let q = custom_text.trim().to_ascii_lowercase();
                !q.is_empty() && low.contains(&q)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModCondition {
    pub category: ModCategory,
    #[serde(default)]
    pub custom_text: String,
    pub side: AffixSideFilter,
    /// Maximum allowed tier (`Some(1)` = T1 only, `Some(2)` = T1 or T2, `None` = any tier).
    pub max_tier: Option<u8>,
    /// Optional minimum primary numeric roll value (e.g. `30.0` for `30% Movement Speed`).
    pub min_value: Option<f64>,
    /// Minimum distinct mods on the item that must satisfy this condition (default 1).
    pub min_count: u8,
}

impl Default for ModCondition {
    fn default() -> Self {
        Self {
            category: ModCategory::AnyResistance,
            custom_text: String::new(),
            side: AffixSideFilter::Any,
            max_tier: Some(1),
            min_value: None,
            min_count: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterIcon {
    #[default]
    Star,
    Crown,
    Diamond,
    Shield,
    Flame,
    Bolt,
    Check,
    Crosshair,
    Gem,
    Divine,
    None,
}

impl FilterIcon {
    pub const ALL: &'static [Self] = &[
        Self::Star,
        Self::Crown,
        Self::Diamond,
        Self::Shield,
        Self::Flame,
        Self::Bolt,
        Self::Check,
        Self::Crosshair,
        Self::Gem,
        Self::Divine,
        Self::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Star => "Star",
            Self::Crown => "Crown",
            Self::Diamond => "Diamond",
            Self::Shield => "Shield",
            Self::Flame => "Flame",
            Self::Bolt => "Bolt",
            Self::Check => "Check",
            Self::Crosshair => "Target",
            Self::Gem => "Gem",
            Self::Divine => "Divine Orb",
            Self::None => "No Icon",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Star => "★",
            Self::Crown => "♛",
            Self::Diamond => "◆",
            Self::Shield => "⛨",
            Self::Flame => "▲",
            Self::Bolt => "⚡",
            Self::Check => "✓",
            Self::Crosshair => "◎",
            Self::Gem => "❖",
            Self::Divine => "◈",
            Self::None => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FilterOverlayStyle {
    pub label_text: String,
    pub icon: FilterIcon,
    pub color: String,
    pub bg_color: String,
    pub font_size: u16,
    pub show_matched_mods: bool,
    pub pin_on_slot: bool,
}

impl Default for FilterOverlayStyle {
    fn default() -> Self {
        Self {
            label_text: "FILTER MATCH".into(),
            icon: FilterIcon::Star,
            color: "#38bdf8".into(),
            bg_color: "#0b1420".into(),
            font_size: 16,
            show_matched_mods: true,
            pin_on_slot: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ItemFilterRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub rarities: Vec<ItemRarity>,
    pub item_classes: Vec<String>,
    pub base_name_contains: String,
    pub defenses: DefenseFilter,
    pub min_ilvl: Option<i32>,
    pub max_ilvl: Option<i32>,
    pub corrupted: TriState,
    /// When `None` (default), ALL `mod_conditions` must pass. When `Some(n)`, at least `n` must pass.
    pub min_conditions_matched: Option<usize>,
    pub mod_conditions: Vec<ModCondition>,
    pub style: FilterOverlayStyle,
}

impl Default for ItemFilterRule {
    fn default() -> Self {
        Self {
            id: "custom-rule".into(),
            name: "New Item Filter".into(),
            enabled: true,
            rarities: vec![ItemRarity::Magic, ItemRarity::Rare],
            item_classes: vec!["Helmet".into()],
            base_name_contains: String::new(),
            defenses: DefenseFilter::default(),
            min_ilvl: None,
            max_ilvl: None,
            corrupted: TriState::Any,
            min_conditions_matched: None,
            mod_conditions: vec![ModCondition::default()],
            style: FilterOverlayStyle::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ItemFilterConfig {
    pub schema_version: u32,
    pub enabled: bool,
    pub rules: Vec<ItemFilterRule>,
}

impl Default for ItemFilterConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            enabled: false,
            rules: built_in_filter_presets(),
        }
    }
}

impl ItemFilterConfig {
    pub fn load_or_default(path: impl AsRef<Path>) -> Self {
        let p = path.as_ref();
        if let Ok(raw) = std::fs::read_to_string(p)
            && let Ok(mut cfg) = serde_json::from_str::<Self>(&raw)
        {
            cfg.normalize();
            return cfg;
        }
        Self::default()
    }

    pub fn save_atomic(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        atomic_write_json(path.as_ref(), self)
    }

    pub fn normalize(&mut self) {
        for (idx, r) in self.rules.iter_mut().enumerate() {
            if r.id.trim().is_empty() {
                r.id = format!("rule-{}", idx + 1);
            }
            if r.name.trim().is_empty() {
                r.name = format!("Filter Rule {}", idx + 1);
            }
            if r.style.label_text.trim().is_empty() {
                r.style.label_text = r.name.clone();
            }
            r.style.font_size = r.style.font_size.clamp(10, 30);
            for cond in &mut r.mod_conditions {
                if cond.min_count == 0 {
                    cond.min_count = 1;
                }
                if let Some(t) = cond.max_tier {
                    cond.max_tier = Some(t.clamp(1, 15));
                }
            }
        }
    }
}

/// Curated starter presets. The filter as a whole is off until the player switches it on.
pub fn built_in_filter_presets() -> Vec<ItemFilterRule> {
    vec![
        ItemFilterRule {
            id: "es-magic-helm-t1res-t2def".into(),
            name: "ES Magic Helm (T1 Res + T1/T2 Def)".into(),
            enabled: true,
            rarities: vec![ItemRarity::Magic],
            item_classes: vec!["Helmet".into()],
            base_name_contains: String::new(),
            defenses: DefenseFilter::pure_es(),
            min_ilvl: None,
            max_ilvl: None,
            corrupted: TriState::Forbidden,
            min_conditions_matched: None,
            mod_conditions: vec![
                ModCondition {
                    category: ModCategory::AnyResistance,
                    custom_text: String::new(),
                    side: AffixSideFilter::Any,
                    max_tier: Some(1),
                    min_value: None,
                    min_count: 1,
                },
                ModCondition {
                    category: ModCategory::AnyDefence,
                    custom_text: String::new(),
                    side: AffixSideFilter::Any,
                    max_tier: Some(2),
                    min_value: None,
                    min_count: 1,
                },
            ],
            style: FilterOverlayStyle {
                label_text: "ES HELM · CRAFT".into(),
                icon: FilterIcon::Star,
                color: "#38bdf8".into(),
                bg_color: "#091826".into(),
                font_size: 16,
                show_matched_mods: true,
                pin_on_slot: true,
            },
        },
        ItemFilterRule {
            id: "es-body-armour-double-def".into(),
            name: "Pure ES Body Armour (2x T1/T2 Def)".into(),
            enabled: false,
            rarities: vec![ItemRarity::Magic, ItemRarity::Rare],
            item_classes: vec!["Body Armour".into()],
            base_name_contains: String::new(),
            defenses: DefenseFilter::pure_es(),
            min_ilvl: None,
            max_ilvl: None,
            corrupted: TriState::Forbidden,
            min_conditions_matched: None,
            mod_conditions: vec![ModCondition {
                category: ModCategory::AnyDefence,
                custom_text: String::new(),
                side: AffixSideFilter::Prefix,
                max_tier: Some(2),
                min_value: None,
                min_count: 2,
            }],
            style: FilterOverlayStyle {
                label_text: "HIGH ES CHEST".into(),
                icon: FilterIcon::Shield,
                color: "#a855f7".into(),
                bg_color: "#180d24".into(),
                font_size: 16,
                show_matched_mods: true,
                pin_on_slot: true,
            },
        },
        ItemFilterRule {
            id: "ms-boots-res".into(),
            name: "Fast Boots (30%+ MS + T1/T2 Res)".into(),
            enabled: false,
            rarities: vec![ItemRarity::Magic, ItemRarity::Rare],
            item_classes: vec!["Boots".into()],
            base_name_contains: String::new(),
            defenses: DefenseFilter::default(),
            min_ilvl: None,
            max_ilvl: None,
            corrupted: TriState::Forbidden,
            min_conditions_matched: None,
            mod_conditions: vec![
                ModCondition {
                    category: ModCategory::Speed,
                    custom_text: String::new(),
                    side: AffixSideFilter::Prefix,
                    max_tier: Some(2),
                    min_value: Some(30.0),
                    min_count: 1,
                },
                ModCondition {
                    category: ModCategory::AnyResistance,
                    custom_text: String::new(),
                    side: AffixSideFilter::Suffix,
                    max_tier: Some(2),
                    min_value: None,
                    min_count: 1,
                },
            ],
            style: FilterOverlayStyle {
                label_text: "MS + RES BOOTS".into(),
                icon: FilterIcon::Bolt,
                color: "#f59e0b".into(),
                bg_color: "#201507".into(),
                font_size: 16,
                show_matched_mods: true,
                pin_on_slot: true,
            },
        },
        ItemFilterRule {
            id: "jewellery-t1res-life".into(),
            name: "Ring / Amulet (T1 Res + T1/T2 Life or ES)".into(),
            enabled: false,
            rarities: vec![ItemRarity::Magic, ItemRarity::Rare],
            item_classes: vec!["Ring".into(), "Amulet".into()],
            base_name_contains: String::new(),
            defenses: DefenseFilter::default(),
            min_ilvl: None,
            max_ilvl: None,
            corrupted: TriState::Forbidden,
            min_conditions_matched: Some(2),
            mod_conditions: vec![
                ModCondition {
                    category: ModCategory::AnyResistance,
                    custom_text: String::new(),
                    side: AffixSideFilter::Any,
                    max_tier: Some(1),
                    min_value: None,
                    min_count: 1,
                },
                ModCondition {
                    category: ModCategory::Life,
                    custom_text: String::new(),
                    side: AffixSideFilter::Prefix,
                    max_tier: Some(2),
                    min_value: None,
                    min_count: 1,
                },
                ModCondition {
                    category: ModCategory::EnergyShield,
                    custom_text: String::new(),
                    side: AffixSideFilter::Prefix,
                    max_tier: Some(2),
                    min_value: None,
                    min_count: 1,
                },
            ],
            style: FilterOverlayStyle {
                label_text: "CRAFT JEWELRY".into(),
                icon: FilterIcon::Gem,
                color: "#22c55e".into(),
                bg_color: "#091e12".into(),
                font_size: 16,
                show_matched_mods: true,
                pin_on_slot: true,
            },
        },
    ]
}

// ----------------------------------------------------------------------------- Parsed Item & Resolved Mods

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedMod {
    pub raw_text: String,
    pub affix_name: Option<String>,
    pub side: Option<String>,
    pub tier: Option<u8>,
    pub tags: Vec<String>,
    pub primary_value: Option<f64>,
    pub is_implicit: bool,
}

impl ResolvedMod {
    pub fn short_chip(&self) -> String {
        let tier_prefix = self.tier.map(|t| format!("T{t} ")).unwrap_or_default();
        let low = self.raw_text.to_ascii_lowercase();
        let val = self
            .primary_value
            .map(|v| {
                if (v - v.round()).abs() < 1e-4 {
                    format!("{}", v.round() as i64)
                } else {
                    format!("{v:.1}")
                }
            })
            .unwrap_or_default();
        let label = if low.contains("fire resistance") {
            format!("+{val}% Fire")
        } else if low.contains("cold resistance") {
            format!("+{val}% Cold")
        } else if low.contains("lightning resistance") {
            format!("+{val}% Light")
        } else if low.contains("chaos resistance") {
            format!("+{val}% Chaos")
        } else if low.contains("all elemental resistance") {
            format!("+{val}% AllRes")
        } else if low.contains("increased energy shield") && low.contains("maximum life") {
            format!("{val}% ES+Life")
        } else if low.contains("increased energy shield") && low.contains("maximum mana") {
            format!("{val}% ES+Mana")
        } else if low.contains("increased energy shield") {
            format!("{val}% ES")
        } else if low.contains("to maximum energy shield") {
            format!("+{val} ES")
        } else if low.contains("energy shield recharge") {
            format!("{val}% ES Rech")
        } else if low.contains("increased armour") {
            format!("{val}% AR")
        } else if low.contains("to armour") {
            format!("+{val} AR")
        } else if low.contains("increased evasion") {
            format!("{val}% EV")
        } else if low.contains("to evasion") {
            format!("+{val} EV")
        } else if low.contains("movement speed") {
            format!("{val}% MS")
        } else if low.contains("to maximum life") {
            format!("+{val} Life")
        } else if low.contains("to maximum mana") {
            format!("+{val} Mana")
        } else if low.contains("to spirit") {
            format!("+{val} Spirit")
        } else if let Some(ref name) = self.affix_name {
            name.clone()
        } else {
            self.raw_text.chars().take(22).collect()
        };
        format!("{tier_prefix}{label}")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedTooltipItem {
    pub rarity: Option<ItemRarity>,
    pub title: String,
    pub base_name: String,
    pub item_class: String,
    pub mod_group: String,
    pub has_armour: bool,
    pub has_evasion: bool,
    pub has_energy_shield: bool,
    pub has_ward: bool,
    pub armour_value: Option<i32>,
    pub evasion_value: Option<i32>,
    pub energy_shield_value: Option<i32>,
    pub item_level: Option<i32>,
    pub corrupted: bool,
    pub unidentified: bool,
    pub mods: Vec<ResolvedMod>,
}

// ----------------------------------------------------------------------------- Parser (OCR + Clipboard)

struct RawModLine {
    text: String,
    alt_tier: Option<u8>,
    alt_side: Option<String>,
    alt_name: Option<String>,
    is_implicit: bool,
}

/// Parse either PoE2 `Ctrl+C` clipboard text OR raw WinRT OCR lines from a hovered tooltip.
pub fn parse_item_lines(
    lines: &[String],
    header_rarity_hint: Option<ItemRarity>,
    db: &FilterDb,
) -> Option<ParsedTooltipItem> {
    let cleaned: Vec<String> = lines
        .iter()
        .map(|l| normalize_spaces(l))
        .filter(|l| !l.is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }

    let mut item = ParsedTooltipItem {
        rarity: header_rarity_hint,
        ..Default::default()
    };

    // Detect clipboard format vs OCR tooltip lines
    let mut header_candidates: Vec<String> = Vec::new();
    let mut explicit_lines: Vec<RawModLine> = Vec::new();
    let mut pending_alt_tier: Option<u8> = None;
    let mut pending_alt_side: Option<String> = None;
    let mut pending_alt_name: Option<String> = None;
    let mut seen_meta = false;

    for (idx, line) in cleaned.iter().enumerate() {
        if line.starts_with("--------") {
            continue;
        }
        let low = line.to_ascii_lowercase();

        if let Some(rest) = strip_prefix_ci(line, "Item Class:") {
            let cls = rest.trim();
            if !cls.is_empty() {
                item.item_class = normalize_item_class(cls);
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Rarity:") {
            if let Some(r) = ItemRarity::from_str_loose(rest) {
                item.rarity = Some(r);
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Item Level:") {
            item.item_level = first_int(rest);
            seen_meta = true;
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Energy Shield:") {
            item.energy_shield_value = first_int(rest);
            item.has_energy_shield = true;
            seen_meta = true;
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Armour:") {
            item.armour_value = first_int(rest);
            item.has_armour = true;
            seen_meta = true;
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Evasion Rating:")
            .or_else(|| strip_prefix_ci(line, "Evasion:"))
        {
            item.evasion_value = first_int(rest);
            item.has_evasion = true;
            seen_meta = true;
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Ward:") {
            if first_int(rest).is_some() {
                item.has_ward = true;
            }
            seen_meta = true;
            continue;
        }
        if low == "corrupted" {
            item.corrupted = true;
            continue;
        }
        if low == "unidentified" {
            item.unidentified = true;
            continue;
        }

        // Parse PoE2 Alt-Inspect modifier header line, e.g.:
        // `{ Prefix Modifier "Unassailable" (Tier: 1) — Defences, Energy Shield }`
        // or OCR `Prefix Modifier "of Haast" (Tier: 1)`
        if let Some((side, name, tier)) = parse_alt_modifier_header(line) {
            pending_alt_side = Some(side);
            pending_alt_name = name;
            pending_alt_tier = tier;
            seen_meta = true;
            continue;
        }

        // Skip non-mod metadata / UI hint lines
        if is_metadata_line(&low) {
            seen_meta = true;
            continue;
        }

        // First few lines before metadata are the item title / base name
        if !seen_meta && idx < 5 && !looks_like_mod_line(&low) {
            header_candidates.push(line.clone());
            continue;
        }

        // Check for inline Alt tier tag on the mod line itself (e.g. "+43% to Cold Resistance [T1]")
        let (clean_mod, inline_tier) = extract_inline_tier(line);
        let is_implicit = clean_mod.to_ascii_lowercase().ends_with("(implicit)");
        let mod_text = clean_mod
            .trim_end_matches("(implicit)")
            .trim_end_matches("(Implicit)")
            .trim_end_matches("(fractured)")
            .trim_end_matches("(Fractured)")
            .trim()
            .to_string();
        if !mod_text.is_empty() && looks_like_mod_line(&mod_text.to_ascii_lowercase()) {
            explicit_lines.push(RawModLine {
                text: mod_text,
                alt_tier: inline_tier.or(pending_alt_tier.take()),
                alt_side: pending_alt_side.take(),
                alt_name: pending_alt_name.take(),
                is_implicit,
            });
        }
    }

    item.title = header_candidates.join(" ");

    // Match base item from header lines (or fallback to scanning first 4 lines)
    let mut matched_base: Option<&BaseItemDef> = None;
    for hc in &header_candidates {
        if let Some(b) = db.find_base_in_text(hc) {
            matched_base = Some(b);
            break;
        }
    }
    if matched_base.is_none() {
        for line in cleaned.iter().take(4) {
            if let Some(b) = db.find_base_in_text(line) {
                matched_base = Some(b);
                break;
            }
        }
    }

    if let Some(base) = matched_base {
        item.base_name = base.name.clone();
        if item.item_class.is_empty() {
            item.item_class = base.item_class.clone();
        }
        item.mod_group = base.mod_group.clone();
        // Trust actual tooltip defense lines if any were parsed; otherwise seed from base definition
        if item.armour_value.is_none()
            && item.evasion_value.is_none()
            && item.energy_shield_value.is_none()
        {
            item.has_armour = base.armour;
            item.has_evasion = base.evasion;
            item.has_energy_shield = base.energy_shield;
            item.has_ward = base.ward;
        }
    }
    // An unknown base, or one of the few the game data gives no defences for: go by the tooltip
    if item.mod_group.is_empty() {
        item.mod_group = infer_mod_group_from_class(
            &item.item_class,
            item.has_armour,
            item.has_evasion,
            item.has_energy_shield,
        );
    }

    // If rarity wasn't provided by header template or `Rarity:` line, infer heuristically
    if item.rarity.is_none() && !item.base_name.is_empty() {
        let title_low = item.title.to_ascii_lowercase();
        let base_low = item.base_name.to_ascii_lowercase();
        if header_candidates.len() >= 2 && !header_candidates[0].to_ascii_lowercase().contains(&base_low)
        {
            item.rarity = Some(ItemRarity::Rare);
        } else if title_low == base_low && explicit_lines.is_empty() {
            item.rarity = Some(ItemRarity::Normal);
        } else if !explicit_lines.is_empty() && explicit_lines.len() <= 3 {
            item.rarity = Some(ItemRarity::Magic);
        }
    }

    // For Magic items, extract prefix/suffix affix names directly from the title!
    // E.g. "Unassailable Kamasan Tiara of Haast" -> prefix "Unassailable", suffix "of Haast".
    let magic_affixes: Vec<&ModTierDef> = if item.rarity == Some(ItemRarity::Magic)
        && !item.base_name.is_empty()
        && !item.mod_group.is_empty()
    {
        extract_magic_title_affixes(&item.title, &item.base_name, db.mods_for_group(&item.mod_group))
    } else {
        Vec::new()
    };

    // Resolve explicit & implicit mods against mod_group tiers
    let pool = db.mods_for_group(&item.mod_group);
    item.mods = resolve_mods(&explicit_lines, pool, &magic_affixes);

    // Must have at least a recognized base, class, or explicit mod to be a real item tooltip
    if item.base_name.is_empty() && item.item_class.is_empty() && item.mods.is_empty() {
        return None;
    }
    Some(item)
}

/// Convenience helper for parsing PoE2 `Ctrl+C` clipboard text directly.
pub fn parse_clipboard_for_filter(raw: &str, db: &FilterDb) -> Option<ParsedTooltipItem> {
    let lines: Vec<String> = raw.lines().map(str::to_string).collect();
    parse_item_lines(&lines, None, db)
}

fn resolve_mods(
    lines: &[RawModLine],
    pool: &[ModTierDef],
    magic_affixes: &[&ModTierDef],
) -> Vec<ResolvedMod> {
    let mut out = Vec::new();
    let mut used = vec![false; lines.len()];

    // Pre-parse normalized template + numeric values for every line
    let parsed: Vec<(String, Vec<f64>)> = lines.iter().map(|l| parse_observed_line(&l.text)).collect();

    // Pass 1: Match Magic title affixes first (handles 2-line hybrid Magic prefixes like `Exarch's` with 100% accuracy!)
    for mdef in magic_affixes {
        if mdef.lines.len() == 2 {
            // Look for two unused explicit lines matching this 2-line hybrid mod
            let mut pair: Option<(usize, usize)> = None;
            'outer: for i in 0..lines.len() {
                if used[i] || lines[i].is_implicit {
                    continue;
                }
                if line_matches_def(&parsed[i], &mdef.lines[0], true) {
                    for j in 0..lines.len() {
                        if i == j || used[j] || lines[j].is_implicit {
                            continue;
                        }
                        if line_matches_def(&parsed[j], &mdef.lines[1], true) {
                            pair = Some((i, j));
                            break 'outer;
                        }
                    }
                }
            }
            if let Some((i, j)) = pair {
                used[i] = true;
                used[j] = true;
                let alt_tier = lines[i].alt_tier.or(lines[j].alt_tier);
                out.push(ResolvedMod {
                    raw_text: format!("{} / {}", lines[i].text, lines[j].text),
                    affix_name: Some(mdef.name.clone()),
                    side: Some(mdef.side.clone()),
                    tier: alt_tier.or(Some(mdef.tier)),
                    tags: mdef.tags.clone(),
                    primary_value: parsed[i].1.first().copied(),
                    is_implicit: false,
                });
            }
        } else if mdef.lines.len() == 1 {
            for i in 0..lines.len() {
                if used[i] || lines[i].is_implicit {
                    continue;
                }
                if line_matches_def(&parsed[i], &mdef.lines[0], true) {
                    used[i] = true;
                    out.push(ResolvedMod {
                        raw_text: lines[i].text.clone(),
                        affix_name: Some(mdef.name.clone()),
                        side: Some(mdef.side.clone()),
                        tier: lines[i].alt_tier.or(Some(mdef.tier)),
                        tags: mdef.tags.clone(),
                        primary_value: parsed[i].1.first().copied(),
                        is_implicit: false,
                    });
                    break;
                }
            }
        }
    }

    // Pass 2: Match 2-line hybrid mods in `pool` across remaining unused explicit lines
    for i in 0..lines.len() {
        if used[i] || lines[i].is_implicit {
            continue;
        }
        // Only check pairs (i, j) where both lines match a 2-line hybrid def within its roll range
        let mut best_hybrid: Option<(usize, &ModTierDef)> = None;
        for j in (i + 1)..lines.len() {
            if used[j] || lines[j].is_implicit {
                continue;
            }
            for mdef in pool.iter().filter(|m| m.lines.len() == 2) {
                let forward = line_matches_def(&parsed[i], &mdef.lines[0], false)
                    && line_matches_def(&parsed[j], &mdef.lines[1], false);
                let reverse = line_matches_def(&parsed[j], &mdef.lines[0], false)
                    && line_matches_def(&parsed[i], &mdef.lines[1], false);
                if (forward || reverse) && best_hybrid.is_none_or(|(_, prev)| mdef.tier < prev.tier)
                {
                    best_hybrid = Some((j, mdef));
                }
            }
        }
        if let Some((j, mdef)) = best_hybrid {
            used[i] = true;
            used[j] = true;
            out.push(ResolvedMod {
                raw_text: format!("{} / {}", lines[i].text, lines[j].text),
                affix_name: Some(mdef.name.clone()),
                side: lines[i].alt_side.clone().or_else(|| Some(mdef.side.clone())),
                tier: lines[i].alt_tier.or(lines[j].alt_tier).or(Some(mdef.tier)),
                tags: mdef.tags.clone(),
                primary_value: parsed[i].1.first().copied(),
                is_implicit: false,
            });
        }
    }

    // Pass 3: Match single-line mods (and preserve any unmatched explicit lines with heuristic tags)
    for i in 0..lines.len() {
        if used[i] {
            continue;
        }
        let RawModLine {
            text: ref raw_txt,
            alt_tier,
            ref alt_side,
            ref alt_name,
            is_implicit,
        } = lines[i];
        let mut best: Option<&ModTierDef> = None;

        if !is_implicit {
            // If Alt-inspect gave us an exact affix name, prefer it!
            if let Some(aname) = alt_name {
                best = pool.iter().find(|m| {
                    m.lines.len() == 1
                        && m.name.eq_ignore_ascii_case(aname)
                        && line_matches_def(&parsed[i], &m.lines[0], true)
                });
            }
            if best.is_none() {
                // Exact roll-range match
                for mdef in pool.iter().filter(|m| m.lines.len() == 1) {
                    if line_matches_def(&parsed[i], &mdef.lines[0], false)
                        && best.is_none_or(|prev| mdef.tier < prev.tier)
                    {
                        best = Some(mdef);
                    }
                }
            }
            if best.is_none() {
                // Relaxed match (within ±1 for OCR/divine/catalyst rounding)
                for mdef in pool.iter().filter(|m| m.lines.len() == 1) {
                    if line_matches_def(&parsed[i], &mdef.lines[0], true)
                        && best.is_none_or(|prev| {
                            dist_to_range(&parsed[i].1, &mdef.lines[0].r)
                                < dist_to_range(&parsed[i].1, &prev.lines[0].r)
                        })
                    {
                        best = Some(mdef);
                    }
                }
            }
        }

        if let Some(mdef) = best {
            out.push(ResolvedMod {
                raw_text: raw_txt.clone(),
                affix_name: alt_name.clone().or_else(|| Some(mdef.name.clone())),
                side: alt_side.clone().or_else(|| Some(mdef.side.clone())),
                tier: alt_tier.or(Some(mdef.tier)),
                tags: mdef.tags.clone(),
                primary_value: parsed[i].1.first().copied(),
                is_implicit,
            });
        } else {
            out.push(ResolvedMod {
                raw_text: raw_txt.clone(),
                affix_name: alt_name.clone(),
                side: alt_side.clone(),
                tier: alt_tier,
                tags: infer_fallback_tags(raw_txt),
                primary_value: parsed[i].1.first().copied(),
                is_implicit,
            });
        }
    }

    out
}

// ----------------------------------------------------------------------------- Rule Evaluation & Diagnostics

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterMatch {
    pub rule_id: String,
    pub rule_name: String,
    pub style: FilterOverlayStyle,
    pub matched_mod_chips: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleDiagnostic {
    pub rule_id: String,
    pub rule_name: String,
    pub enabled: bool,
    pub matched: bool,
    pub reasons: Vec<String>,
    pub matched_mod_chips: Vec<String>,
}

/// Evaluate all enabled rules in priority order and return the first matching rule.
pub fn evaluate_first_match(
    item: &ParsedTooltipItem,
    cfg: &ItemFilterConfig,
) -> Option<FilterMatch> {
    if !cfg.enabled || item.unidentified {
        return None;
    }
    for rule in &cfg.rules {
        if !rule.enabled {
            continue;
        }
        let diag = diagnose_rule(item, rule);
        if diag.matched {
            return Some(FilterMatch {
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                style: rule.style.clone(),
                matched_mod_chips: diag.matched_mod_chips,
            });
        }
    }
    None
}

/// Evaluate every rule (even disabled ones) and explain why each passed or failed — powers the UI Rule Tester.
pub fn diagnose_all_rules(
    item: &ParsedTooltipItem,
    cfg: &ItemFilterConfig,
) -> Vec<RuleDiagnostic> {
    cfg.rules.iter().map(|r| diagnose_rule(item, r)).collect()
}

pub fn diagnose_rule(item: &ParsedTooltipItem, rule: &ItemFilterRule) -> RuleDiagnostic {
    let mut reasons = Vec::new();
    let mut ok = true;

    if item.unidentified {
        return RuleDiagnostic {
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            enabled: rule.enabled,
            matched: false,
            reasons: vec!["Item is Unidentified".into()],
            matched_mod_chips: Vec::new(),
        };
    }

    // 1. Rarity
    if !rule.rarities.is_empty() {
        match item.rarity {
            Some(r) if rule.rarities.contains(&r) => {}
            Some(r) => {
                ok = false;
                reasons.push(format!("Rarity is {} (want {:?})", r.label(), rule.rarities));
            }
            None => {
                ok = false;
                reasons.push("Unknown rarity".into());
            }
        }
    }

    // 2. Item class
    if !rule.item_classes.is_empty() {
        let cls_ok = rule
            .item_classes
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&item.item_class));
        if !cls_ok {
            ok = false;
            reasons.push(format!(
                "Class is '{}' (want {})",
                if item.item_class.is_empty() {
                    "Unknown"
                } else {
                    &item.item_class
                },
                rule.item_classes.join(" / ")
            ));
        }
    }

    // 3. Base name substring
    if !rule.base_name_contains.trim().is_empty() {
        let needle = rule.base_name_contains.trim().to_ascii_lowercase();
        if !item.base_name.to_ascii_lowercase().contains(&needle)
            && !item.title.to_ascii_lowercase().contains(&needle)
        {
            ok = false;
            reasons.push(format!("Base '{}' missing '{}'", item.base_name, rule.base_name_contains));
        }
    }

    // 4. Defense tri-state constraints
    if !rule.defenses.armour.matches(item.has_armour) {
        ok = false;
        reasons.push(format!(
            "Armour {:?} failed (has_armour={})",
            rule.defenses.armour, item.has_armour
        ));
    }
    if !rule.defenses.evasion.matches(item.has_evasion) {
        ok = false;
        reasons.push(format!(
            "Evasion {:?} failed (has_evasion={})",
            rule.defenses.evasion, item.has_evasion
        ));
    }
    if !rule.defenses.energy_shield.matches(item.has_energy_shield) {
        ok = false;
        reasons.push(format!(
            "Energy Shield {:?} failed (has_es={})",
            rule.defenses.energy_shield, item.has_energy_shield
        ));
    }
    if !rule.defenses.ward.matches(item.has_ward) {
        ok = false;
        reasons.push(format!(
            "Ward {:?} failed (has_ward={})",
            rule.defenses.ward, item.has_ward
        ));
    }

    // 5. Item Level & Corrupted
    if let Some(min_ilvl) = rule.min_ilvl
        && item.item_level.is_some_and(|v| v < min_ilvl)
    {
        ok = false;
        reasons.push(format!("iLvl {} < {min_ilvl}", item.item_level.unwrap_or(0)));
    }
    if let Some(max_ilvl) = rule.max_ilvl
        && item.item_level.is_some_and(|v| v > max_ilvl)
    {
        ok = false;
        reasons.push(format!("iLvl {} > {max_ilvl}", item.item_level.unwrap_or(0)));
    }
    if !rule.corrupted.matches(item.corrupted) {
        ok = false;
        reasons.push(format!("Corrupted {:?} failed", rule.corrupted));
    }

    // 6. Mod conditions (explicit mods only!)
    let mut cond_passed = 0usize;
    let mut matched_chips: Vec<String> = Vec::new();
    let explicit_mods: Vec<&ResolvedMod> = item.mods.iter().filter(|m| !m.is_implicit).collect();

    for cond in &rule.mod_conditions {
        let mut hits: Vec<&ResolvedMod> = Vec::new();
        for m in &explicit_mods {
            if !cond.category.matches_mod(m, &cond.custom_text) {
                continue;
            }
            match cond.side {
                AffixSideFilter::Any => {}
                AffixSideFilter::Prefix => {
                    if m.side.as_deref() != Some("P") {
                        continue;
                    }
                }
                AffixSideFilter::Suffix => {
                    if m.side.as_deref() != Some("S") {
                        continue;
                    }
                }
            }
            if let Some(max_t) = cond.max_tier {
                match m.tier {
                    Some(t) if t <= max_t => {}
                    _ => continue,
                }
            }
            if let Some(min_v) = cond.min_value {
                match m.primary_value {
                    Some(v) if v + 1e-6 >= min_v => {}
                    _ => continue,
                }
            }
            hits.push(m);
        }

        let need = cond.min_count.max(1) as usize;
        if hits.len() >= need {
            cond_passed += 1;
            for h in hits.into_iter().take(need) {
                let chip = h.short_chip();
                if !matched_chips.contains(&chip) {
                    matched_chips.push(chip);
                }
            }
        } else {
            let tier_str = cond
                .max_tier
                .map(|t| if t == 1 { "T1".into() } else { format!("T1-T{t}") })
                .unwrap_or_else(|| "any tier".into());
            reasons.push(format!(
                "Missing {} ({tier_str}, found {}/{need})",
                cond.category.label(),
                hits.len()
            ));
        }
    }

    let need_conds = rule
        .min_conditions_matched
        .unwrap_or(rule.mod_conditions.len())
        .min(rule.mod_conditions.len());
    if cond_passed < need_conds {
        ok = false;
    } else if ok {
        reasons.clear();
        reasons.push(format!("Matched {cond_passed}/{} mod conditions", rule.mod_conditions.len()));
    }

    RuleDiagnostic {
        rule_id: rule.id.clone(),
        rule_name: rule.name.clone(),
        enabled: rule.enabled,
        matched: ok,
        reasons,
        matched_mod_chips: matched_chips,
    }
}

// ----------------------------------------------------------------------------- Parsing Helpers

fn normalize_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn first_int(s: &str) -> Option<i32> {
    let mut digits = String::new();
    let mut started = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            started = true;
        } else if started {
            break;
        }
    }
    digits.parse().ok()
}

fn normalize_item_class(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    match low.as_str() {
        "helmets" | "helmet" => "Helmet".into(),
        "body armours" | "body armour" => "Body Armour".into(),
        "boots" => "Boots".into(),
        "gloves" => "Gloves".into(),
        "shields" | "shield" => "Shield".into(),
        "bucklers" | "buckler" => "Buckler".into(),
        "foci" | "focus" => "Focus".into(),
        "rings" | "ring" => "Ring".into(),
        "amulets" | "amulet" => "Amulet".into(),
        "belts" | "belt" => "Belt".into(),
        "wands" | "wand" => "Wand".into(),
        "bows" | "bow" => "Bow".into(),
        "crossbows" | "crossbow" => "Crossbow".into(),
        "quarterstaves" | "quarterstaff" | "warstaves" | "warstaff" => "Warstaff".into(),
        "staves" | "staff" => "Staff".into(),
        "sceptres" | "sceptre" => "Sceptre".into(),
        "spears" | "spear" => "Spear".into(),
        "quivers" | "quiver" => "Quiver".into(),
        "jewels" | "jewel" => "Jewel".into(),
        "one hand maces" | "one hand mace" => "One Hand Mace".into(),
        "two hand maces" | "two hand mace" => "Two Hand Mace".into(),
        "one hand swords" | "one hand sword" => "One Hand Sword".into(),
        "two hand swords" | "two hand sword" => "Two Hand Sword".into(),
        "one hand axes" | "one hand axe" => "One Hand Axe".into(),
        "two hand axes" | "two hand axe" => "Two Hand Axe".into(),
        "daggers" | "dagger" => "Dagger".into(),
        "claws" | "claw" => "Claw".into(),
        "flails" | "flail" => "Flail".into(),
        "talismans" | "talisman" => "Talisman".into(),
        "traps" | "trap" => "Trap".into(),
        _ => raw.trim().to_string(),
    }
}

fn infer_mod_group_from_class(class: &str, ar: bool, ev: bool, es: bool) -> String {
    let mut parts = Vec::new();
    if ar {
        parts.push("str");
    }
    if ev {
        parts.push("dex");
    }
    if es {
        parts.push("int");
    }
    let suffix = parts.join("_");
    match class {
        "Helmet" if !suffix.is_empty() => format!("Helmets_{suffix}"),
        "Body Armour" if !suffix.is_empty() => format!("Body_Armours_{suffix}"),
        "Boots" if !suffix.is_empty() => format!("Boots_{suffix}"),
        "Gloves" if !suffix.is_empty() => format!("Gloves_{suffix}"),
        "Shield" if !suffix.is_empty() => format!("Shields_{suffix}"),
        "Focus" => "Foci".into(),
        "Buckler" => "Bucklers".into(),
        "Ring" => "Rings".into(),
        "Amulet" => "Amulets".into(),
        "Belt" => "Belts".into(),
        "Wand" => "Wands".into(),
        "Bow" => "Bows".into(),
        "Crossbow" => "Crossbows".into(),
        "Warstaff" | "Quarterstaff" => "Quarterstaves".into(),
        "Staff" => "Staves".into(),
        "Sceptre" => "Sceptres".into(),
        "Spear" => "Spears".into(),
        "Quiver" => "Quivers".into(),
        "One Hand Mace" => "One_Hand_Maces".into(),
        "Two Hand Mace" => "Two_Hand_Maces".into(),
        "One Hand Sword" => "One_Hand_Swords".into(),
        "Two Hand Sword" => "Two_Hand_Swords".into(),
        "One Hand Axe" => "One_Hand_Axes".into(),
        "Two Hand Axe" => "Two_Hand_Axes".into(),
        "Dagger" => "Daggers".into(),
        "Claw" => "Claws".into(),
        "Flail" => "Flails".into(),
        "Talisman" => "Talismans".into(),
        _ => String::new(),
    }
}

fn is_metadata_line(low: &str) -> bool {
    low.starts_with("requirements")
        || low.starts_with("requires ")
        || low.starts_with("level:")
        || low.starts_with("level ")
        || low.starts_with("str:")
        || low.starts_with("dex:")
        || low.starts_with("int:")
        || low.starts_with("quality:")
        || low.starts_with("sockets:")
        || low.starts_with("physical damage:")
        || low.starts_with("elemental damage:")
        || low.starts_with("critical hit chance:")
        || low.starts_with("attacks per second:")
        || low.starts_with("block chance:")
        || low.starts_with("note:")
        || low.starts_with("place into ")
        || low.starts_with("right click ")
        || low.starts_with("hold alt")
        || low.starts_with("[alt]")
        || low.starts_with("[ctrl]")
        || low == "inspect"
        || low == "quick move"
        || low == "mirrored"
        || low == "split"
}

fn looks_like_mod_line(low: &str) -> bool {
    if low.is_empty() {
        return false;
    }
    let has_digit = low.bytes().any(|b| b.is_ascii_digit());
    has_digit
        || low.contains("increased")
        || low.contains("reduced")
        || low.contains("resistance")
        || low.contains("energy shield")
        || low.contains("armour")
        || low.contains("evasion")
        || low.contains("maximum life")
        || low.contains("maximum mana")
        || low.contains("damage")
        || low.contains("speed")
        || low.contains("critical")
        || low.contains("spirit")
        || low.contains("attributes")
}

fn parse_alt_modifier_header(line: &str) -> Option<(String, Option<String>, Option<u8>)> {
    let low = line.to_ascii_lowercase();
    let side = if low.contains("prefix modifier") || low.starts_with("{ prefix") {
        "P".to_string()
    } else if low.contains("suffix modifier") || low.starts_with("{ suffix") {
        "S".to_string()
    } else {
        return None;
    };
    let name = line
        .split('"')
        .nth(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let tier = if let Some(pos) = low.find("tier:") {
        first_int(&low[pos + 5..]).and_then(|v| u8::try_from(v).ok())
    } else if let Some(pos) = low.find("tier ") {
        first_int(&low[pos + 5..]).and_then(|v| u8::try_from(v).ok())
    } else {
        None
    };
    Some((side, name, tier))
}

fn extract_inline_tier(line: &str) -> (String, Option<u8>) {
    // Strip optional trailing `[T1]` or `(T1)` or `(Tier: 1)`
    let trimmed = line.trim();
    if let Some(open) = trimmed.rfind('[')
        && let Some(close) = trimmed[open..].find(']')
    {
        let inner = trimmed[open + 1..open + close].trim().to_ascii_uppercase();
        if let Some(rest) = inner.strip_prefix('T')
            && let Ok(t) = rest.trim().parse::<u8>()
        {
            return (trimmed[..open].trim().to_string(), Some(t));
        }
    }
    (trimmed.to_string(), None)
}

fn extract_magic_title_affixes<'a>(
    title: &str,
    base_name: &str,
    pool: &'a [ModTierDef],
) -> Vec<&'a ModTierDef> {
    let title_low = normalize_spaces(&title.to_ascii_lowercase());
    let base_low = normalize_spaces(&base_name.to_ascii_lowercase());
    let Some(pos) = title_low.find(&base_low) else {
        return Vec::new();
    };
    let prefix_part = title_low[..pos].trim();
    let suffix_part = title_low[pos + base_low.len()..].trim();
    let mut found = Vec::new();

    if !prefix_part.is_empty() {
        for m in pool {
            if m.side == "P" && m.name.eq_ignore_ascii_case(prefix_part) {
                found.push(m);
            }
        }
    }
    if !suffix_part.is_empty() {
        for m in pool {
            if m.side == "S" && m.name.eq_ignore_ascii_case(suffix_part) {
                found.push(m);
            }
        }
    }
    found
}

/// Normalize an observed mod line like `+43% to Cold Resistance` into `("+#% to cold resistance", [43.0])`.
fn parse_observed_line(line: &str) -> (String, Vec<f64>) {
    let bytes = line.as_bytes();
    let mut tpl = String::with_capacity(line.len());
    let mut vals = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        let is_neg = b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
        if b.is_ascii_digit() || is_neg {
            let start = i;
            if is_neg {
                i += 1;
            }
            let mut dot_seen = false;
            while i < bytes.len() {
                if bytes[i].is_ascii_digit() {
                    i += 1;
                } else if bytes[i] == b'.' && !dot_seen && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                    dot_seen = true;
                    i += 1;
                } else {
                    break;
                }
            }
            if let Ok(v) = line[start..i].parse::<f64>() {
                vals.push(v);
                tpl.push('#');
            }
        } else {
            tpl.push((b as char).to_ascii_lowercase());
            i += 1;
        }
    }
    (normalize_spaces(&tpl), vals)
}

fn line_matches_def(observed: &(String, Vec<f64>), def: &StatLineDef, relaxed: bool) -> bool {
    if !templates_match(&observed.0, &def.tpl) {
        return false;
    }
    if observed.1.len() != def.r.len() {
        return false;
    }
    if relaxed {
        return true;
    }
    observed
        .1
        .iter()
        .zip(&def.r)
        .all(|(&v, &[lo, hi])| v + 0.05 >= lo && v - 0.05 <= hi)
}

fn templates_match(obs: &str, def: &str) -> bool {
    if obs == def {
        return true;
    }
    // Tolerate leading '+' difference (e.g. OCR drops '+' or adds space before '%')
    let a = obs.trim_start_matches('+').replace(" %", "%");
    let b = def.trim_start_matches('+').replace(" %", "%");
    a == b
}

fn dist_to_range(vals: &[f64], ranges: &[[f64; 2]]) -> f64 {
    vals.iter()
        .zip(ranges)
        .map(|(&v, &[lo, hi])| {
            if v < lo {
                lo - v
            } else if v > hi {
                v - hi
            } else {
                0.0
            }
        })
        .sum()
}

fn infer_fallback_tags(raw: &str) -> Vec<String> {
    let low = raw.to_ascii_lowercase();
    let mut tags = Vec::new();
    if low.contains("fire resistance") {
        tags.extend(["resistance", "elemental_resistance", "fire_resistance"].map(str::to_string));
    } else if low.contains("cold resistance") {
        tags.extend(["resistance", "elemental_resistance", "cold_resistance"].map(str::to_string));
    } else if low.contains("lightning resistance") {
        tags.extend(
            ["resistance", "elemental_resistance", "lightning_resistance"].map(str::to_string),
        );
    } else if low.contains("chaos resistance") {
        tags.extend(["resistance", "chaos_resistance"].map(str::to_string));
    } else if low.contains("elemental resistance") {
        tags.extend(["resistance", "elemental_resistance"].map(str::to_string));
    }
    if low.contains("energy shield") && !low.contains("reduced") {
        tags.extend(["defences", "energy_shield"].map(str::to_string));
    }
    if low.contains("armour") && !low.contains("reduced") {
        tags.extend(["defences", "armour"].map(str::to_string));
    }
    if low.contains("evasion") && !low.contains("reduced") {
        tags.extend(["defences", "evasion"].map(str::to_string));
    }
    if low.contains("maximum life") || low.contains("life regeneration") {
        tags.push("life".into());
    }
    if low.contains("maximum mana") {
        tags.push("mana".into());
    }
    if low.contains("movement speed") || low.contains("attack speed") || low.contains("cast speed") {
        tags.push("speed".into());
    }
    if low.contains("to spirit") {
        tags.push("spirit".into());
    }
    tags
}

/// Sample Magic Pure-ES Helm matching the default rule (used in the UI Rule Tester & tests).
pub const SAMPLE_ES_MAGIC_HELM: &str = "\
Item Class: Helmets
Rarity: Magic
Indomitable Kamasan Tiara of Haast
--------
Energy Shield: 248 (augmented)
--------
Requirements:
Level: 72
Int: 131
--------
Item Level: 81
--------
86% increased Energy Shield
+43% to Cold Resistance";
