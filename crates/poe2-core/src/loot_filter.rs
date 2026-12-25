//! PoE2 1.0.1 ground loot filter (`.filter`) parser, auditor, deprecated-base healer,
//! and non-destructive NeverSink live-price composer.
//!
//! Strictly passive, pure-Rust file transformation:
//! - NEVER modifies the original source `.filter` in place when composing/healing.
//! - NEVER injects `/reload` or any keystrokes into the game client.
//! - Preserves comments, formatting, and `Show` / `Hide` / `Minimal` blocks.

use crate::market::PriceBook;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

/// Delimiters wrapping live-priced override blocks prepended by [`compose_synced_filter`].
pub const SYNC_BEGIN_MARKER: &str = "# === BEGIN PCB LIVE-PRICE OVERRIDES ===";
pub const SYNC_END_MARKER: &str = "# === END PCB LIVE-PRICE OVERRIDES ===";

/// PoE2 1.0.1 renamed `BaseType`s `(old_name, new_name, reason)`.
pub const RENAMED_BASETYPES_1_0_1: &[(&str, &str, &str)] = &[
    (
        "Crimson Copper",
        "Sanguar Resin",
        "Renamed in PoE2 1.0.1 (Forgemark currency rename)",
    ),
    (
        "Crimson Leather",
        "Sanguar Thread",
        "Renamed in PoE2 1.0.1 (Forgemark currency rename)",
    ),
    (
        "Crimson Silver",
        "Sanguar Oil",
        "Renamed in PoE2 1.0.1 (Forgemark currency rename)",
    ),
];

/// PoE2 1.0 removed `BaseType`s that cause client filter load failures or dead rules.
pub const REMOVED_BASETYPES_1_0: &[(&str, &str)] = &[
    (
        "Omen of Homogenising Exaltation",
        "Removed in PoE2 1.0 (Conquerors of Wraeclast)",
    ),
    (
        "Omen of Homogenising Coronation",
        "Removed in PoE2 1.0 (Conquerors of Wraeclast)",
    ),
    (
        "Omen of Homogenizing Exaltation",
        "Removed in PoE2 1.0 (Conquerors of Wraeclast)",
    ),
    (
        "Omen of Homogenizing Coronation",
        "Removed in PoE2 1.0 (Conquerors of Wraeclast)",
    ),
    ("Brutus' Brain", "Removed in PoE2 1.0"),
    ("Catha's Brilliance", "Removed in PoE2 1.0"),
];

/// PoE1-only filter keywords that fail or misbehave in PoE2 1.0.1.
pub const POE1_SYNTAX_TRAPS: &[(&str, Option<&str>, &str)] = &[
    (
        "LinkedSockets",
        None,
        "PoE1 syntax trap: PoE2 gear has no linked sockets (skill links live on Skill Gems)",
    ),
    (
        "SocketGroup",
        None,
        "PoE1 syntax trap: PoE2 has no RGB SocketGroup links",
    ),
    (
        "RGB",
        None,
        "PoE1 syntax trap: PoE2 has no chromatic RGB socket groups",
    ),
    (
        "MapTier",
        Some("WaystoneTier"),
        "PoE1 syntax trap: PoE2 uses `WaystoneTier` instead of `MapTier`",
    ),
    (
        "ShaperItem",
        None,
        "PoE1 syntax trap: Shaper influence does not exist in PoE2",
    ),
    (
        "ElderItem",
        None,
        "PoE1 syntax trap: Elder influence does not exist in PoE2",
    ),
    (
        "HasInfluence",
        None,
        "PoE1 syntax trap: PoE1 atlas influences do not exist in PoE2",
    ),
    (
        "SynthesisedItem",
        None,
        "PoE1 syntax trap: Synthesised items do not exist in PoE2",
    ),
    (
        "AlternateQuality",
        None,
        "PoE1 syntax trap: AlternateQuality gems do not exist in PoE2",
    ),
    (
        "GemQualityType",
        None,
        "PoE1 syntax trap: GemQualityType does not exist in PoE2",
    ),
    (
        "Replica",
        None,
        "PoE1 syntax trap: Heist Replica uniques do not exist in PoE2",
    ),
    (
        "BlightedMap",
        None,
        "PoE1 syntax trap: Blighted maps do not exist in PoE2",
    ),
    (
        "UberBlightedMap",
        None,
        "PoE1 syntax trap: Blight-ravaged maps do not exist in PoE2",
    ),
    (
        "Scourged",
        None,
        "PoE1 syntax trap: Scourged items do not exist in PoE2",
    ),
];

/// Recognized PoE2 `.filter` action keywords (everything else inside a block is a condition).
const ACTION_KEYWORDS: &[&str] = &[
    "SetBorderColor",
    "SetTextColor",
    "SetBackgroundColor",
    "SetFontSize",
    "PlayAlertSound",
    "PlayAlertSoundPositional",
    "CustomAlertSound",
    "CustomAlertSoundOptional",
    "DisableDropSound",
    "EnableDropSound",
    "DisableDropSoundIfAlertSound",
    "EnableDropSoundIfAlertSound",
    "MinimapIcon",
    "PlayEffect",
    "Continue",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Show,
    Hide,
    Minimal,
}

impl BlockKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Show => "Show",
            Self::Hide => "Hide",
            Self::Minimal => "Minimal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterLine {
    Condition {
        indent: String,
        keyword: String,
        operator: Option<String>,
        values: Vec<String>,
        trailing_comment: Option<String>,
        raw_line: String,
        line_no: usize,
    },
    Action {
        indent: String,
        keyword: String,
        args: String,
        trailing_comment: Option<String>,
        raw_line: String,
        line_no: usize,
    },
    Comment {
        raw_line: String,
        line_no: usize,
    },
    Blank {
        line_no: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterBlock {
    pub kind: BlockKind,
    pub header_comment: Option<String>,
    pub raw_header: String,
    pub start_line: usize,
    pub end_line: usize,
    pub lines: Vec<FilterLine>,
}

impl FilterBlock {
    pub fn has_continue(&self) -> bool {
        self.lines.iter().any(|l| {
            matches!(
                l,
                FilterLine::Action { keyword, .. } if keyword.eq_ignore_ascii_case("Continue")
            )
        })
    }
}

/// Parsed PoE2 `.filter` document with comments and block structure preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LootFilterDoc {
    pub preamble: Vec<String>,
    pub blocks: Vec<FilterBlock>,
}

impl LootFilterDoc {
    /// Render the document back into valid PoE2 `.filter` text preserving comments and layout.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for line in &self.preamble {
            out.push_str(line);
            out.push('\n');
        }
        for block in &self.blocks {
            out.push_str(&block.raw_header);
            out.push('\n');
            for line in &block.lines {
                match line {
                    FilterLine::Condition { raw_line, .. }
                    | FilterLine::Action { raw_line, .. }
                    | FilterLine::Comment { raw_line, .. } => {
                        out.push_str(raw_line);
                        out.push('\n');
                    }
                    FilterLine::Blank { .. } => {
                        out.push('\n');
                    }
                }
            }
        }
        out
    }
}

/// Split a filter line into `(code_part, optional_comment)` respecting double quotes.
fn split_comment(line: &str) -> (&str, Option<&str>) {
    let mut in_quotes = false;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => in_quotes = !in_quotes,
            b'#' if !in_quotes => {
                return (&line[..i], Some(&line[i..]));
            }
            _ => {}
        }
    }
    (line, None)
}

/// Tokenize filter values, preserving quoted strings (unquoted in output) and bare tokens.
fn tokenize_values(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut buf = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                buf.push(c);
            }
            tokens.push(buf);
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                buf.push(c);
                chars.next();
            }
            if !buf.is_empty() {
                tokens.push(buf);
            }
        }
    }
    tokens
}

fn is_comparison_op(tok: &str) -> bool {
    matches!(tok, "==" | "=" | ">=" | "<=" | ">" | "<" | "!=" | "!")
}

fn is_action_keyword(kw: &str) -> bool {
    ACTION_KEYWORDS
        .iter()
        .any(|a| a.eq_ignore_ascii_case(kw))
}

fn format_value_token(val: &str) -> String {
    format!("\"{val}\"")
}

/// Parse raw `.filter` text into a structured [`LootFilterDoc`] (transparently stripping any
/// leading Windows UTF-8 BOM `\u{FEFF}` so line-1 `Show`/`Hide`/`Minimal` headers parse cleanly).
pub fn parse_loot_filter(text: &str) -> LootFilterDoc {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut preamble = Vec::new();
    let mut blocks: Vec<FilterBlock> = Vec::new();

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();

        // Check block header (`Show`, `Hide`, `Minimal`)
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            let (code, comment) = split_comment(trimmed);
            let code_trimmed = code.trim();
            let block_kind = match code_trimmed {
                "Show" => Some(BlockKind::Show),
                "Hide" => Some(BlockKind::Hide),
                "Minimal" => Some(BlockKind::Minimal),
                _ => None,
            };
            if let Some(kind) = block_kind {
                blocks.push(FilterBlock {
                    kind,
                    header_comment: comment.map(str::to_string),
                    raw_header: line.to_string(),
                    start_line: line_no,
                    end_line: line_no,
                    lines: Vec::new(),
                });
                continue;
            }
        }

        let Some(cur) = blocks.last_mut() else {
            preamble.push(line.to_string());
            continue;
        };

        cur.end_line = line_no;
        if trimmed.is_empty() {
            cur.lines.push(FilterLine::Blank { line_no });
            continue;
        }
        if trimmed.starts_with('#') {
            cur.lines.push(FilterLine::Comment {
                raw_line: line.to_string(),
                line_no,
            });
            continue;
        }

        let indent_len = line.len() - line.trim_start().len();
        let indent = line[..indent_len].to_string();
        let (code, comment) = split_comment(line.trim_start());
        let code_trimmed = code.trim();
        let mut split_iter = code_trimmed.splitn(2, char::is_whitespace);
        let keyword = split_iter.next().unwrap_or("").to_string();
        let rest = split_iter.next().unwrap_or("").trim();

        if is_action_keyword(&keyword) {
            cur.lines.push(FilterLine::Action {
                indent,
                keyword,
                args: rest.to_string(),
                trailing_comment: comment.map(str::to_string),
                raw_line: line.to_string(),
                line_no,
            });
        } else {
            let mut tokens = tokenize_values(rest);
            let operator = if tokens.first().is_some_and(|t| is_comparison_op(t)) {
                Some(tokens.remove(0))
            } else {
                None
            };
            cur.lines.push(FilterLine::Condition {
                indent,
                keyword,
                operator,
                values: tokens,
                trailing_comment: comment.map(str::to_string),
                raw_line: line.to_string(),
                line_no,
            });
        }
    }

    LootFilterDoc { preamble, blocks }
}

// ----------------------------------------------------------------------------- Drop simulation & checklist

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ItemRarity {
    Normal = 0,
    Magic = 1,
    Rare = 2,
    Unique = 3,
}

impl ItemRarity {
    fn from_filter_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "magic" => Some(Self::Magic),
            "rare" => Some(Self::Rare),
            "unique" => Some(Self::Unique),
            _ => None,
        }
    }
}

/// Synthetic ground drop used to simulate a `.filter` file's visibility behavior.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatedDrop {
    pub label: String,
    pub category: String,
    pub item_class: String,
    pub base_type: String,
    pub rarity: ItemRarity,
    pub item_level: u32,
    pub area_level: u32,
    pub stack_size: u32,
    pub sockets: u32,
    pub quality: u32,
    pub waystone_tier: Option<u32>,
    pub corrupted: bool,
    pub fractured: bool,
    pub identified: bool,
    /// True for S-tier items where even `Minimal` (instead of `Show`) deserves a warning.
    pub high_priority: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DropVisibility {
    Shown,
    Minimal,
    Hidden,
    DefaultShown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DropSimResult {
    pub label: String,
    pub category: String,
    pub base_type: String,
    pub visibility: DropVisibility,
    pub matched_line: Option<usize>,
    pub high_priority: bool,
}

/// Built-in PoE2 1.0.1 valuable-item checklist (high-value currencies, chase uniques,
/// i82+ bases, multi-socket exceptional bases, and endgame waystones).
pub fn default_valuable_checklist() -> Vec<SimulatedDrop> {
    let mut drops = Vec::new();
    let mut add_curr = |name: &str, class: &str, high_priority: bool| {
        drops.push(SimulatedDrop {
            label: name.to_string(),
            category: "Currency".to_string(),
            item_class: class.to_string(),
            base_type: name.to_string(),
            rarity: ItemRarity::Normal,
            item_level: 82,
            area_level: 80,
            stack_size: 1,
            sockets: 0,
            quality: 0,
            waystone_tier: None,
            corrupted: false,
            fractured: false,
            identified: true,
            high_priority,
        });
    };

    // S-tier / high-value PoE2 1.0.1 currencies, omens, forgemarks, idols & essences
    add_curr("Mirror of Kalandra", "Stackable Currency", true);
    add_curr("Divine Orb", "Stackable Currency", true);
    add_curr("Hinekora's Lock", "Stackable Currency", true);
    add_curr("Fracturing Orb", "Stackable Currency", true);
    add_curr("Perfect Exalted Orb", "Stackable Currency", true);
    add_curr("Perfect Chaos Orb", "Stackable Currency", true);
    add_curr("Greater Exalted Orb", "Stackable Currency", false);
    add_curr("Chaos Orb", "Stackable Currency", false);
    add_curr("Orb of Annulment", "Stackable Currency", false);
    add_curr("Sanguar Resin", "Stackable Currency", false);
    add_curr("Sanguar Thread", "Stackable Currency", false);
    add_curr("Sanguar Oil", "Stackable Currency", false);
    add_curr("Incurable Hide", "Stackable Currency", false);
    add_curr("Undying Hide", "Stackable Currency", false);
    add_curr("Bloodvial of Eldra", "Stackable Currency", true);
    add_curr("Essence of Horror", "Stackable Currency", true);
    add_curr("Essence of Hysteria", "Stackable Currency", true);
    add_curr("Omen of Whittling", "Omen", true);
    add_curr("Omen of Light", "Omen", true);
    add_curr("Omen of Dextral Crystallisation", "Omen", true);
    add_curr("Omen of Sinistral Crystallisation", "Omen", true);
    add_curr("Ancient Rib", "Stackable Currency", false);
    add_curr("Ancient Collarbone", "Stackable Currency", false);
    add_curr("Rabbit Idol", "Socketable", true);
    add_curr("Bat Idol", "Socketable", true);
    add_curr("Amanamu's Gaze", "Socketable", true);

    // Chase Uniques
    let uniques = [
        ("Headhunter (Heavy Belt)", "Belts", "Heavy Belt"),
        ("Astramentis (Stellar Amulet)", "Amulets", "Stellar Amulet"),
        ("Ingenuity (Utility Belt)", "Belts", "Utility Belt"),
        ("Dream Fragments (Sapphire Ring)", "Rings", "Sapphire Ring"),
        ("Unique Time-Lost Diamond", "Jewels", "Time-Lost Diamond"),
    ];
    for (label, cls, base) in uniques {
        drops.push(SimulatedDrop {
            label: label.to_string(),
            category: "Chase Unique".to_string(),
            item_class: cls.to_string(),
            base_type: base.to_string(),
            rarity: ItemRarity::Unique,
            item_level: 82,
            area_level: 80,
            stack_size: 1,
            sockets: 0,
            quality: 0,
            waystone_tier: None,
            corrupted: false,
            fractured: false,
            identified: false,
            high_priority: true,
        });
    }

    // i82+ high-value crafting bases (including exceptional multi-socket bases)
    let bases = [
        ("i82 2S Sandsworn Sandals", "Boots", "Sandsworn Sandals", 2, true),
        ("i82 2S Vaal Gloves", "Gloves", "Vaal Gloves", 2, true),
        ("i82 2S Ancestral Tiara", "Helmets", "Ancestral Tiara", 2, true),
        ("i82 3S Vile Robe", "Body Armours", "Vile Robe", 3, true),
        ("i82 Omen Sceptre", "Sceptres", "Omen Sceptre", 0, false),
        ("i82 Gold Ring", "Rings", "Gold Ring", 0, false),
        ("i82 Amethyst Ring", "Rings", "Amethyst Ring", 0, false),
        ("i82 Solar Amulet", "Amulets", "Solar Amulet", 0, false),
    ];
    for (label, cls, base, sockets, hi) in bases {
        drops.push(SimulatedDrop {
            label: label.to_string(),
            category: "i82+ Craft Base".to_string(),
            item_class: cls.to_string(),
            base_type: base.to_string(),
            rarity: ItemRarity::Normal,
            item_level: 82,
            area_level: 80,
            stack_size: 1,
            sockets,
            quality: 0,
            waystone_tier: None,
            corrupted: false,
            fractured: false,
            identified: true,
            high_priority: hi,
        });
    }

    // Endgame Waystone T15
    drops.push(SimulatedDrop {
        label: "Waystone (Tier 15)".to_string(),
        category: "Endgame Map".to_string(),
        item_class: "Waystones".to_string(),
        base_type: "Waystone (Tier 15)".to_string(),
        rarity: ItemRarity::Rare,
        item_level: 82,
        area_level: 80,
        stack_size: 1,
        sockets: 0,
        quality: 0,
        waystone_tier: Some(15),
        corrupted: false,
        fractured: false,
        identified: true,
        high_priority: false,
    });

    drops
}

fn eval_numeric_cmp(actual: u32, op: Option<&str>, values: &[String]) -> bool {
    let Some(target) = values.first().and_then(|v| v.parse::<u32>().ok()) else {
        return false;
    };
    match op.unwrap_or("==") {
        "==" | "=" => actual == target,
        "!=" | "!" => actual != target,
        ">=" => actual >= target,
        "<=" => actual <= target,
        ">" => actual > target,
        "<" => actual < target,
        _ => actual == target,
    }
}

fn eval_bool_cmp(actual: bool, values: &[String]) -> bool {
    let Some(v) = values.first() else {
        return false;
    };
    let expected = v.eq_ignore_ascii_case("true") || v == "1";
    actual == expected
}

fn eval_string_list(actual: &str, op: Option<&str>, values: &[String]) -> bool {
    let act_low = actual.to_ascii_lowercase();
    let exact = matches!(op, Some("==") | Some("=") | Some("!=") | Some("!"));
    let negate = matches!(op, Some("!=") | Some("!"));
    let matched = values.iter().any(|val| {
        let v_low = val.to_ascii_lowercase();
        if exact {
            act_low == v_low
        } else {
            act_low.contains(&v_low)
        }
    });
    if negate { !matched } else { matched }
}

fn eval_rarity_cmp(actual: ItemRarity, op: Option<&str>, values: &[String]) -> bool {
    let mut parsed: Vec<ItemRarity> = values
        .iter()
        .filter_map(|v| ItemRarity::from_filter_str(v))
        .collect();
    if parsed.is_empty() {
        return false;
    }
    match op.unwrap_or("==") {
        "==" | "=" => parsed.contains(&actual),
        "!=" | "!" => !parsed.contains(&actual),
        ">=" => actual >= parsed.remove(0),
        "<=" => actual <= parsed.remove(0),
        ">" => actual > parsed.remove(0),
        "<" => actual < parsed.remove(0),
        _ => parsed.contains(&actual),
    }
}

fn block_matches_drop(block: &FilterBlock, drop: &SimulatedDrop) -> bool {
    for line in &block.lines {
        let FilterLine::Condition {
            keyword,
            operator,
            values,
            ..
        } = line
        else {
            continue;
        };
        let op = operator.as_deref();
        let matched = match keyword.to_ascii_lowercase().as_str() {
            "basetype" => eval_string_list(&drop.base_type, op, values),
            "class" => eval_string_list(&drop.item_class, op, values),
            "rarity" => eval_rarity_cmp(drop.rarity, op, values),
            "itemlevel" => eval_numeric_cmp(drop.item_level, op, values),
            "arealevel" => eval_numeric_cmp(drop.area_level, op, values),
            "stacksize" => eval_numeric_cmp(drop.stack_size, op, values),
            "sockets" => eval_numeric_cmp(drop.sockets, op, values),
            "quality" => eval_numeric_cmp(drop.quality, op, values),
            "waystonetier" | "maptier" => {
                drop.waystone_tier
                    .is_some_and(|t| eval_numeric_cmp(t, op, values))
            }
            "corrupted" => eval_bool_cmp(drop.corrupted, values),
            "fractureditem" => eval_bool_cmp(drop.fractured, values),
            "identified" => eval_bool_cmp(drop.identified, values),
            // Conditions we don't simulate (e.g., HasExplicitMod, Height, Width, Mirrored,
            // GemLevel, DropLevel, CorruptedMods) default to false when specific, so a narrow
            // specialized rule doesn't accidentally shadow our generic valuable-item checklist.
            _ => false,
        };
        if !matched {
            return false;
        }
    }
    true
}

/// Simulate how PoE2 evaluates `drop` top-to-bottom against `doc`.
pub fn simulate_drop(doc: &LootFilterDoc, drop: &SimulatedDrop) -> DropSimResult {
    let mut last_continue: Option<(BlockKind, usize)> = None;
    for block in &doc.blocks {
        if block_matches_drop(block, drop) {
            if block.has_continue() {
                last_continue = Some((block.kind, block.start_line));
                continue;
            }
            let visibility = match block.kind {
                BlockKind::Show => DropVisibility::Shown,
                BlockKind::Minimal => DropVisibility::Minimal,
                BlockKind::Hide => DropVisibility::Hidden,
            };
            return DropSimResult {
                label: drop.label.clone(),
                category: drop.category.clone(),
                base_type: drop.base_type.clone(),
                visibility,
                matched_line: Some(block.start_line),
                high_priority: drop.high_priority,
            };
        }
    }
    if let Some((kind, line_no)) = last_continue {
        let visibility = match kind {
            BlockKind::Show => DropVisibility::Shown,
            BlockKind::Minimal => DropVisibility::Minimal,
            BlockKind::Hide => DropVisibility::Hidden,
        };
        return DropSimResult {
            label: drop.label.clone(),
            category: drop.category.clone(),
            base_type: drop.base_type.clone(),
            visibility,
            matched_line: Some(line_no),
            high_priority: drop.high_priority,
        };
    }
    DropSimResult {
        label: drop.label.clone(),
        category: drop.category.clone(),
        base_type: drop.base_type.clone(),
        visibility: DropVisibility::DefaultShown,
        matched_line: None,
        high_priority: drop.high_priority,
    }
}

// ----------------------------------------------------------------------------- Auditor & Healer

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditKind {
    RenamedBaseType,
    RemovedBaseType,
    Poe1SyntaxTrap,
    HiddenValuableDrop,
    MinimizedChaseDrop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditIssue {
    pub severity: AuditSeverity,
    pub kind: AuditKind,
    pub line_no: Option<usize>,
    pub item_or_token: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterAuditReport {
    pub total_blocks: usize,
    pub show_blocks: usize,
    pub hide_blocks: usize,
    pub minimal_blocks: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub healthy: bool,
    pub issues: Vec<AuditIssue>,
    pub hidden_valuables: Vec<DropSimResult>,
    pub minimized_high_priority: Vec<DropSimResult>,
    pub checklist_passed: usize,
    pub checklist_total: usize,
}

/// Audit a PoE2 1.0.1 `.filter` document for deprecated/renamed `BaseType`s, PoE1 syntax traps,
/// and accidentally hidden valuable drops.
pub fn audit_filter(text: &str) -> FilterAuditReport {
    let doc = parse_loot_filter(text);
    audit_filter_doc(&doc)
}

pub fn audit_filter_doc(doc: &LootFilterDoc) -> FilterAuditReport {
    let mut issues = Vec::new();
    let mut show_blocks = 0usize;
    let mut hide_blocks = 0usize;
    let mut minimal_blocks = 0usize;

    for block in &doc.blocks {
        match block.kind {
            BlockKind::Show => show_blocks += 1,
            BlockKind::Hide => hide_blocks += 1,
            BlockKind::Minimal => minimal_blocks += 1,
        }
        for line in &block.lines {
            let FilterLine::Condition {
                keyword,
                values,
                line_no,
                ..
            } = line
            else {
                continue;
            };

            // 1. Check PoE1 syntax traps
            for &(trap_kw, replacement, reason) in POE1_SYNTAX_TRAPS {
                if keyword.eq_ignore_ascii_case(trap_kw) {
                    issues.push(AuditIssue {
                        severity: AuditSeverity::Error,
                        kind: AuditKind::Poe1SyntaxTrap,
                        line_no: Some(*line_no),
                        item_or_token: keyword.clone(),
                        message: reason.to_string(),
                        suggestion: Some(match replacement {
                            Some(rep) => format!("Replace `{keyword}` with `{rep}`"),
                            None => format!("Remove PoE1-only `{keyword}` condition"),
                        }),
                    });
                }
            }

            // 2. Check PoE2 1.0 / 1.0.1 renamed or removed BaseTypes
            if keyword.eq_ignore_ascii_case("BaseType") {
                for val in values {
                    for &(old_name, new_name, reason) in RENAMED_BASETYPES_1_0_1 {
                        if val.eq_ignore_ascii_case(old_name) {
                            issues.push(AuditIssue {
                                severity: AuditSeverity::Error,
                                kind: AuditKind::RenamedBaseType,
                                line_no: Some(*line_no),
                                item_or_token: val.clone(),
                                message: format!("`{val}` -> `{new_name}`: {reason}"),
                                suggestion: Some(format!("Rename `{val}` to `{new_name}`")),
                            });
                        }
                    }
                    let val_low = val.to_ascii_lowercase();
                    let mut matched_removed = false;
                    for &(removed_name, reason) in REMOVED_BASETYPES_1_0 {
                        if val.eq_ignore_ascii_case(removed_name) {
                            issues.push(AuditIssue {
                                severity: AuditSeverity::Error,
                                kind: AuditKind::RemovedBaseType,
                                line_no: Some(*line_no),
                                item_or_token: val.clone(),
                                message: format!("`{val}` was removed: {reason}"),
                                suggestion: Some(format!("Remove `{val}` from BaseType list")),
                            });
                            matched_removed = true;
                            break;
                        }
                    }
                    if !matched_removed
                        && (val_low.contains("homogenising") || val_low.contains("homogenizing"))
                    {
                        issues.push(AuditIssue {
                            severity: AuditSeverity::Error,
                            kind: AuditKind::RemovedBaseType,
                            line_no: Some(*line_no),
                            item_or_token: val.clone(),
                            message: format!(
                                "`{val}` references removed Homogenising Omen in PoE2 1.0"
                            ),
                            suggestion: Some(format!("Remove `{val}` from BaseType list")),
                        });
                    }
                }
            }
        }
    }

    // 3. Simulate valuable-item checklist
    let checklist = default_valuable_checklist();
    let checklist_total = checklist.len();
    let mut hidden_valuables = Vec::new();
    let mut minimized_high_priority = Vec::new();
    let mut checklist_passed = 0usize;

    for drop in &checklist {
        let res = simulate_drop(doc, drop);
        match res.visibility {
            DropVisibility::Hidden => {
                issues.push(AuditIssue {
                    severity: AuditSeverity::Error,
                    kind: AuditKind::HiddenValuableDrop,
                    line_no: res.matched_line,
                    item_or_token: res.label.clone(),
                    message: format!(
                        "Valuable {} drop `{}` is HIDDEN by block at line {}",
                        res.category,
                        res.label,
                        res.matched_line
                            .map(|l| l.to_string())
                            .unwrap_or_else(|| "?".into())
                    ),
                    suggestion: Some(format!(
                        "Add a `Show` rule for `{}` above line {}",
                        res.base_type,
                        res.matched_line.unwrap_or(1)
                    )),
                });
                hidden_valuables.push(res);
            }
            DropVisibility::Minimal if res.high_priority => {
                issues.push(AuditIssue {
                    severity: AuditSeverity::Warning,
                    kind: AuditKind::MinimizedChaseDrop,
                    line_no: res.matched_line,
                    item_or_token: res.label.clone(),
                    message: format!(
                        "High-priority {} drop `{}` is only shown as `Minimal` at line {}",
                        res.category,
                        res.label,
                        res.matched_line
                            .map(|l| l.to_string())
                            .unwrap_or_else(|| "?".into())
                    ),
                    suggestion: Some(format!("Upgrade `{}` to a full `Show` alert", res.base_type)),
                });
                minimized_high_priority.push(res);
            }
            _ => {
                checklist_passed += 1;
            }
        }
    }

    let error_count = issues
        .iter()
        .filter(|i| i.severity == AuditSeverity::Error)
        .count();
    let warning_count = issues
        .iter()
        .filter(|i| i.severity == AuditSeverity::Warning)
        .count();

    FilterAuditReport {
        total_blocks: doc.blocks.len(),
        show_blocks,
        hide_blocks,
        minimal_blocks,
        error_count,
        warning_count,
        healthy: error_count == 0,
        issues,
        hidden_valuables,
        minimized_high_priority,
        checklist_passed,
        checklist_total,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealAction {
    pub line_no: usize,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterHealReport {
    pub renamed_count: usize,
    pub removed_basetypes_count: usize,
    pub syntax_traps_fixed: usize,
    pub dead_blocks_commented: usize,
    pub actions: Vec<HealAction>,
    pub audit_after: FilterAuditReport,
}

fn is_removed_basetype(val: &str) -> bool {
    let low = val.to_ascii_lowercase();
    REMOVED_BASETYPES_1_0
        .iter()
        .any(|&(name, _)| val.eq_ignore_ascii_case(name))
        || low.contains("homogenising")
        || low.contains("homogenizing")
}

/// Auto-heal PoE2 1.0.1 renamed/removed `BaseType`s and PoE1 syntax traps, returning
/// `(healed_filter_text, report)`. Never mutates any file on disk.
pub fn heal_filter(text: &str) -> (String, FilterHealReport) {
    let mut doc = parse_loot_filter(text);
    let mut renamed_count = 0usize;
    let mut removed_basetypes_count = 0usize;
    let mut syntax_traps_fixed = 0usize;
    let mut dead_blocks_commented = 0usize;
    let mut actions = Vec::new();

    for block in &mut doc.blocks {
        let mut block_became_dead = false;

        for line in &mut block.lines {
            let mut replace_with_comment: Option<(String, usize)> = None;
            if let FilterLine::Condition {
                indent,
                keyword,
                operator,
                values,
                trailing_comment,
                raw_line,
                line_no,
            } = line
            {
                // 1. Heal PoE1 syntax traps
                let mut trap_handled = false;
                for &(trap_kw, replacement, _) in POE1_SYNTAX_TRAPS {
                    if keyword.eq_ignore_ascii_case(trap_kw) {
                        syntax_traps_fixed += 1;
                        if let Some(rep) = replacement {
                            let op_part = operator
                                .as_deref()
                                .map(|o| format!(" {o}"))
                                .unwrap_or_default();
                            let vals_part = if values.is_empty() {
                                String::new()
                            } else {
                                format!(" {}", values.join(" "))
                            };
                            let cmt_part = trailing_comment
                                .as_deref()
                                .map(|c| format!(" {c}"))
                                .unwrap_or_default();
                            let old_kw = keyword.clone();
                            *keyword = rep.to_string();
                            *raw_line = format!(
                                "{indent}{rep}{op_part}{vals_part}{cmt_part} # [pcb heal] migrated {old_kw} -> {rep}"
                            );
                            actions.push(HealAction {
                                line_no: *line_no,
                                kind: "syntax_migrated".into(),
                                detail: format!("Migrated `{old_kw}` -> `{rep}`"),
                            });
                        } else {
                            let orig = raw_line.trim().to_string();
                            actions.push(HealAction {
                                line_no: *line_no,
                                kind: "syntax_trap_commented".into(),
                                detail: format!("Commented PoE1-only condition `{orig}`"),
                            });
                            replace_with_comment = Some((
                                format!("{indent}# [pcb heal] removed PoE1 syntax trap: {orig}"),
                                *line_no,
                            ));
                        }
                        trap_handled = true;
                        break;
                    }
                }

                // 2. Heal BaseType renames & removals
                if !trap_handled && keyword.eq_ignore_ascii_case("BaseType") {
                    let mut changed = false;
                    let mut new_vals = Vec::with_capacity(values.len());
                    let mut seen: HashSet<String> = HashSet::new();

                    for val in values.iter() {
                        if let Some(&(_, new_name, _)) = RENAMED_BASETYPES_1_0_1
                            .iter()
                            .find(|&&(old_name, _, _)| val.eq_ignore_ascii_case(old_name))
                        {
                            renamed_count += 1;
                            changed = true;
                            actions.push(HealAction {
                                line_no: *line_no,
                                kind: "renamed_basetype".into(),
                                detail: format!("Renamed `{val}` -> `{new_name}`"),
                            });
                            if seen.insert(new_name.to_ascii_lowercase()) {
                                new_vals.push(new_name.to_string());
                            }
                        } else if is_removed_basetype(val) {
                            removed_basetypes_count += 1;
                            changed = true;
                            actions.push(HealAction {
                                line_no: *line_no,
                                kind: "removed_basetype".into(),
                                detail: format!("Removed PoE2 1.0 deprecated BaseType `{val}`"),
                            });
                        } else if seen.insert(val.to_ascii_lowercase()) {
                            new_vals.push(val.clone());
                        }
                    }

                    if changed {
                        if new_vals.is_empty() {
                            block_became_dead = true;
                            let orig = raw_line.trim().to_string();
                            replace_with_comment = Some((
                                format!("{indent}# [pcb heal] all BaseTypes deprecated: {orig}"),
                                *line_no,
                            ));
                        } else {
                            *values = new_vals;
                            let op_part = operator
                                .as_deref()
                                .map(|o| format!(" {o}"))
                                .unwrap_or_default();
                            let vals_fmt: Vec<String> =
                                values.iter().map(|v| format_value_token(v)).collect();
                            let cmt_part = trailing_comment
                                .as_deref()
                                .map(|c| format!(" {c}"))
                                .unwrap_or_default();
                            *raw_line = format!(
                                "{indent}{keyword}{op_part} {}{cmt_part}",
                                vals_fmt.join(" ")
                            );
                        }
                    }
                }
            }
            if let Some((raw_comment, ln)) = replace_with_comment {
                *line = FilterLine::Comment {
                    raw_line: raw_comment,
                    line_no: ln,
                };
            }
        }

        if block_became_dead {
            dead_blocks_commented += 1;
            let orig_hdr = block.raw_header.clone();
            block.raw_header =
                format!("# [pcb heal] disabled block with only removed PoE2 1.0 BaseTypes: {orig_hdr}");
            for line in &mut block.lines {
                match line {
                    FilterLine::Condition {
                        raw_line, line_no, ..
                    }
                    | FilterLine::Action {
                        raw_line, line_no, ..
                    } => {
                        let orig = raw_line.clone();
                        *line = FilterLine::Comment {
                            raw_line: format!("# {orig}"),
                            line_no: *line_no,
                        };
                    }
                    FilterLine::Comment { .. } | FilterLine::Blank { .. } => {}
                }
            }
        }
    }

    let healed_text = doc.render();
    let audit_after = audit_filter(&healed_text);
    (
        healed_text,
        FilterHealReport {
            renamed_count,
            removed_basetypes_count,
            syntax_traps_fixed,
            dead_blocks_commented,
            actions,
            audit_after,
        },
    )
}

// ----------------------------------------------------------------------------- Non-Destructive Live-Price Composer

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SyncTierConfig {
    /// Minimum Divine value for S-tier override blocks (default: `5.0`).
    pub s_tier_div: f64,
    /// Minimum Divine value for A-tier override blocks (default: `1.0`).
    pub a_tier_div: f64,
    /// Minimum Divine value for B-tier override blocks (default: `0.20`).
    pub b_tier_div: f64,
    /// Minimum listings required for unique/non-exchange items when `listings` is present.
    pub min_listings: u32,
}

impl Default for SyncTierConfig {
    fn default() -> Self {
        Self {
            s_tier_div: 5.0,
            a_tier_div: 1.0,
            b_tier_div: 0.20,
            min_listings: 5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterSyncReport {
    pub league: String,
    pub s_tier_count: usize,
    pub a_tier_count: usize,
    pub b_tier_count: usize,
    pub skipped_outliers: usize,
    pub skipped_thin_liquidity: usize,
    pub s_tier_items: Vec<String>,
    pub a_tier_items: Vec<String>,
    pub b_tier_items: Vec<String>,
}

/// Remove any existing PCB live-price override header block from `base_text` so re-syncing
/// is clean and idempotent.
pub fn strip_existing_sync_header(base_text: &str) -> String {
    let base_text = base_text.strip_prefix('\u{FEFF}').unwrap_or(base_text);
    let mut out = String::with_capacity(base_text.len());
    let mut inside = false;
    for line in base_text.lines() {
        let trimmed = line.trim();
        if trimmed == SYNC_BEGIN_MARKER {
            inside = true;
            continue;
        }
        if inside {
            if trimmed == SYNC_END_MARKER {
                inside = false;
            }
            continue;
        }
        out.push_str(line.trim_end_matches('\r'));
        out.push('\n');
    }
    out.trim_start_matches('\n').to_string()
}

fn is_ground_currency_category(category: &str) -> bool {
    matches!(
        category,
        "Currency"
            | "Ritual"
            | "Fragments"
            | "Forgemarks"
            | "Essences"
            | "SoulCores"
            | "Idols"
            | "Runes"
            | "Delirium"
            | "Verisium"
            | "Expedition"
            | "Abyss"
            | "Breach"
            | "LineageSupportGems"
    )
}

fn format_basetype_list_chunks(items: &[String], max_per_block: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    for chunk in items.chunks(max_per_block.max(1)) {
        let joined: Vec<String> = chunk.iter().map(|s| format!("\"{s}\"")).collect();
        chunks.push(joined.join(" "));
    }
    chunks
}

/// Non-destructively compose a live-priced PoE2 `.filter` string by prepending S/A/B tier
/// currency & chase override blocks derived from `book` ahead of `base_filter_text`.
///
/// Entries flagged with `price_outlier` (unverified fat-finger spikes) or `thin_liquidity`
/// are automatically excluded so market manipulation never pollutes in-game drop alerts.
pub fn compose_synced_filter(
    base_filter_text: &str,
    book: &PriceBook,
    cfg: SyncTierConfig,
) -> (String, FilterSyncReport) {
    let mut s_tier: BTreeMap<String, f64> = BTreeMap::new();
    let mut a_tier: BTreeMap<String, f64> = BTreeMap::new();
    let mut b_tier: BTreeMap<String, f64> = BTreeMap::new();
    let mut skipped_outliers = 0usize;
    let mut skipped_thin_liquidity = 0usize;

    for (name, price) in &book.by_name {
        if !is_ground_currency_category(&price.category) {
            continue;
        }
        if is_removed_basetype(name) {
            continue;
        }
        // Reject unverified fat-finger outliers and thin-liquidity manipulation spikes
        if price.price_outlier && price.cx_divine.is_none() {
            skipped_outliers += 1;
            continue;
        }
        if price.thin_liquidity {
            skipped_thin_liquidity += 1;
            continue;
        }
        if let Some(listings) = price.listings
            && listings < cfg.min_listings
        {
            skipped_thin_liquidity += 1;
            continue;
        }
        if !price.divine.is_finite() || price.divine < cfg.b_tier_div {
            continue;
        }

        if price.divine >= cfg.s_tier_div {
            s_tier.insert(name.clone(), price.divine);
        } else if price.divine >= cfg.a_tier_div {
            a_tier.insert(name.clone(), price.divine);
        } else {
            b_tier.insert(name.clone(), price.divine);
        }
    }

    let s_items: Vec<String> = s_tier.keys().cloned().collect();
    let a_items: Vec<String> = a_tier.keys().cloned().collect();
    let b_items: Vec<String> = b_tier.keys().cloned().collect();

    let mut header = String::new();
    let _ = writeln!(header, "{SYNC_BEGIN_MARKER}");
    let _ = writeln!(
        header,
        "# Generated by PoE2 Crafting Bench (pcb filter sync) | League: {}",
        book.league
    );
    let _ = writeln!(
        header,
        "# Non-destructive live-price overrides prepended ahead of base filter (reload manually in PoE2 Options -> Game)."
    );
    let _ = writeln!(
        header,
        "# Tiers: S >= {:.2}d ({} items) | A >= {:.2}d ({} items) | B >= {:.2}d ({} items)",
        cfg.s_tier_div,
        s_items.len(),
        cfg.a_tier_div,
        a_items.len(),
        cfg.b_tier_div,
        b_items.len()
    );
    let _ = writeln!(header);

    for (idx, chunk) in format_basetype_list_chunks(&s_items, 20).iter().enumerate() {
        let _ = writeln!(
            header,
            "Show # $pcb->live_s_tier_{} (>= {:.2}d)",
            idx + 1,
            cfg.s_tier_div
        );
        let _ = writeln!(header, "    BaseType == {chunk}");
        let _ = writeln!(header, "    SetFontSize 45");
        let _ = writeln!(header, "    SetTextColor 255 0 0 255");
        let _ = writeln!(header, "    SetBorderColor 255 0 0 255");
        let _ = writeln!(header, "    SetBackgroundColor 255 255 255 255");
        let _ = writeln!(header, "    PlayAlertSound 6 300");
        let _ = writeln!(header, "    PlayEffect Red");
        let _ = writeln!(header, "    MinimapIcon 0 Red Star");
        let _ = writeln!(header);
    }

    for (idx, chunk) in format_basetype_list_chunks(&a_items, 25).iter().enumerate() {
        let _ = writeln!(
            header,
            "Show # $pcb->live_a_tier_{} (>= {:.2}d)",
            idx + 1,
            cfg.a_tier_div
        );
        let _ = writeln!(header, "    BaseType == {chunk}");
        let _ = writeln!(header, "    SetFontSize 42");
        let _ = writeln!(header, "    SetTextColor 255 215 0 255");
        let _ = writeln!(header, "    SetBorderColor 255 215 0 255");
        let _ = writeln!(header, "    SetBackgroundColor 55 25 10 245");
        let _ = writeln!(header, "    PlayAlertSound 1 300");
        let _ = writeln!(header, "    PlayEffect Yellow");
        let _ = writeln!(header, "    MinimapIcon 0 Yellow Star");
        let _ = writeln!(header);
    }

    for (idx, chunk) in format_basetype_list_chunks(&b_items, 30).iter().enumerate() {
        let _ = writeln!(
            header,
            "Show # $pcb->live_b_tier_{} (>= {:.2}d)",
            idx + 1,
            cfg.b_tier_div
        );
        let _ = writeln!(header, "    BaseType == {chunk}");
        let _ = writeln!(header, "    SetFontSize 38");
        let _ = writeln!(header, "    SetTextColor 20 240 220 255");
        let _ = writeln!(header, "    SetBorderColor 20 240 220 255");
        let _ = writeln!(header, "    SetBackgroundColor 15 35 45 240");
        let _ = writeln!(header, "    PlayAlertSound 2 250");
        let _ = writeln!(header, "    PlayEffect Blue");
        let _ = writeln!(header, "    MinimapIcon 1 Blue Circle");
        let _ = writeln!(header);
    }

    let _ = writeln!(header, "{SYNC_END_MARKER}");
    let _ = writeln!(header);

    let clean_base = strip_existing_sync_header(base_filter_text);
    let combined = format!("{header}{clean_base}");

    let report = FilterSyncReport {
        league: book.league.clone(),
        s_tier_count: s_items.len(),
        a_tier_count: a_items.len(),
        b_tier_count: b_items.len(),
        skipped_outliers,
        skipped_thin_liquidity,
        s_tier_items: s_items,
        a_tier_items: a_items,
        b_tier_items: b_items,
    };

    (combined, report)
}

/// Write a composed or healed `.filter` atomically to `out_path`, refusing to overwrite
/// `source_path` in place so the user's original base filter is never mutated.
pub fn write_filter_non_destructive(
    source_path: &Path,
    out_path: &Path,
    content: &str,
) -> Result<()> {
    let same_path = match (source_path.canonicalize(), out_path.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => source_path == out_path,
    };
    if same_path {
        bail!(
            "Refusing to overwrite source filter `{}` in place — choose a distinct `--out` path (non-destructive invariant).",
            source_path.display()
        );
    }

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create output directory {}", parent.display()))?;
    }

    let tmp_name = format!(
        ".{}.{}.tmp",
        out_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("filter"),
        std::process::id()
    );
    let tmp_path = out_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    std::fs::write(&tmp_path, content)
        .with_context(|| format!("Failed to write temp filter {}", tmp_path.display()))?;
    if out_path.exists() {
        let _ = std::fs::remove_file(out_path);
    }
    std::fs::rename(&tmp_path, out_path).with_context(|| {
        format!(
            "Failed to atomically move {} to {}",
            tmp_path.display(),
            out_path.display()
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::Price;

    #[test]
    fn parser_preserves_show_hide_minimal_comments_and_roundtrips() {
        let src = "\
# Header comment
# League: Conquerors of Wraeclast

Show # $type->currency
    Class == \"Stackable Currency\"
    BaseType == \"Divine Orb\" \"Mirror of Kalandra\"
    SetFontSize 45

Minimal # $type->low_currency
    BaseType == \"Scroll of Wisdom\"
    SetFontSize 24

Hide
    Rarity == Normal
    ItemLevel < 65
";
        let doc = parse_loot_filter(src);
        assert_eq!(doc.preamble.len(), 3);
        assert_eq!(doc.blocks.len(), 3);
        assert_eq!(doc.blocks[0].kind, BlockKind::Show);
        assert_eq!(doc.blocks[1].kind, BlockKind::Minimal);
        assert_eq!(doc.blocks[2].kind, BlockKind::Hide);
        assert_eq!(doc.render(), src);
    }

    #[test]
    fn auditor_and_healer_fix_1_0_1_renames_removed_omens_and_poe1_traps() {
        let broken = "\
Show # Old 1.0.0 forgemarks & removed omens
    BaseType == \"Crimson Copper\" \"Crimson Leather\" \"Crimson Silver\" \"Omen of Homogenising Exaltation\"
    SetFontSize 40

Show # Dead block with only removed omen
    BaseType == \"Omen of Homogenising Coronation\"
    SetFontSize 42

Show # PoE1 syntax traps
    LinkedSockets >= 5
    SocketGroup RGB
    MapTier >= 15
    Class == \"Waystones\"
    SetFontSize 40

Hide
    BaseType == \"Divine Orb\"
";
        let audit = audit_filter(broken);
        assert!(!audit.healthy);
        assert!(
            audit
                .issues
                .iter()
                .any(|i| i.kind == AuditKind::RenamedBaseType && i.item_or_token == "Crimson Copper")
        );
        assert!(
            audit
                .issues
                .iter()
                .any(|i| i.kind == AuditKind::RemovedBaseType
                    && i.item_or_token == "Omen of Homogenising Exaltation")
        );
        assert!(
            audit
                .issues
                .iter()
                .any(|i| i.kind == AuditKind::Poe1SyntaxTrap && i.item_or_token == "LinkedSockets")
        );
        assert!(
            audit
                .issues
                .iter()
                .any(|i| i.kind == AuditKind::Poe1SyntaxTrap && i.item_or_token == "SocketGroup")
        );
        assert!(
            audit
                .issues
                .iter()
                .any(|i| i.kind == AuditKind::HiddenValuableDrop && i.item_or_token == "Divine Orb")
        );

        let (healed, report) = heal_filter(broken);
        assert_eq!(report.renamed_count, 3);
        assert_eq!(report.removed_basetypes_count, 2);
        assert_eq!(report.syntax_traps_fixed, 3);
        assert_eq!(report.dead_blocks_commented, 1);
        assert!(healed.contains("\"Sanguar Resin\" \"Sanguar Thread\" \"Sanguar Oil\""));
        assert!(!healed.contains("Omen of Homogenising Exaltation"));
        assert!(healed.contains("# [pcb heal] removed PoE1 syntax trap: LinkedSockets >= 5"));
        assert!(healed.contains("# [pcb heal] removed PoE1 syntax trap: SocketGroup RGB"));
        assert!(healed.contains("WaystoneTier >= 15"));
        // The hidden Divine Orb rule was NOT auto-removed (user policy), so audit_after still flags it!
        assert_eq!(report.audit_after.hidden_valuables.len(), 1);
        assert_eq!(report.audit_after.hidden_valuables[0].base_type, "Divine Orb");
    }

    #[test]
    fn simulation_respects_continue_and_catches_hidden_i82_bases_and_chase_uniques() {
        let filter = "\
Show
    Class == \"Stackable Currency\"
    SetFontSize 40
    Continue

Show
    BaseType == \"Divine Orb\"
    PlayAlertSound 6 300

Hide
    Rarity == Unique
    BaseType == \"Heavy Belt\"

Hide
    ItemLevel >= 82
    BaseType == \"Sandsworn Sandals\"
";
        let audit = audit_filter(filter);
        assert!(
            audit
                .hidden_valuables
                .iter()
                .any(|d| d.base_type == "Heavy Belt")
        );
        assert!(
            audit
                .hidden_valuables
                .iter()
                .any(|d| d.base_type == "Sandsworn Sandals")
        );
        assert!(
            !audit
                .hidden_valuables
                .iter()
                .any(|d| d.base_type == "Divine Orb")
        );
    }

    #[test]
    fn non_destructive_composer_prepends_live_tiers_skips_outliers_and_is_idempotent() {
        let base = "Show\n    Class == \"Stackable Currency\"\n    SetFontSize 35\n";
        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.by_name.insert(
            "Mirror of Kalandra".into(),
            Price::simple(950.0, 95000.0, 23750.0, "Currency"),
        );
        book.by_name.insert(
            "Omen of Whittling".into(),
            Price::simple(3.2, 320.0, 80.0, "Ritual"),
        );
        book.by_name.insert(
            "Incurable Hide".into(),
            Price::simple(0.45, 45.0, 11.25, "Forgemarks"),
        );
        // Fat-finger outlier without CX verification must be skipped
        let mut spike = Price::simple(420.0, 42000.0, 10500.0, "Currency");
        spike.price_outlier = true;
        book.by_name.insert("Orb of Augmentation".into(), spike);
        // Thin liquidity item must be skipped
        let mut thin = Price::simple(12.0, 1200.0, 300.0, "Currency");
        thin.thin_liquidity = true;
        book.by_name.insert("Fake Thin Currency".into(), thin);

        let (synced1, rep1) = compose_synced_filter(base, &book, SyncTierConfig::default());
        assert_eq!(rep1.s_tier_count, 1);
        assert_eq!(rep1.a_tier_count, 1);
        assert_eq!(rep1.b_tier_count, 1);
        assert_eq!(rep1.skipped_outliers, 1);
        assert_eq!(rep1.skipped_thin_liquidity, 1);
        assert!(synced1.contains("BaseType == \"Mirror of Kalandra\""));
        assert!(synced1.contains("BaseType == \"Omen of Whittling\""));
        assert!(synced1.contains("BaseType == \"Incurable Hide\""));
        assert!(!synced1.contains("Orb of Augmentation"));
        assert!(!synced1.contains("Fake Thin Currency"));
        assert!(synced1.ends_with(base));

        // Re-syncing an already-synced filter replaces header cleanly without duplicating it
        let (synced2, _) = compose_synced_filter(&synced1, &book, SyncTierConfig::default());
        assert_eq!(synced1, synced2);
        assert_eq!(synced2.matches(SYNC_BEGIN_MARKER).count(), 1);
    }

    #[test]
    fn write_filter_non_destructive_refuses_in_place_overwrite() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_loot_filter_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let src = tmp.join("base.filter");
        let out = tmp.join("synced.filter");
        std::fs::write(&src, "Show\n").unwrap();

        let err = write_filter_non_destructive(&src, &src, "Hide\n").unwrap_err();
        assert!(err.to_string().contains("Refusing to overwrite source filter"));
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "Show\n");

        write_filter_non_destructive(&src, &out, "Show\n    SetFontSize 42\n").unwrap();
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "Show\n");
        assert!(std::fs::read_to_string(&out).unwrap().contains("SetFontSize 42"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parser_and_auditor_handle_utf8_bom_windows_filters() {
        let bom_filter = "\u{FEFF}Show # Windows Notepad / PowerShell UTF-8 BOM\r\n    BaseType == \"Crimson Copper\" \"Omen of Homogenising Exaltation\"\r\n    LinkedSockets >= 4\r\n    SetFontSize 40\r\n";
        let doc = parse_loot_filter(bom_filter);
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(doc.blocks[0].kind, BlockKind::Show);
        let audit = audit_filter(bom_filter);
        assert!(!audit.healthy);
        assert_eq!(audit.error_count, 3);
        let (healed, rep) = heal_filter(bom_filter);
        assert_eq!(rep.renamed_count, 1);
        assert_eq!(rep.removed_basetypes_count, 1);
        assert_eq!(rep.syntax_traps_fixed, 1);
        assert!(healed.contains("\"Sanguar Resin\""));
    }
}
