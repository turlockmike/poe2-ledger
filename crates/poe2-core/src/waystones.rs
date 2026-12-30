//! Waystone & Tablet mod catalog, fuzzy OCR matcher (EN + DE, Levenshtein + semi-global substring),
//! tooltip parsers, Trade2 query synthesis, and stash search regex generator.

use crate::market::lower_with_tolerance;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModLineSpec {
    pub text: String,
    #[serde(default)]
    pub de: Option<String>,
    pub stat: String,
    #[serde(default)]
    pub min: Option<i32>,
    #[serde(default)]
    pub max: Option<i32>,
    #[serde(default)]
    pub tiers: Option<Vec<[i32; 2]>>,
    #[serde(default)]
    pub trade: Option<String>,
    #[serde(default)]
    pub trade_negated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaystoneModSpec {
    pub kind: String,
    pub names: Vec<String>,
    pub lines: Vec<ModLineSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaystoneModFile {
    #[serde(default)]
    pub source: String,
    pub mods: Vec<WaystoneModSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabletKindSpec {
    pub name: String,
    #[serde(default)]
    pub de: Option<String>,
    pub id: String,
    pub tag: String,
    pub implicit: Vec<String>,
    #[serde(default)]
    pub implicit_de: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabletModSpec {
    pub kind: String,
    #[serde(default)]
    pub tablet: Option<String>,
    pub names: Vec<String>,
    pub lines: Vec<ModLineSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabletModFile {
    #[serde(default)]
    pub source: String,
    pub kinds: Vec<TabletKindSpec>,
    pub mods: Vec<TabletModSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMod {
    pub stat: String,
    pub text: String,
    pub trade_id: Option<String>,
    pub trade_negated: bool,
    pub value: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaystoneReading {
    pub tier: Option<i32>,
    pub unidentified: bool,
    pub corrupted: bool,
    pub revives: Option<i32>,
    pub item_rarity: Option<i32>,
    pub pack_size: Option<i32>,
    pub monster_rarity: Option<i32>,
    pub effectiveness: Option<i32>,
    pub drop_chance: Option<i32>,
    pub mods: Vec<ParsedMod>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabletReading {
    pub kind: Option<String>,
    pub item_level: Option<i32>,
    pub uses_remaining: Option<i32>,
    pub mods: Vec<ParsedMod>,
}

/// Structured summary parsed from the in-map top-right `Tab` overlay panel (manual scan hotkey).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapOverlayReading {
    #[serde(default)]
    pub map_name: Option<String>,
    #[serde(default)]
    pub area_level: Option<u32>,
    #[serde(default)]
    pub rarity_inc_pct: Option<i32>,
    #[serde(default)]
    pub rarity_more_pct: Option<i32>,
    #[serde(default)]
    pub quantity_inc_pct: Option<i32>,
    #[serde(default)]
    pub pack_size_inc_pct: Option<i32>,
    #[serde(default)]
    pub pack_size_more_pct: Option<i32>,
    #[serde(default)]
    pub rare_monsters_inc_pct: Option<i32>,
    #[serde(default)]
    pub magic_rare_more_pct: Option<i32>,
    #[serde(default)]
    pub monster_rarity_inc_pct: Option<i32>,
    #[serde(default)]
    pub rare_mods_inc_pct: Option<i32>,
    #[serde(default)]
    pub rare_mods_more_pct: Option<i32>,
    #[serde(default)]
    pub effectiveness_more_pct: Option<i32>,
    #[serde(default)]
    pub waystones_more_pct: Option<i32>,
    #[serde(default)]
    pub mechanics: Vec<String>,
    #[serde(default)]
    pub raw_lines: Vec<String>,
}

impl MapOverlayReading {
    /// Compact 1-line HUD confirmation toast shown after capturing in-map overlay mods.
    pub fn hud_summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let name = self.map_name.as_deref().unwrap_or("Map");
        if let Some(lvl) = self.area_level {
            parts.push(format!("{name} Lv{lvl}"));
        } else {
            parts.push(name.to_string());
        }
        let mut iir = Vec::new();
        if let Some(v) = self.rarity_inc_pct {
            iir.push(format!("+{v}% inc"));
        }
        if let Some(v) = self.rarity_more_pct {
            iir.push(format!("+{v}% more"));
        }
        if !iir.is_empty() {
            parts.push(format!("IIR {}", iir.join(" / ")));
        }
        if let Some(v) = self.rare_monsters_inc_pct {
            parts.push(format!("+{v}% Rares"));
        }
        if !self.mechanics.is_empty() {
            parts.push(self.mechanics.join(", "));
        }
        format!("Map Mods Captured: {}", parts.join(" | "))
    }

    /// Count of populated scaling fields + mechanics used to prevent weaker re-scans from
    /// overwriting a richer in-map overlay capture.
    pub fn richness(&self) -> usize {
        let fields = [
            self.rarity_inc_pct,
            self.rarity_more_pct,
            self.quantity_inc_pct,
            self.pack_size_inc_pct,
            self.pack_size_more_pct,
            self.rare_monsters_inc_pct,
            self.magic_rare_more_pct,
            self.monster_rarity_inc_pct,
            self.rare_mods_inc_pct,
            self.rare_mods_more_pct,
            self.effectiveness_more_pct,
            self.waystones_more_pct,
        ]
        .iter()
        .filter(|v| v.is_some())
        .count();
        usize::from(self.area_level.is_some()) * 3
            + usize::from(self.map_name.is_some())
            + fields * 2
            + self.mechanics.len()
    }

    /// Semicolon-joined summary of non-header combat/area mods for CSV export.
    pub fn mods_summary(&self) -> String {
        let mut kept: Vec<String> = Vec::new();
        for line in &self.raw_lines {
            let low = line.to_ascii_lowercase();
            if low.contains("monster level")
                || low.contains("league")
                || low.contains("realm")
                || low.contains("free for all")
                || low.contains("permanent allocation")
                || low.contains("short allocation")
                || low.contains("monsters remain")
                || low == "checkpoint"
                || low.contains("map objectives")
                || low.contains("map content")
                || low.contains("ectives")
                || self
                    .map_name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(line.trim()))
            {
                continue;
            }
            // Skip pure summary lines already broken out into dedicated numeric columns
            if low.contains("rarity of items found")
                || low.contains("pack size")
                || low.contains("number of rare monsters")
                || low.contains("magic and rare monsters")
                || low.contains("monster rarity")
                || low.contains("chance of monster modifiers")
                || low.contains("more effectiveness")
                || low.contains("waystones found")
            {
                continue;
            }
            let trimmed = line.trim();
            if !trimmed.is_empty() && !kept.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                kept.push(trimmed.to_string());
            }
        }
        kept.join("; ")
    }
}

/// Parse OCR lines from the PoE2 in-map top-right `Tab` map-mods panel.
/// Returns `None` if the lines do not look like a map overlay panel.
pub fn parse_map_overlay_lines(lines: &[String]) -> Option<MapOverlayReading> {
    let cleaned: Vec<String> = lines
        .iter()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }

    let mut out = MapOverlayReading {
        raw_lines: cleaned.clone(),
        ..Default::default()
    };
    let mut scaling_hits = 0usize;
    let mut has_breach = false;
    let mut additional_breaches = 0i32;
    let mut has_delirium = false;
    let mut azmeri_pct: Option<i32> = None;
    let mut has_azmeri = false;
    let mut extra_mechs: Vec<String> = Vec::new();
    let mut filtered_raw: Vec<String> = Vec::new();

    for (idx, line) in cleaned.iter().enumerate() {
        let low = line.to_ascii_lowercase();

        // Stop before the right-hand quest tracker ("MAP OBJECTIVES" / "MAP CONTENT", including
        // OCR variants like "MAP 0B ECTIVES") so quest descriptions are never parsed as map mods.
        if low.contains("map objectives")
            || low.contains("map content")
            || (low.starts_with("map ") && low.contains("ectives"))
        {
            break;
        }
        filtered_raw.push(line.clone());

        // Header: "Monster Level: 80" (line immediately preceding it is typically the map name)
        if low.contains("monster level") || low.contains("monsterstufe") {
            if let Some(lvl) = extract_first_number(line)
                && (1..=100).contains(&lvl)
            {
                out.area_level = Some(lvl as u32);
                scaling_hits += 1;
            }
            if out.map_name.is_none() && idx > 0 {
                let prev = cleaned[idx - 1].trim();
                let prev_low = prev.to_ascii_lowercase();
                if prev.len() >= 3
                    && prev.len() <= 48
                    && !prev_low.contains("league")
                    && !prev_low.contains("realm")
                    && !prev_low.contains("monsters remain")
                    && prev.chars().any(|c| c.is_alphabetic())
                {
                    out.map_name = Some(prev.to_string());
                }
            }
            continue;
        }

        // Loot & monster scaling lines
        if low.contains("rarity of items found") {
            if let Some(v) = extract_first_number(line) {
                if low.contains("more ") {
                    out.rarity_more_pct = Some(v);
                } else {
                    out.rarity_inc_pct = Some(v);
                }
                scaling_hits += 1;
            }
        } else if low.contains("quantity of items found") {
            if let Some(v) = extract_first_number(line) {
                out.quantity_inc_pct = Some(v);
                scaling_hits += 1;
            }
        } else if low.contains("pack size") {
            if let Some(v) = extract_first_number(line) {
                if low.contains("more ") {
                    out.pack_size_more_pct = Some(v);
                } else {
                    out.pack_size_inc_pct = Some(v);
                }
                scaling_hits += 1;
            }
        } else if low.contains("number of rare monsters") {
            if let Some(v) = extract_first_number(line) {
                out.rare_monsters_inc_pct = Some(v);
                scaling_hits += 1;
            }
        } else if low.contains("magic and rare monsters") {
            if let Some(v) = extract_first_number(line) {
                out.magic_rare_more_pct = Some(v);
                scaling_hits += 1;
            }
        } else if low.contains("monster rarity") {
            if let Some(v) = extract_first_number(line) {
                out.monster_rarity_inc_pct = Some(v);
                scaling_hits += 1;
            }
        } else if low.contains("chance of monster modifiers") {
            if let Some(v) = extract_first_number(line) {
                if low.contains("more ") {
                    out.rare_mods_more_pct = Some(v);
                } else {
                    out.rare_mods_inc_pct = Some(v);
                }
                scaling_hits += 1;
            }
        } else if low.contains("more effectiveness") {
            if let Some(v) = extract_first_number(line) {
                out.effectiveness_more_pct = Some(v);
                scaling_hits += 1;
            }
        } else if low.contains("waystones found")
            && let Some(v) = extract_first_number(line)
        {
            out.waystones_more_pct = Some(v);
            scaling_hits += 1;
        }

        // Mechanics detection (strictly area-mod phrasing)
        if low.contains("mirror of delirium") || low.contains("delirious") {
            has_delirium = true;
        }
        if low.contains("additional breach") {
            has_breach = true;
            if let Some(n) = extract_first_number(line) {
                additional_breaches += n.max(0);
            }
        } else if low.contains("contains breach") {
            has_breach = true;
        }
        if low.contains("azmeri spirit") {
            has_azmeri = true;
            if let Some(v) = extract_first_number(line) {
                azmeri_pct = Some(v);
            }
        }
        for (needle, label) in [
            ("ritual altar", "Ritual"),
            ("contains an expedition", "Expedition"),
            ("expedition encounter", "Expedition"),
            ("abyssal", "Abyss"),
            ("contains an abyss", "Abyss"),
            ("irradiated", "Irradiated"),
            ("map boss", "Boss"),
            ("powerful boss", "Boss"),
            ("strongbox", "Strongbox"),
            ("shrine", "Shrine"),
            ("rogue exile", "Rogue Exile"),
        ] {
            if low.contains(needle) && !extra_mechs.iter().any(|m| m == label) {
                extra_mechs.push(label.to_string());
            }
        }
    }

    out.raw_lines = filtered_raw;
    if has_delirium {
        out.mechanics.push("Delirium".to_string());
    }
    if has_breach {
        let total = 1 + additional_breaches;
        if total > 1 {
            out.mechanics.push(format!("Breach ({total})"));
        } else {
            out.mechanics.push("Breach".to_string());
        }
    }
    if has_azmeri {
        if let Some(pct) = azmeri_pct {
            out.mechanics.push(format!("Azmeri Spirits ({pct}%)"));
        } else {
            out.mechanics.push("Azmeri Spirits".to_string());
        }
    }
    out.mechanics.extend(extra_mechs);

    // Require Monster Level or at least one real map-scaling stat line so quest tracker text
    // can never falsely register as a map overlay.
    if out.area_level.is_some() || scaling_hits >= 1 {
        Some(out)
    } else {
        None
    }
}

// ----------------------------------------------------------------------------- BiomeCatalog

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AtlasBiomeBridges {
    /// Expedition SubTree `Cultivate the Sea`: Ocean & Island maps also count as this biome.
    pub cultivate_the_sea: Option<String>,
    /// `History of the Faridun`: Faridun Cities also count as Desert or Mountain.
    pub faridun_city: Option<String>,
    /// `History of the Ezomytes`: Ezomyte Cities also count as Grass or Swamp.
    pub ezomyte_city: Option<String>,
    /// `History of the Vaal`: Vaal Cities also count as Forest or Water.
    pub vaal_city: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BiomeMapEntry {
    name: String,
    #[serde(default)]
    area_id: Option<String>,
    #[serde(default)]
    biomes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct BiomeFile {
    #[serde(default)]
    maps: Vec<BiomeMapEntry>,
}

/// Lookup table mapping PoE2 1.0 Endgame maps (by `Client.txt` `area_id` or display name)
/// to their native Atlas Biomes (`data/waystones/biomes.json`).
#[derive(Debug, Clone, Default)]
pub struct BiomeCatalog {
    by_area_id: std::collections::HashMap<String, Vec<String>>,
    by_name: std::collections::HashMap<String, Vec<String>>,
}

fn norm_map_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

impl BiomeCatalog {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        let file: BiomeFile = serde_json::from_str(&raw)?;
        let mut by_area_id = std::collections::HashMap::with_capacity(file.maps.len());
        let mut by_name = std::collections::HashMap::with_capacity(file.maps.len());
        for m in file.maps {
            if m.biomes.is_empty() {
                continue;
            }
            if let Some(ref aid) = m.area_id {
                let k = norm_map_key(aid);
                if !k.is_empty() {
                    by_area_id.entry(k).or_insert_with(|| m.biomes.clone());
                }
            }
            let nk = norm_map_key(&m.name);
            if !nk.is_empty() {
                by_name.entry(nk).or_insert(m.biomes);
            }
        }
        Ok(Self {
            by_area_id,
            by_name,
        })
    }

    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// Resolve native + bridged biomes for a map given its `Client.txt` internal `area_id`,
    /// optional OCR display `map_name`, optional `MapOverlayReading` (for tablet overrides like
    /// `Mastered Domain`), and user-configured `AtlasBiomeBridges`.
    pub fn resolve(
        &self,
        area_id: &str,
        display_name: Option<&str>,
        overlay: Option<&MapOverlayReading>,
        bridges: &AtlasBiomeBridges,
    ) -> Vec<String> {
        let mut out = self
            .by_area_id
            .get(&norm_map_key(area_id))
            .or_else(|| display_name.and_then(|n| self.by_name.get(&norm_map_key(n))))
            .or_else(|| {
                area_id
                    .strip_prefix("Map")
                    .and_then(|s| self.by_name.get(&norm_map_key(s)))
            })
            .cloned()
            .unwrap_or_default();

        fn push_unique(out: &mut Vec<String>, b: &str) {
            let trimmed = b.trim();
            if !trimmed.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                out.push(trimmed.to_string());
            }
        }

        // Apply optional Atlas cross-biome bridge passives
        let has_tag = |list: &[String], needle: &str| {
            list.iter().any(|x| x.eq_ignore_ascii_case(needle))
        };
        if let Some(ref sea) = bridges.cultivate_the_sea
            && (has_tag(&out, "Ocean") || has_tag(&out, "Island"))
        {
            push_unique(&mut out, sea);
        }
        if let Some(ref faridun) = bridges.faridun_city
            && has_tag(&out, "Faridun City")
        {
            push_unique(&mut out, faridun);
        }
        if let Some(ref ezomyte) = bridges.ezomyte_city
            && has_tag(&out, "Ezomyte City")
        {
            push_unique(&mut out, ezomyte);
        }
        if let Some(ref vaal) = bridges.vaal_city
            && has_tag(&out, "Vaal City")
        {
            push_unique(&mut out, vaal);
        }

        // Tablet/overlay overrides like Mastered Domain ("Map also counts as a Water Map")
        if let Some(ov) = overlay {
            for line in &ov.raw_lines {
                let low = line.to_ascii_lowercase();
                if low.contains("counts as a ") && low.contains(" map") {
                    for biome in ["Water", "Grass", "Forest", "Swamp", "Desert", "Mountain"] {
                        if low.contains(&biome.to_ascii_lowercase()) {
                            push_unique(&mut out, biome);
                        }
                    }
                }
            }
        }

        out
    }
}

// ----------------------------------------------------------------------------- Fuzzy Keying & Levenshtein

pub fn mod_key(line: &str) -> String {
    let stripped = strip_alt_spans_and_tier(line);
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        match ch {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ä' | 'Ä' => out.push('a'),
            'ö' | 'Ö' => out.push('o'),
            'ü' | 'Ü' => out.push('u'),
            c if c.is_alphabetic() => {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
            }
            _ => {}
        }
    }
    out
}

fn strip_alt_spans_and_tier(line: &str) -> String {
    let mut s = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '('
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == ')')
        {
            let inner: String = chars[i + 1..i + 1 + end].iter().collect();
            if inner.contains('-') || inner.contains('–') || inner.contains("to") {
                i += end + 2;
                continue;
            }
        }
        s.push(chars[i]);
        i += 1;
    }
    // Strip trailing " T1".." T12"
    let trimmed = s.trim_end();
    if let Some(pos) = trimmed.rfind(' ') {
        let tail = &trimmed[pos + 1..];
        if (tail.starts_with('T') || tail.starts_with('t'))
            && tail.len() >= 2
            && tail.len() <= 3
            && tail[1..].chars().all(|c| c.is_ascii_digit())
        {
            return trimmed[..pos].to_string();
        }
    }
    trimmed.to_string()
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    if av.is_empty() {
        return bv.len();
    }
    if bv.is_empty() {
        return av.len();
    }
    let mut prev: Vec<usize> = (0..=bv.len()).collect();
    let mut curr = vec![0usize; bv.len() + 1];
    for (i, &ca) in av.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bv.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bv.len()]
}

/// Semi-global Levenshtein: best edit distance of `pattern` as a substring inside `text`.
pub fn substring_distance(pattern: &str, text: &str) -> usize {
    let pv: Vec<char> = pattern.chars().collect();
    let tv: Vec<char> = text.chars().collect();
    if pv.is_empty() {
        return 0;
    }
    let mut prev = vec![0usize; tv.len() + 1];
    let mut curr = vec![0usize; tv.len() + 1];
    for (i, &cp) in pv.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &ct) in tv.iter().enumerate() {
            let cost = usize::from(cp != ct);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev.into_iter().min().unwrap_or(pv.len())
}

pub fn extract_first_number(line: &str) -> Option<i32> {
    let cleaned = line
        .replace("0/0", "%")
        .replace("o/o", "%")
        .replace("O/O", "%")
        .replace("0/6", "%");
    let chars: Vec<char> = cleaned.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let sign_start = (chars[i] == '+' || chars[i] == '-')
            && i + 1 < chars.len()
            && chars[i + 1].is_ascii_digit();
        if sign_start || chars[i].is_ascii_digit() {
            let start = i;
            if sign_start {
                i += 1;
            }
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let prev_alpha = start > 0 && chars[start - 1].is_alphabetic();
            let next_alpha = i < chars.len() && chars[i].is_alphabetic();
            if !(prev_alpha && next_alpha) {
                let s: String = chars[start..i].iter().collect();
                if let Ok(v) = s.parse::<i32>() {
                    return Some(v);
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

// ----------------------------------------------------------------------------- WaystoneCatalog & Parser

struct IndexedLine {
    spec: ModLineSpec,
    key_en: String,
    key_de: Option<String>,
    tablet: Option<String>,
    is_prefix: bool,
}

pub struct WaystoneCatalog {
    lines: Vec<IndexedLine>,
}

impl WaystoneCatalog {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let file: WaystoneModFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let mut lines = Vec::new();
        for m in file.mods {
            for l in m.lines {
                let key_en = mod_key(&l.text);
                let key_de = l.de.as_deref().map(mod_key);
                lines.push(IndexedLine {
                    spec: l,
                    key_en,
                    key_de,
                    tablet: None,
                    is_prefix: m.kind.eq_ignore_ascii_case("prefix"),
                });
            }
        }
        Ok(Self { lines })
    }

    /// Return all English mod line templates in catalog order.
    pub fn mod_texts(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.spec.text.clone()).collect()
    }

    /// Return all `(stat, text)` pairs in catalog order.
    pub fn mod_entries(&self) -> Vec<(&str, &str)> {
        self.lines
            .iter()
            .map(|l| (l.spec.stat.as_str(), l.spec.text.as_str()))
            .collect()
    }

    /// Match a user query (exact `stat` id or case-insensitive substring of English/German text)
    /// to catalog line indices.
    pub fn find_mod_indices(&self, query: &str) -> Vec<usize> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        // Prefer exact stat match if present
        let exact: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.spec.stat.eq_ignore_ascii_case(&q))
            .map(|(i, _)| i)
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                l.spec.text.to_ascii_lowercase().contains(&q)
                    || l.spec.stat.to_ascii_lowercase().contains(&q)
                    || l.spec
                        .de
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn match_line(&self, ocr_line: &str) -> Option<ParsedMod> {
        let cleaned = strip_affix_prefix(ocr_line);
        let key = mod_key(cleaned);
        let idx = nearest_mod(&key, &self.lines, None)?;
        let spec = &self.lines[idx].spec;
        let has_val = spec.text.contains('#');
        let value = if has_val {
            let mut v = extract_first_number(cleaned)?;
            if spec.text.contains("-#") {
                v = v.abs();
            }
            if v == 0 || spec.max.is_some_and(|mx| v.abs() > mx * 2) {
                None
            } else {
                Some(v)
            }
        } else {
            None
        };
        Some(ParsedMod {
            stat: spec.stat.clone(),
            text: spec.text.clone(),
            trade_id: spec.trade.clone(),
            trade_negated: spec.trade_negated,
            value,
        })
    }

    pub fn parse_tooltip(&self, ocr_lines: &[String]) -> WaystoneReading {
        let mut reading = WaystoneReading::default();
        for (i, raw) in ocr_lines.iter().enumerate() {
            let key = mod_key(raw);
            // Stop at closing flavour text
            if key.starts_with("canbeusedinamapdevice")
                || key.starts_with("waystonescanonlybeusedonce")
                || key.starts_with("kannineinemkartenapparat")
                || key.starts_with("wegsteinekonnennureinmal")
            {
                break;
            }
            if key == "corrupted" || key == "verderbt" {
                reading.corrupted = true;
                continue;
            }
            if key.len() >= 9
                && (levenshtein(&key, "unidentified") <= 2
                    || levenshtein(&key, "nichtidentifiziert") <= 2)
            {
                reading.unidentified = true;
                continue;
            }

            if reading.tier.is_none() {
                if let Some(t) = parse_waystone_tier(raw) {
                    reading.tier = Some(t);
                    continue;
                }
                if i + 1 < ocr_lines.len()
                    && let Some(t) = parse_waystone_tier(&format!("{} {}", raw, ocr_lines[i + 1]))
                {
                    reading.tier = Some(t);
                    continue;
                }
            }

            // Summary lines
            if let Some(v) = match_summary(raw, &key, &["revivesavailable", "wiederbelebungenverfugbar"], 0, 9) {
                reading.revives = Some(v);
                continue;
            }
            if let Some(v) = match_summary(raw, &key, &["itemrarity", "gegenstandsseltenheit"], 1, 500) {
                reading.item_rarity = Some(v);
                continue;
            }
            if let Some(v) = match_summary(raw, &key, &["monsterpacksize", "monstergruppengrosse"], 1, 300) {
                reading.pack_size = Some(v);
                continue;
            }
            if let Some(v) = match_summary(raw, &key, &["raremonsters", "selteneremonster"], 1, 500) {
                reading.monster_rarity = Some(v);
                continue;
            }
            if let Some(v) = match_summary(raw, &key, &["magicmonsters", "magischemonster"], 1, 500) {
                reading.effectiveness = Some(v);
                continue;
            }
            if let Some(v) = match_summary(raw, &key, &["waystonedropchance", "wegsteindropchance"], 1, 999) {
                reading.drop_chance = Some(v);
                continue;
            }

            if let Some(m) = self.match_line(raw) {
                if let Some(last) = reading.mods.last_mut()
                    && last.stat == m.stat
                {
                    if last.value.is_none() {
                        last.value = m.value;
                    }
                    continue;
                }
                reading.mods.push(m);
            }
        }
        reading
    }

    pub fn build_trade_query(reading: &WaystoneReading, tolerance_pct: i32, in_person: bool) -> serde_json::Value {
        let mut map_filters = serde_json::Map::new();
        if let Some(t) = reading.tier {
            map_filters.insert("map_tier".into(), json!({ "min": t, "max": t }));
        }
        if let Some(r) = reading.revives {
            map_filters.insert("map_revives".into(), json!({ "min": r }));
        }
        if let Some(v) = reading.item_rarity {
            map_filters.insert("map_iir".into(), json!({ "min": lower_with_tolerance(v, tolerance_pct) }));
        }
        if let Some(v) = reading.pack_size {
            map_filters.insert("map_packsize".into(), json!({ "min": lower_with_tolerance(v, tolerance_pct) }));
        }
        if let Some(v) = reading.monster_rarity {
            map_filters.insert("map_rare_monsters".into(), json!({ "min": lower_with_tolerance(v, tolerance_pct) }));
        }
        if let Some(v) = reading.effectiveness {
            map_filters.insert("map_magic_monsters".into(), json!({ "min": lower_with_tolerance(v, tolerance_pct) }));
        }
        if let Some(v) = reading.drop_chance {
            map_filters.insert("map_bonus".into(), json!({ "min": lower_with_tolerance(v, tolerance_pct) }));
        }

        let mut filters = serde_json::Map::new();
        filters.insert(
            "type_filters".into(),
            json!({ "filters": { "category": { "option": "map.waystone" } } }),
        );
        if !map_filters.is_empty() {
            filters.insert("map_filters".into(), json!({ "filters": map_filters }));
        }
        filters.insert(
            "misc_filters".into(),
            json!({ "filters": { "corrupted": { "option": if reading.corrupted { "true" } else { "false" } } } }),
        );

        let and_filters: Vec<serde_json::Value> = reading
            .mods
            .iter()
            .filter_map(|m| {
                let id = m.trade_id.as_ref()?;
                let mut obj = serde_json::Map::new();
                obj.insert("id".into(), json!(id));
                if let Some(v) = m.value {
                    let lo = lower_with_tolerance(v, tolerance_pct);
                    if m.trade_negated {
                        obj.insert("value".into(), json!({ "max": -lo }));
                    } else {
                        obj.insert("value".into(), json!({ "min": lo }));
                    }
                }
                Some(serde_json::Value::Object(obj))
            })
            .collect();

        let status = if in_person { "available" } else { "securable" };
        let mut query = json!({
            "status": { "option": status },
            "filters": filters,
        });
        if !and_filters.is_empty() {
            query["stats"] = json!([{ "type": "and", "filters": and_filters }]);
        }
        json!({ "query": query, "sort": { "price": "asc" } })
    }
}

// ----------------------------------------------------------------------------- TabletCatalog & Parser

pub struct TabletCatalog {
    pub kinds: Vec<TabletKindSpec>,
    lines: Vec<IndexedLine>,
}

impl TabletCatalog {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let file: TabletModFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let mut lines = Vec::new();
        for m in file.mods {
            let is_prefix = m.kind.eq_ignore_ascii_case("prefix");
            for l in m.lines {
                let key_en = mod_key(&l.text);
                let key_de = l.de.as_deref().map(mod_key);
                lines.push(IndexedLine {
                    spec: l,
                    key_en,
                    key_de,
                    tablet: m.tablet.clone(),
                    is_prefix,
                });
            }
        }
        Ok(Self {
            kinds: file.kinds,
            lines,
        })
    }

    /// Return all English mod line templates in catalog order.
    pub fn mod_texts(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.spec.text.clone()).collect()
    }

    /// Return all `(stat, text)` pairs in catalog order.
    pub fn mod_entries(&self) -> Vec<(&str, &str)> {
        self.lines
            .iter()
            .map(|l| (l.spec.stat.as_str(), l.spec.text.as_str()))
            .collect()
    }

    /// Return all mods rollable on `kind_name` (generic + mechanic-specific), derived strictly
    /// from `data/tablets/mods.json`.
    pub fn mods_for_kind(&self, kind_name: &str) -> Vec<TabletModInfo> {
        self.lines
            .iter()
            .filter(|l| {
                l.tablet.is_none()
                    || l.tablet
                        .as_deref()
                        .is_some_and(|t| t.eq_ignore_ascii_case(kind_name))
            })
            .map(|l| TabletModInfo {
                stat: l.spec.stat.clone(),
                text: l.spec.text.clone(),
                is_prefix: l.is_prefix,
                tablet: l.tablet.clone(),
                min: l.spec.min,
                max: l.spec.max,
            })
            .collect()
    }

    /// Return all tooltip header & implicit lines across all tablet kinds for 0-false-positive
    /// regex verification (prevents matching `"Mirror"`, `"Ritual Altar"`, `"Vaal Beacon"`, etc.).
    pub fn all_safe_header_lines(&self) -> Vec<String> {
        let mut out: Vec<String> = TABLET_TOOLTIP_SAFE_LINES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        out.push("Rarity: Rare".to_string());
        out.push("10 uses remaining".to_string());
        for k in &self.kinds {
            out.push(k.name.clone());
            out.push(k.name.replace(" Tablet", " Precursor Tablet"));
            for imp in &k.implicit {
                out.push(imp.replace('#', "10"));
            }
        }
        out
    }

    /// Match a user query (exact `stat` id or case-insensitive substring of text) to catalog indices.
    pub fn find_mod_indices(&self, query: &str) -> Vec<usize> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let exact: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.spec.stat.eq_ignore_ascii_case(&q))
            .map(|(i, _)| i)
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                l.spec.text.to_ascii_lowercase().contains(&q)
                    || l.spec.stat.to_ascii_lowercase().contains(&q)
                    || l.spec
                        .de
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn parse_tooltip(&self, ocr_lines: &[String]) -> TabletReading {
        let mut reading = TabletReading::default();
        for raw in ocr_lines {
            if reading.kind.is_none() {
                let low = raw.to_ascii_lowercase();
                for k in &self.kinds {
                    let stem = k.name.split_whitespace().next().unwrap_or(&k.name).to_ascii_lowercase();
                    let en_match = low.contains(&k.name.to_ascii_lowercase())
                        || (low.contains("tablet") && low.contains(&stem));
                    let de_match = k
                        .de
                        .as_deref()
                        .is_some_and(|d| low.contains(&d.to_ascii_lowercase()));
                    if en_match || de_match {
                        reading.kind = Some(k.name.clone());
                        break;
                    }
                }
            }
            let key = mod_key(raw);
            if reading.uses_remaining.is_none()
                && (levenshtein(&key, "usesremaining") <= 2
                    || levenshtein(&key, "nutzungenubrig") <= 2)
                && let Some(v) = extract_first_number(raw)
                && (1..=10).contains(&v)
            {
                reading.uses_remaining = Some(v);
                continue;
            }
            let cleaned = strip_affix_prefix(raw);
            let mkey = mod_key(cleaned);
            if let Some(idx) = nearest_mod(&mkey, &self.lines, reading.kind.as_deref()) {
                let spec = &self.lines[idx].spec;
                let value = if spec.text.contains('#') {
                    extract_first_number(cleaned).filter(|&v| v != 0)
                } else {
                    None
                };
                if !reading.mods.iter().any(|m| m.stat == spec.stat) {
                    reading.mods.push(ParsedMod {
                        stat: spec.stat.clone(),
                        text: spec.text.clone(),
                        trade_id: spec.trade.clone(),
                        trade_negated: spec.trade_negated,
                        value,
                    });
                }
            }
        }
        reading
    }

    pub fn build_trade_query(reading: &TabletReading, tolerance_pct: i32, in_person: bool) -> serde_json::Value {
        let status = if in_person { "available" } else { "securable" };
        let mut and_filters = Vec::new();
        if let Some(u) = reading.uses_remaining {
            and_filters.push(json!({
                "id": "pseudo.pseudo_number_of_uses_remaining",
                "value": { "min": u }
            }));
        }
        for m in &reading.mods {
            if let Some(id) = &m.trade_id {
                let mut obj = serde_json::Map::new();
                obj.insert("id".into(), json!(id));
                if let Some(v) = m.value {
                    let lo = lower_with_tolerance(v, tolerance_pct);
                    if m.trade_negated {
                        obj.insert("value".into(), json!({ "max": -lo }));
                    } else {
                        obj.insert("value".into(), json!({ "min": lo }));
                    }
                }
                and_filters.push(serde_json::Value::Object(obj));
            }
        }
        let mut query = json!({
            "status": { "option": status },
            "filters": {
                "type_filters": {
                    "filters": {
                        "category": { "option": "map.tablet" },
                        "rarity": { "option": "nonunique" }
                    }
                }
            }
        });
        if let Some(kind) = &reading.kind {
            query["type"] = json!(kind);
        }
        if !and_filters.is_empty() {
            query["stats"] = json!([{ "type": "and", "filters": and_filters }]);
        }
        json!({ "query": query, "sort": { "price": "asc" } })
    }
}

fn strip_affix_prefix(raw: &str) -> &str {
    let t = raw.trim_start();
    for p in ["IMPLICIT", "IMPLIZIT", "PREFIX", "SUFFIX", "PRÄFIX", "PRAFIX"] {
        if let Some((head, rest)) = t.split_at_checked(p.len())
            && !rest.is_empty()
            && head.eq_ignore_ascii_case(p)
        {
            return rest.trim_start();
        }
    }
    t
}

fn parse_waystone_tier(line: &str) -> Option<i32> {
    let up = line.to_ascii_uppercase();
    for marker in ["WAYSTONE TIER", "WAYSTONE", "WEGSTEIN LEVEL", "WEGSTEIN"] {
        if let Some(pos) = up.find(marker) {
            let tail = &line[pos + marker.len()..];
            if let Some(v) = extract_first_number(tail)
                && (1..=16).contains(&v)
            {
                return Some(v);
            }
        }
    }
    None
}

fn match_summary(raw: &str, key: &str, targets: &[&str], min: i32, max: i32) -> Option<i32> {
    for t in targets {
        if substring_distance(t, key) <= 2 {
            let fixed = raw.replace(['O', 'o'], "0");
            if let Some(v) = extract_first_number(&fixed)
                && (min..=max).contains(&v)
            {
                return Some(v);
            }
        }
    }
    None
}

fn nearest_mod(key: &str, lines: &[IndexedLine], tablet_filter: Option<&str>) -> Option<usize> {
    if key.len() < 6 {
        return None;
    }
    let tol = |len: usize| (len / 6).max(2);

    // Pass 1: full Levenshtein
    let mut best_idx = None;
    let mut best_dist = usize::MAX;
    let mut second_dist = usize::MAX;
    let mut best_len = 0usize;

    for (i, item) in lines.iter().enumerate() {
        if let (Some(tf), Some(it)) = (tablet_filter, item.tablet.as_deref())
            && !tf.eq_ignore_ascii_case(it)
            && !tf.to_ascii_lowercase().contains(&it.to_ascii_lowercase())
        {
            continue;
        }
        for cand in std::iter::once(item.key_en.as_str()).chain(item.key_de.as_deref()) {
            let t = tol(cand.len());
            if cand.len().abs_diff(key.len()) > t {
                continue;
            }
            let d = levenshtein(cand, key);
            if d < best_dist {
                second_dist = best_dist;
                best_dist = d;
                best_idx = Some(i);
                best_len = cand.len();
            } else if d < second_dist {
                second_dist = d;
            }
        }
    }
    if let Some(i) = best_idx
        && best_dist <= tol(best_len)
        && best_dist < second_dist
    {
        return Some(i);
    }

    // Pass 2: semi-global substring distance
    if key.len() < 12 {
        return None;
    }
    let mut s_best_idx = None;
    let mut s_best = usize::MAX;
    let mut s_second = usize::MAX;
    for (i, item) in lines.iter().enumerate() {
        for cand in std::iter::once(item.key_en.as_str()).chain(item.key_de.as_deref()) {
            if cand.len() < 12 {
                continue;
            }
            let d = substring_distance(cand, key);
            if d < s_best {
                s_second = s_best;
                s_best = d;
                s_best_idx = Some(i);
            } else if d < s_second {
                s_second = d;
            }
        }
    }
    if let Some(i) = s_best_idx
        && s_best <= tol(key.len())
        && s_best < s_second
    {
        Some(i)
    } else {
        None
    }
}

// ----------------------------------------------------------------------------- Stash Search Regex Compiler

/// Canonical PoE2 Waystone tooltip header/footer lines that exclusion tokens MUST NEVER match.
pub const WAYSTONE_TOOLTIP_SAFE_LINES: &[&str] = &[
    "Item Class: Waystones",
    "Rarity: Normal",
    "Rarity: Magic",
    "Rarity: Rare",
    "Waystone (Tier 15)",
    "Waystone Tier: 15",
    "Revives Available: 2",
    "Item Rarity: +85%",
    "Monster Pack Size: +35%",
    "Rare Monsters: +40%",
    "Magic Monsters: +30%",
    "Waystone Drop Chance: +120%",
    "Item Level: 82",
    "Corrupted",
    "Unidentified",
    "Can be used in a Map Device, allowing you to enter a Map. Waystones can only be used once.",
];

/// Canonical PoE2 Precursor Tablet tooltip header/footer lines that exclusion tokens MUST NEVER match.
pub const TABLET_TOOLTIP_SAFE_LINES: &[&str] = &[
    "Item Class: Tablet",
    "Rarity: Magic",
    "Rarity: Normal",
    "Breach Precursor Tablet",
    "Delirium Precursor Tablet",
    "Expedition Precursor Tablet",
    "Irradiated Precursor Tablet",
    "Overseer Precursor Tablet",
    "Ritual Precursor Tablet",
    "Uses Remaining: 10",
    "Item Level: 82",
    "Can be used in a personal Map Device to add modifiers to a Map.",
];

/// Request parameters for compiling a PoE2 stash-search Waystone/Tablet regex.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WaystoneRegexRequest {
    #[serde(default)]
    pub avoid: Vec<String>,
    #[serde(default)]
    pub want: Vec<String>,
    #[serde(default)]
    pub min_tier: Option<u32>,
    #[serde(default)]
    pub min_rarity: Option<u32>,
    #[serde(default)]
    pub min_pack_size: Option<u32>,
    #[serde(default)]
    pub min_revives: Option<u32>,
    #[serde(default)]
    pub round10: bool,
    /// Character budget (`50` for PoE2's standard stash box, `250` for extended search).
    pub max_len: usize,
}

/// Result of compiling a 0-false-positive PoE2 stash-search regex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledRegex {
    /// Budget-fitted PoE2 stash search string (`regex.len() <= max_len` when non-empty).
    pub regex: String,
    /// Complete compiled search string before any budget truncation.
    pub full_regex: String,
    pub length: usize,
    pub full_length: usize,
    pub max_len: usize,
    pub within_budget: bool,
    pub avoid_tokens: Vec<String>,
    pub want_tokens: Vec<String>,
    pub matched_avoid: Vec<String>,
    pub matched_want: Vec<String>,
    pub dropped_avoid: Vec<String>,
    pub false_positives: Vec<String>,
    pub unmatched_queries: Vec<String>,
}

/// Maximum PoE2 Waystone tier (`Tier 1..=16`).
pub const MAX_POE2_WAYSTONE_TIER: u32 = 16;

/// Generate a compact, exact PoE2 stash-search regex matching Waystone tiers in `min_tier..=16`
/// without wasting characters matching impossible tiers `17..999+`.
pub fn generate_poe2_waystone_tier_regex(min_tier: u32) -> String {
    match min_tier {
        0 | 1 => r"([1-9]|1[0-6])".to_string(),
        2..=7 => format!("([{min_tier}-9]|1[0-6])"),
        8 => r"([89]|1[0-6])".to_string(),
        9 => r"(9|1[0-6])".to_string(),
        10..=14 => format!("1[{}-6]", min_tier - 10),
        15 => "1[56]".to_string(),
        16 => "16".to_string(),
        other => format!("{other}"),
    }
}

/// Generate a compact PoE2 stash-search regex matching decimal integers `>= min_val`.
///
/// When `round10` is `true` and `min_val >= 10`, rounds down to the nearest multiple of 10
/// (e.g. `85 -> 80`) to save characters without ever missing an item meeting `min_val`.
pub fn generate_poe2_number_regex(min_val: u32, round10: bool) -> String {
    let eff = if round10 && min_val >= 10 {
        (min_val / 10) * 10
    } else {
        min_val
    };
    if eff == 0 {
        return r"\d+".to_string();
    }
    if eff < 10 {
        return match eff {
            1 => r"[1-9]\d*".to_string(),
            8 => r"[89]|\d\d+".to_string(),
            9 => r"9|\d\d+".to_string(),
            d => format!("[{d}-9]|\\d\\d+"),
        };
    }
    if eff < 100 {
        let t = eff / 10;
        let u = eff % 10;
        let mut parts: Vec<String> = Vec::new();
        if u == 0 {
            if t == 1 {
                return r"\d\d+".to_string();
            } else if t == 8 {
                parts.push(r"[89]\d".to_string());
            } else if t == 9 {
                parts.push(r"9\d".to_string());
            } else {
                parts.push(format!("[{t}-9]\\d"));
            }
        } else {
            if u == 9 {
                parts.push(format!("{t}9"));
            } else if u == 8 {
                parts.push(format!("{t}[89]"));
            } else {
                parts.push(format!("{t}[{u}-9]"));
            }
            if t == 8 {
                parts.push(r"9\d".to_string());
            } else if t == 7 {
                parts.push(r"[89]\d".to_string());
            } else if t < 7 {
                parts.push(format!("[{}-9]\\d", t + 1));
            }
        }
        parts.push(r"\d\d\d+".to_string());
        return parts.join("|");
    }
    if eff < 1000 {
        let h = eff / 100;
        let rem = eff % 100;
        let t = rem / 10;
        let u = rem % 10;
        let mut parts: Vec<String> = Vec::new();
        if rem == 0 {
            if h == 1 {
                return r"\d\d\d+".to_string();
            } else if h == 8 {
                parts.push(r"[89]\d\d".to_string());
            } else if h == 9 {
                parts.push(r"9\d\d".to_string());
            } else {
                parts.push(format!("[{h}-9]\\d\\d"));
            }
        } else if u == 0 {
            if t == 9 {
                parts.push(format!("{h}9\\d"));
            } else if t == 8 {
                parts.push(format!("{h}[89]\\d"));
            } else {
                parts.push(format!("{h}[{t}-9]\\d"));
            }
            if h == 8 {
                parts.push(r"9\d\d".to_string());
            } else if h == 7 {
                parts.push(r"[89]\d\d".to_string());
            } else if h < 7 {
                parts.push(format!("[{}-9]\\d\\d", h + 1));
            }
        } else {
            if u == 9 {
                parts.push(format!("{h}{t}9"));
            } else if u == 8 {
                parts.push(format!("{h}{t}[89]"));
            } else {
                parts.push(format!("{h}{t}[{u}-9]"));
            }
            if t == 8 {
                parts.push(format!("{h}9\\d"));
            } else if t == 7 {
                parts.push(format!("{h}[89]\\d"));
            } else if t < 7 {
                parts.push(format!("{h}[{}-9]\\d", t + 1));
            }
            if h == 8 {
                parts.push(r"9\d\d".to_string());
            } else if h == 7 {
                parts.push(r"[89]\d\d".to_string());
            } else if h < 7 {
                parts.push(format!("[{}-9]\\d\\d", h + 1));
            }
        }
        parts.push(r"\d\d\d\d+".to_string());
        return parts.join("|");
    }
    format!("{eff}")
}

// --- Pure-Rust Thompson NFA matcher for PoE2 stash regex verification (zero external deps) ---

#[derive(Debug, Clone)]
enum CharMatcher {
    Any,
    Literal(u8),
    Digit,
    Space,
    Word,
    Class { negated: bool, ranges: Vec<(u8, u8)> },
}

impl CharMatcher {
    fn matches(&self, b: u8) -> bool {
        let lc = b.to_ascii_lowercase();
        match self {
            Self::Any => true,
            Self::Literal(lit) => lc == lit.to_ascii_lowercase(),
            Self::Digit => b.is_ascii_digit(),
            Self::Space => b.is_ascii_whitespace(),
            Self::Word => b.is_ascii_alphanumeric() || b == b'_',
            Self::Class { negated, ranges } => {
                let hit = ranges
                    .iter()
                    .any(|&(lo, hi)| lc >= lo.to_ascii_lowercase() && lc <= hi.to_ascii_lowercase());
                if *negated { !hit } else { hit }
            }
        }
    }
}

#[derive(Debug, Clone)]
enum NfaState {
    Match,
    Split(usize, usize),
    Step(CharMatcher, usize),
    AnchorStart(usize),
    AnchorEnd(usize),
}

struct NfaBuilder {
    states: Vec<NfaState>,
}

impl NfaBuilder {
    fn new() -> Self {
        Self { states: Vec::new() }
    }

    fn push(&mut self, st: NfaState) -> usize {
        let id = self.states.len();
        self.states.push(st);
        id
    }

    fn parse_pattern(pattern: &str) -> Option<(Vec<NfaState>, usize)> {
        let mut b = Self::new();
        let bytes = pattern.as_bytes();
        let mut pos = 0usize;
        let (start, end) = b.parse_alt(bytes, &mut pos)?;
        if pos != bytes.len() {
            return None;
        }
        let m = b.push(NfaState::Match);
        b.patch(end, m);
        Some((b.states, start))
    }

    fn patch(&mut self, idx: usize, target: usize) {
        match &mut self.states[idx] {
            NfaState::Step(_, next)
            | NfaState::AnchorStart(next)
            | NfaState::AnchorEnd(next) => *next = target,
            NfaState::Split(a, b) => {
                if *a == usize::MAX {
                    *a = target;
                }
                if *b == usize::MAX {
                    *b = target;
                }
            }
            NfaState::Match => {}
        }
    }

    fn parse_alt(&mut self, bytes: &[u8], pos: &mut usize) -> Option<(usize, usize)> {
        let mut branches = Vec::new();
        branches.push(self.parse_concat(bytes, pos)?);
        while *pos < bytes.len() && bytes[*pos] == b'|' {
            *pos += 1;
            branches.push(self.parse_concat(bytes, pos)?);
        }
        if branches.len() == 1 {
            return Some(branches[0]);
        }
        let join = self.push(NfaState::Split(usize::MAX, usize::MAX));
        let &(last_start, last_end) = branches.last()?;
        let mut cur_start = last_start;
        self.patch(last_end, join);
        for &(s, e) in branches[..branches.len() - 1].iter().rev() {
            self.patch(e, join);
            cur_start = self.push(NfaState::Split(s, cur_start));
        }
        Some((cur_start, join))
    }

    fn parse_concat(&mut self, bytes: &[u8], pos: &mut usize) -> Option<(usize, usize)> {
        let mut items: Vec<(usize, usize)> = Vec::new();
        while *pos < bytes.len() && bytes[*pos] != b'|' && bytes[*pos] != b')' {
            items.push(self.parse_quantified(bytes, pos)?);
        }
        if items.is_empty() {
            let eps = self.push(NfaState::Split(usize::MAX, usize::MAX));
            return Some((eps, eps));
        }
        for i in 0..items.len() - 1 {
            self.patch(items[i].1, items[i + 1].0);
        }
        let &(first_start, _) = items.first()?;
        let &(_, last_end) = items.last()?;
        Some((first_start, last_end))
    }

    fn parse_quantified(&mut self, bytes: &[u8], pos: &mut usize) -> Option<(usize, usize)> {
        let (s, e) = self.parse_atom(bytes, pos)?;
        if *pos < bytes.len() {
            match bytes[*pos] {
                b'*' => {
                    *pos += 1;
                    let out = self.push(NfaState::Split(usize::MAX, usize::MAX));
                    let loop_split = self.push(NfaState::Split(s, out));
                    self.patch(e, loop_split);
                    return Some((loop_split, out));
                }
                b'+' => {
                    *pos += 1;
                    let out = self.push(NfaState::Split(usize::MAX, usize::MAX));
                    let loop_split = self.push(NfaState::Split(s, out));
                    self.patch(e, loop_split);
                    return Some((s, out));
                }
                b'?' => {
                    *pos += 1;
                    let out = self.push(NfaState::Split(usize::MAX, usize::MAX));
                    let opt = self.push(NfaState::Split(s, out));
                    self.patch(e, out);
                    return Some((opt, out));
                }
                _ => {}
            }
        }
        Some((s, e))
    }

    fn parse_atom(&mut self, bytes: &[u8], pos: &mut usize) -> Option<(usize, usize)> {
        let b = *bytes.get(*pos)?;
        match b {
            b'^' => {
                *pos += 1;
                let id = self.push(NfaState::AnchorStart(usize::MAX));
                Some((id, id))
            }
            b'$' => {
                *pos += 1;
                let id = self.push(NfaState::AnchorEnd(usize::MAX));
                Some((id, id))
            }
            b'.' => {
                *pos += 1;
                let id = self.push(NfaState::Step(CharMatcher::Any, usize::MAX));
                Some((id, id))
            }
            b'(' => {
                *pos += 1;
                if *pos + 1 < bytes.len() && bytes[*pos] == b'?' && bytes[*pos + 1] == b':' {
                    *pos += 2;
                }
                let inner = self.parse_alt(bytes, pos)?;
                if bytes.get(*pos) != Some(&b')') {
                    return None;
                }
                *pos += 1;
                Some(inner)
            }
            b'[' => {
                *pos += 1;
                let negated = if bytes.get(*pos) == Some(&b'^') {
                    *pos += 1;
                    true
                } else {
                    false
                };
                let mut ranges = Vec::new();
                while *pos < bytes.len() && bytes[*pos] != b']' {
                    let ch = if bytes[*pos] == b'\\' && *pos + 1 < bytes.len() {
                        *pos += 1;
                        let esc = bytes[*pos];
                        *pos += 1;
                        esc
                    } else {
                        let c = bytes[*pos];
                        *pos += 1;
                        c
                    };
                    if *pos + 1 < bytes.len() && bytes[*pos] == b'-' && bytes[*pos + 1] != b']' {
                        *pos += 1;
                        let hi = bytes[*pos];
                        *pos += 1;
                        ranges.push((ch, hi));
                    } else {
                        ranges.push((ch, ch));
                    }
                }
                if bytes.get(*pos) != Some(&b']') {
                    return None;
                }
                *pos += 1;
                let id = self.push(NfaState::Step(
                    CharMatcher::Class { negated, ranges },
                    usize::MAX,
                ));
                Some((id, id))
            }
            b'\\' => {
                *pos += 1;
                let esc = *bytes.get(*pos)?;
                *pos += 1;
                let m = match esc {
                    b'd' => CharMatcher::Digit,
                    b's' => CharMatcher::Space,
                    b'w' => CharMatcher::Word,
                    other => CharMatcher::Literal(other),
                };
                let id = self.push(NfaState::Step(m, usize::MAX));
                Some((id, id))
            }
            other => {
                *pos += 1;
                let id = self.push(NfaState::Step(CharMatcher::Literal(other), usize::MAX));
                Some((id, id))
            }
        }
    }
}

/// Evaluate a PoE2 stash-search regex pattern (case-insensitive substring match) against `text`
/// using a linear-time Thompson NFA (zero catastrophic backtracking, zero external deps).
pub fn poe2_regex_matches_ascii(pattern: &str, text: &str) -> bool {
    let Some((states, start)) = NfaBuilder::parse_pattern(pattern) else {
        return text
            .to_ascii_lowercase()
            .contains(&pattern.to_ascii_lowercase());
    };
    let hay = text.as_bytes();
    let n = states.len();

    let add_eps = |init: usize, pos: usize, dst: &mut Vec<usize>, seen: &mut [bool]| {
        let mut stack = vec![init];
        while let Some(s) = stack.pop() {
            if s >= n || seen[s] {
                continue;
            }
            seen[s] = true;
            match &states[s] {
                NfaState::Split(a, b) => {
                    if *b != usize::MAX {
                        stack.push(*b);
                    }
                    if *a != usize::MAX {
                        stack.push(*a);
                    }
                }
                NfaState::AnchorStart(next) => {
                    if pos == 0 && *next != usize::MAX {
                        stack.push(*next);
                    }
                }
                NfaState::AnchorEnd(next) => {
                    if pos == hay.len() && *next != usize::MAX {
                        stack.push(*next);
                    }
                }
                _ => dst.push(s),
            }
        }
    };

    for start_pos in 0..=hay.len() {
        let mut cur = Vec::new();
        let mut seen = vec![false; n];
        add_eps(start, start_pos, &mut cur, &mut seen);
        if cur.iter().any(|&s| matches!(states[s], NfaState::Match)) {
            return true;
        }
        for (offset, &byte) in hay[start_pos..].iter().enumerate() {
            let mut next = Vec::new();
            let mut next_seen = vec![false; n];
            let next_pos = start_pos + offset + 1;
            for &s in &cur {
                if let NfaState::Step(ref cm, target) = states[s]
                    && cm.matches(byte)
                    && target != usize::MAX
                {
                    add_eps(target, next_pos, &mut next, &mut next_seen);
                }
            }
            if next.iter().any(|&s| matches!(states[s], NfaState::Match)) {
                return true;
            }
            if next.is_empty() {
                break;
            }
            cur = next;
        }
    }
    false
}

fn escape_poe2_regex_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '"'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn expand_mod_samples(mod_text: &str) -> Vec<String> {
    if !mod_text.contains('#') {
        return vec![mod_text.to_string()];
    }
    ["1", "15", "85", "150"]
        .iter()
        .map(|num| mod_text.replace('#', num))
        .collect()
}

fn extract_candidate_tokens(mod_text: &str) -> Vec<String> {
    let low = mod_text.to_ascii_lowercase();
    let mut cands: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for segment in low.split('#') {
        let seg = segment.trim();
        let chars: Vec<char> = seg.chars().collect();
        if chars.len() < 3 {
            continue;
        }
        let max_w = chars.len().min(20);
        for len in 3..=max_w {
            for start in 0..=chars.len() - len {
                let slice: String = chars[start..start + len].iter().collect();
                let trimmed = slice.trim();
                if trimmed.len() < 3 {
                    continue;
                }
                // Keep tokens clean (alphanumeric / spaces / apostrophe / hyphen) so they need zero escapes
                if !trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '\'' | '-'))
                {
                    continue;
                }
                if !trimmed.chars().any(|c| c.is_ascii_alphabetic()) {
                    continue;
                }
                if seen.insert(trimmed.to_string()) {
                    cands.push(trimmed.to_string());
                }
            }
        }
    }
    cands
}

fn anchored_mod_fallback(mod_text: &str) -> String {
    let low = mod_text.trim().to_ascii_lowercase();
    let mut out = String::from("^");
    for part in low.split('#') {
        if out.len() > 1 {
            out.push_str(r"\d+");
        }
        out.push_str(&escape_poe2_regex_literal(part));
    }
    out.push('$');
    out
}

/// Pure-Rust minimal-unique-token greedy set-cover exclusion compiler.
///
/// Selects the shortest set of PoE2 stash-search tokens covering every mod in `avoid_indices`
/// with **0 false positives** against all other entries in `catalog_texts` AND `extra_safe_lines`.
pub fn compile_mod_regex(
    catalog_texts: &[String],
    avoid_indices: &[usize],
    extra_safe_lines: &[String],
    max_len: usize,
) -> CompiledRegex {
    let budget = (max_len > 0).then_some(max_len);
    compile_mod_regex_with_budget(catalog_texts, avoid_indices, extra_safe_lines, budget)
}

fn compile_mod_regex_with_budget(
    catalog_texts: &[String],
    avoid_indices: &[usize],
    extra_safe_lines: &[String],
    budget: Option<usize>,
) -> CompiledRegex {
    let mut unique_avoid: Vec<usize> = avoid_indices
        .iter()
        .copied()
        .filter(|&i| i < catalog_texts.len())
        .collect();
    unique_avoid.sort_unstable();
    unique_avoid.dedup();

    let avoid_set: std::collections::HashSet<usize> = unique_avoid.iter().copied().collect();
    let mut safe_samples: Vec<String> = Vec::new();
    for (idx, text) in catalog_texts.iter().enumerate() {
        if !avoid_set.contains(&idx) {
            safe_samples.extend(expand_mod_samples(text));
        }
    }
    safe_samples.extend(extra_safe_lines.iter().cloned());

    let avoid_samples: Vec<Vec<String>> = unique_avoid
        .iter()
        .map(|&i| expand_mod_samples(&catalog_texts[i]))
        .collect();

    // Collect deduplicated candidate tokens across all avoided mods
    let mut cand_set: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut candidates: Vec<String> = Vec::new();
    for &idx in &unique_avoid {
        for tok in extract_candidate_tokens(&catalog_texts[idx]) {
            if cand_set.insert(tok.clone()) {
                candidates.push(tok);
            }
        }
    }

    // Filter strictly to 0-false-positive tokens and compute their exact avoid coverage bitset
    let safe_lower: Vec<String> = safe_samples
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let avoid_lower: Vec<Vec<String>> = avoid_samples
        .iter()
        .map(|v| v.iter().map(|s| s.to_ascii_lowercase()).collect())
        .collect();

    let mut valid_cands: Vec<(String, Vec<usize>)> = Vec::new();
    for tok in candidates {
        if safe_lower.iter().any(|s| s.contains(&tok)) {
            continue;
        }
        let covered: Vec<usize> = avoid_lower
            .iter()
            .enumerate()
            .filter(|(_, samples)| samples.iter().all(|s| s.contains(&tok)))
            .map(|(local_idx, _)| local_idx)
            .collect();
        if !covered.is_empty() {
            valid_cands.push((tok, covered));
        }
    }

    // Greedy set-cover: pick token maximizing newly_covered / (len + 1)
    let mut uncovered: std::collections::HashSet<usize> = (0..unique_avoid.len()).collect();
    let mut chosen_tokens: Vec<(String, Vec<usize>)> = Vec::new();

    while !uncovered.is_empty() {
        let mut best: Option<(usize, f64, usize)> = None;
        for (ci, (tok, cov)) in valid_cands.iter().enumerate() {
            let newly = cov.iter().filter(|id| uncovered.contains(id)).count();
            if newly == 0 {
                continue;
            }
            let score = (newly as f64) / ((tok.len() + 1) as f64);
            let better = match best {
                None => true,
                Some((best_ci, best_score, best_newly)) => {
                    score > best_score + 1e-9
                        || ((score - best_score).abs() <= 1e-9
                            && (newly > best_newly
                                || (newly == best_newly && tok < &valid_cands[best_ci].0)))
                }
            };
            if better {
                best = Some((ci, score, newly));
            }
        }

        if let Some((best_ci, _, _)) = best {
            let (tok, cov) = valid_cands[best_ci].clone();
            let newly_cov: Vec<usize> = cov
                .into_iter()
                .filter(|id| uncovered.remove(id))
                .collect();
            chosen_tokens.push((tok, newly_cov));
        } else {
            // Fallback for any mod whose literal text is a strict substring of a safe mod:
            // synthesize an exact anchored regex `^...$` and verify 0 false positives.
            let mut rem: Vec<usize> = uncovered.iter().copied().collect();
            rem.sort_unstable();
            for local_idx in rem {
                let fb = anchored_mod_fallback(&catalog_texts[unique_avoid[local_idx]]);
                uncovered.remove(&local_idx);
                chosen_tokens.push((fb, vec![local_idx]));
            }
        }
    }

    let format_neg = |toks: &[String]| -> String {
        if toks.is_empty() {
            String::new()
        } else {
            format!("!\"{}\"", toks.join("|"))
        }
    };

    let all_toks: Vec<String> = chosen_tokens.iter().map(|(t, _)| t.clone()).collect();
    let full_regex = format_neg(&all_toks);

    // Budget packing (preserve greedy priority order, drop lowest-priority overflow tokens cleanly).
    // `budget == Some(0)` means ZERO chars remain (drop ALL avoid tokens); `None` means unlimited.
    let mut fitted_toks: Vec<String> = Vec::new();
    let mut kept_local_indices: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut dropped_avoid: Vec<String> = Vec::new();
    for (tok, cov) in &chosen_tokens {
        let mut trial = fitted_toks.clone();
        trial.push(tok.clone());
        let fits = match budget {
            None => true,
            Some(0) => false,
            Some(lim) => format_neg(&trial).len() <= lim,
        };
        if fits {
            fitted_toks.push(tok.clone());
            for &local_idx in cov {
                kept_local_indices.insert(local_idx);
            }
        } else {
            for &local_idx in cov {
                dropped_avoid.push(catalog_texts[unique_avoid[local_idx]].clone());
            }
        }
    }

    let regex = format_neg(&fitted_toks);

    // Verify 0 false positives using the actual Thompson NFA regex engine
    let mut false_positives = Vec::new();
    if !fitted_toks.is_empty() {
        let body = fitted_toks.join("|");
        for safe in &safe_samples {
            if poe2_regex_matches_ascii(&body, safe) {
                false_positives.push(safe.clone());
            }
        }
    }

    // Only keep mods actually covered by the fitted regex in `matched_avoid` (strictly disjoint
    // from `dropped_avoid` so dropped mods are never listed under both Avoided and Dropped).
    let matched_avoid: Vec<String> = unique_avoid
        .iter()
        .enumerate()
        .filter(|(local_idx, _)| kept_local_indices.contains(local_idx))
        .map(|(_, &i)| catalog_texts[i].clone())
        .collect();
    let max_len = budget.unwrap_or(0);
    let within_budget = budget.is_none_or(|lim| full_regex.len() <= lim);

    CompiledRegex {
        length: regex.len(),
        full_length: full_regex.len(),
        regex,
        full_regex,
        max_len,
        within_budget,
        avoid_tokens: fitted_toks,
        want_tokens: Vec::new(),
        matched_avoid,
        matched_want: Vec::new(),
        dropped_avoid,
        false_positives,
        unmatched_queries: Vec::new(),
    }
}

fn wrap_num_group(num: &str) -> String {
    if num.contains('|') {
        format!("({num})")
    } else {
        num.to_string()
    }
}

fn compile_catalog_regex_request(
    catalog_texts: &[String],
    find_indices: impl Fn(&str) -> Vec<usize>,
    safe_headers: &[&str],
    req: &WaystoneRegexRequest,
) -> CompiledRegex {
    let extra_safe: Vec<String> = safe_headers.iter().map(|s| (*s).to_string()).collect();
    let mut unmatched_queries = Vec::new();

    let mut avoid_indices = Vec::new();
    for q in &req.avoid {
        let hits = find_indices(q);
        if hits.is_empty() {
            unmatched_queries.push(format!("avoid:{q}"));
        } else {
            avoid_indices.extend(hits);
        }
    }

    let mut want_indices = Vec::new();
    for q in &req.want {
        let hits = find_indices(q);
        if hits.is_empty() {
            unmatched_queries.push(format!("want:{q}"));
        } else {
            want_indices.extend(hits);
        }
    }
    want_indices.sort_unstable();
    want_indices.dedup();

    // Numeric floor terms (PoE2 Waystone tooltip header formats)
    let mut prefix_terms: Vec<String> = Vec::new();
    if let Some(t) = req.min_tier
        && t > 0
    {
        let tier_pat = generate_poe2_waystone_tier_regex(t);
        prefix_terms.push(format!("\"tier: {tier_pat}$\""));
    }
    if let Some(r) = req.min_revives
        && r > 0
    {
        let num = wrap_num_group(&generate_poe2_number_regex(r, false));
        prefix_terms.push(format!("\"available: {num}$\""));
    }
    if let Some(r) = req.min_rarity
        && r > 0
    {
        let num = wrap_num_group(&generate_poe2_number_regex(r, req.round10));
        prefix_terms.push(format!("\"m rarity: \\+{num}%\""));
    }
    if let Some(p) = req.min_pack_size
        && p > 0
    {
        let num = wrap_num_group(&generate_poe2_number_regex(p, req.round10));
        prefix_terms.push(format!("\"pack size: \\+{num}%\""));
    }

    // Positive `want` tokens (0 false positives against non-wanted mods)
    let mut want_tokens = Vec::new();
    let mut matched_want = Vec::new();
    if !want_indices.is_empty() {
        let want_res = compile_mod_regex_with_budget(catalog_texts, &want_indices, &extra_safe, None);
        for tok in want_res.avoid_tokens {
            prefix_terms.push(format!("\"{tok}\""));
            want_tokens.push(tok);
        }
        matched_want = want_res.matched_avoid;
    }

    let prefix_str = prefix_terms.join(" ");
    let prefix_cost = if prefix_str.is_empty() {
        0
    } else {
        prefix_str.len() + 1 // +1 for separating space before !"..."
    };
    // Distinguish unlimited (`None`) from exhausted budget (`Some(0)`): when `prefix_cost >= max_len`,
    // `Some(0)` forces ALL avoid tokens to be dropped cleanly instead of disabling budget trimming!
    let avoid_budget = if req.max_len == 0 {
        None
    } else {
        Some(req.max_len.saturating_sub(prefix_cost))
    };

    let avoid_res =
        compile_mod_regex_with_budget(catalog_texts, &avoid_indices, &extra_safe, avoid_budget);

    let join_parts = |a: &str, b: &str| -> String {
        match (a.is_empty(), b.is_empty()) {
            (true, true) => String::new(),
            (false, true) => a.to_string(),
            (true, false) => b.to_string(),
            (false, false) => format!("{a} {b}"),
        }
    };

    let full_regex = join_parts(&prefix_str, &avoid_res.full_regex);
    let regex = join_parts(&prefix_str, &avoid_res.regex);
    let within_budget = req.max_len == 0
        || (regex.len() <= req.max_len && avoid_res.dropped_avoid.is_empty());

    CompiledRegex {
        length: regex.len(),
        full_length: full_regex.len(),
        regex,
        full_regex,
        max_len: req.max_len,
        within_budget,
        avoid_tokens: avoid_res.avoid_tokens,
        want_tokens,
        matched_avoid: avoid_res.matched_avoid,
        matched_want,
        dropped_avoid: avoid_res.dropped_avoid,
        false_positives: avoid_res.false_positives,
        unmatched_queries,
    }
}

/// Compile a 0-false-positive PoE2 Waystone stash-search regex verified against the full
/// [`WaystoneCatalog`] + canonical Waystone tooltip headers.
pub fn compile_waystone_regex(
    catalog: &WaystoneCatalog,
    req: &WaystoneRegexRequest,
) -> CompiledRegex {
    let texts = catalog.mod_texts();
    compile_catalog_regex_request(
        &texts,
        |q| catalog.find_mod_indices(q),
        WAYSTONE_TOOLTIP_SAFE_LINES,
        req,
    )
}

/// Compile a 0-false-positive PoE2 Tablet stash-search regex verified against the full
/// [`TabletCatalog`] + canonical Tablet tooltip headers & implicits.
pub fn compile_tablet_regex(
    catalog: &TabletCatalog,
    req: &WaystoneRegexRequest,
) -> CompiledRegex {
    let texts = catalog.mod_texts();
    let safe_owned = catalog.all_safe_header_lines();
    let safe_refs: Vec<&str> = safe_owned.iter().map(String::as_str).collect();
    compile_catalog_regex_request(&texts, |q| catalog.find_mod_indices(q), &safe_refs, req)
}

// ----------------------------------------------------------------------------- Tablet Crafting Regex Builder

/// Metadata for a single tablet modifier loaded from `data/tablets/mods.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabletModInfo {
    pub stat: String,
    pub text: String,
    pub is_prefix: bool,
    pub tablet: Option<String>,
    pub min: Option<i32>,
    pub max: Option<i32>,
}

/// Optimal default crafting selection for a tablet kind (derived from `data/tablets/mods.json`
/// stat IDs and verified `Conquerors of Wraeclast` `>= 3d` Trade2 clearing listings).
#[derive(Debug, Clone)]
pub struct TabletCraftPreset {
    pub kind_name: &'static str,
    pub summary: &'static str,
    pub prefix_stats: &'static [&'static str],
    pub roll_suffix_stats: &'static [&'static str],
    pub jackpot_suffix_stats: &'static [&'static str],
}

/// Compiled 0-false-positive crafting regex pair for a tablet tab (`Step 1` Roll/Stop `OR`
/// and `Step 2` Multi-Div Combo `"Prefix" "Suffix"` `AND`).
#[derive(Debug, Clone, Default)]
pub struct TabletCraftRegexOutput {
    pub roll_regex: String,
    pub roll_len: usize,
    pub roll_fp: usize,
    pub combo_regex: String,
    pub combo_len: usize,
    pub combo_fp: usize,
    pub max_len: usize,
    pub prefix_count: usize,
    pub suffix_count: usize,
}

/// Canonical display order of all 8 PoE2 1.0 Precursor Tablet kinds (ranked by craft ROI & demand).
pub const TABLET_CRAFT_KIND_ORDER: &[&str] = &[
    "Ritual Tablet",
    "Breach Tablet",
    "Abyss Tablet",
    "Delirium Tablet",
    "Temple Tablet",
    "Expedition Tablet",
    "Irradiated Tablet",
    "Overseer Tablet",
];

const DEFAULT_JUICE_PREFIX_STATS: &[&str] = &[
    "map_monster_potency_+%",
    "map_item_drop_rarity_+%",
    "map_number_of_magic_and_rare_packs_+%_and_rare_monster_modifiers_chance_%",
    "map_number_of_rare_packs_+%",
    "map_pack_size_+%",
];

/// Return the empirical high-roll floor for a tablet mod stat (when `high_rolls_only` is enabled),
/// or `None` if any roll of that mod is valuable.
pub fn tablet_mod_high_roll_floor(stat: &str) -> Option<i32> {
    match stat {
        // Universal juice prefixes
        "map_monster_potency_+%" => Some(13),                                                  // 10..15
        "map_item_drop_rarity_+%" => Some(10),                                                 // 8..12
        "map_number_of_magic_and_rare_packs_+%_and_rare_monster_modifiers_chance_%" => Some(17), // 15..20
        "map_number_of_rare_packs_+%" => Some(30),                                             // 25..35
        "map_pack_size_+%" => Some(6),                                                         // 5..7
        // Ritual (NOTE: 1 additional reroll alone is 7-10d and gets Divine Orb'd to 3 — NEVER filter out 1!)
        "map_ritual_omen_chance_+%" => Some(50), // 35..70 (50%+ worth keeping on Magic!)
        // Abyss
        "map_abyss_depths_chance_+%" => Some(15),                       // 10..20
        "map_abyss_monster_potency_+%_per_chasm_closed" => Some(10),    // 8..12
        "map_chance_for_4_additional_abysses_%" => Some(30),            // 20..40
        // Breach
        "map_unstable_breach_enrage_x_additional_rare_monsters" => Some(2), // 1..2
        "map_breach_wombgift_quantity_+%" => Some(50),                      // 30..60
        "map_breach_wombgift_additional_item_level_chance_%" => Some(20),   // 10..30
        "map_breach_hiveblood_quantity_+%" => Some(45),                     // 30..60
        // Delirium
        "map_delirium_doodads_+%_final" => Some(20),              // 15..30
        "map_affliction_encounter_boss_chance_+%" => Some(25),    // 15..30
        "map_delirium_special_event_all_chance_+%" => Some(20),   // 12..26
        "map_affliction_encounter_monster_depth_+%" => Some(25),  // 15..30
        // Expedition
        "map_expedition_elite_marker_count_+%" => Some(20),                    // 15..25
        "map_expedition_remnants_pass_2_runic_modifiers_chance_%" => Some(30), // 25..35
        "map_expedition_twinned_elites_surpassing_chance_%" => Some(35),       // 30..40
        // Irradiated / Overseer
        "map_map_item_drop_chance_+%" => Some(35),                     // 30..40
        "maps_with_powerful_bosses_additional_strongbox_+" => Some(2), // 1..2
        "maps_with_powerful_bosses_additional_spirit_+" => Some(2),    // 1..2
        "map_boss_dropped_item_quantity_+%" => Some(16),               // 13..20
        // Temple
        "map_incursion_token_chance_+%" => Some(8),                       // 5..10
        "map_incursion_vaal_beacon_boss_added_to_area_chance_%" => Some(18), // 10..25
        _ => None,
    }
}

/// Return the empirical default crafting preset for any of the 8 PoE2 1.0 Tablet kinds.
pub fn default_tablet_craft_preset(kind_name: &str) -> TabletCraftPreset {
    match kind_name {
        "Ritual Tablet" => TabletCraftPreset {
            kind_name: "Ritual Tablet",
            summary: "+2–3 Rerolls & 60–70% Omens drive 10–20d+ sales",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_ritual_additional_reward_rerolls",
                "map_ritual_omen_chance_+%",
                "map_ritual_defer_reward_tribute_cost_+%",
                "map_ritual_rewards_reroll_cost_+%_final",
                "map_ritual_tribute_+%",
            ],
            jackpot_suffix_stats: &[
                "map_ritual_additional_reward_rerolls",
                "map_ritual_omen_chance_+%",
            ],
        },
        "Abyss Tablet" => TabletCraftPreset {
            kind_name: "Abyss Tablet",
            summary: "Highest 3d+ volume — Depths, Closed Pit, Twice Rewards & 4 Abysses",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_abyss_depths_chance_+%",
                "map_abyss_monster_potency_+%_per_chasm_closed",
                "map_abyss_no_reward_chance_+%",
                "map_chance_for_4_additional_abysses_%",
                "map_num_extra_abysses",
                "map_abyss_ticket_chance_+%",
            ],
            jackpot_suffix_stats: &[
                "map_abyss_depths_chance_+%",
                "map_abyss_monster_potency_+%_per_chasm_closed",
                "map_abyss_no_reward_chance_+%",
                "map_chance_for_4_additional_abysses_%",
            ],
        },
        "Breach Tablet" => TabletCraftPreset {
            kind_name: "Breach Tablet",
            summary: "2 Rare Stabilised, Wombgifts, +1 Level Wombgifts & Hiveblood",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_unstable_breach_enrage_x_additional_rare_monsters",
                "map_breach_wombgift_quantity_+%",
                "map_breach_wombgift_additional_item_level_chance_%",
                "map_breach_hiveblood_quantity_+%",
                "map_chance_for_breaches_to_contain_boss_+%",
                "map_breach_rare_monster_potency_+%",
            ],
            jackpot_suffix_stats: &[
                "map_unstable_breach_enrage_x_additional_rare_monsters",
                "map_breach_wombgift_quantity_+%",
                "map_breach_wombgift_additional_item_level_chance_%",
                "map_breach_hiveblood_quantity_+%",
            ],
        },
        "Delirium Tablet" => TabletCraftPreset {
            kind_name: "Delirium Tablet",
            summary: "Fracturing Mirrors, Unique Bosses, Mirror Shards & Deliriousness",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_delirium_doodads_+%_final",
                "map_affliction_encounter_boss_chance_+%",
                "map_delirium_special_event_all_chance_+%",
                "map_affliction_encounter_monster_depth_+%",
                "map_delirium_splinter_stack_size_+%",
                "map_affliction_pack_size_+%",
            ],
            jackpot_suffix_stats: &[
                "map_delirium_doodads_+%_final",
                "map_affliction_encounter_boss_chance_+%",
                "map_delirium_special_event_all_chance_+%",
                "map_affliction_encounter_monster_depth_+%",
            ],
        },
        "Expedition Tablet" => TabletCraftPreset {
            kind_name: "Expedition Tablet",
            summary: "Additional Verisium Remnant appears on 8/10 of all 3d+ listings",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_expedition_remnants_surpassing_chance_%",
                "map_expedition_elite_marker_count_+%",
                "map_expedition_remnants_pass_2_runic_modifiers_chance_%",
                "map_expedition_twinned_elites_surpassing_chance_%",
                "expedition_monsters_logbook_chance_+%",
                "map_verisium_stack_size_+%",
            ],
            jackpot_suffix_stats: &[
                "map_expedition_remnants_surpassing_chance_%",
                "map_expedition_elite_marker_count_+%",
                "map_expedition_remnants_pass_2_runic_modifiers_chance_%",
                "map_expedition_twinned_elites_surpassing_chance_%",
            ],
        },
        "Overseer Tablet" => TabletCraftPreset {
            kind_name: "Overseer Tablet",
            summary: "2 Additional Strongboxes appears on 5/10 of all 6–12d Overseers",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "maps_with_powerful_bosses_additional_strongbox_+",
                "maps_with_powerful_bosses_additional_spirit_+",
                "map_boss_dropped_item_quantity_+%",
                "map_map_boss_bonus_map_drop_chance_+%",
                "map_boss_item_rarity_+%",
                "map_number_of_additional_mods",
            ],
            jackpot_suffix_stats: &[
                "maps_with_powerful_bosses_additional_strongbox_+",
                "maps_with_powerful_bosses_additional_spirit_+",
                "map_boss_dropped_item_quantity_+%",
                "map_number_of_additional_mods",
            ],
        },
        "Temple Tablet" => TabletCraftPreset {
            kind_name: "Temple Tablet",
            summary: "Additional Crystal (8–10%) appears on 7/10 of all 3d+ Temples",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_incursion_token_chance_+%",
                "map_incursion_vaal_beacon_boss_added_to_area_chance_%",
                "map_incursion_vaal_beacon_extra_packs_+",
                "map_incursion_vaal_beacon_extra_packs_chance_%",
                "map_incursion_vaal_beacon_pack_size_+%",
                "map_incursion_vaal_beacon_chest_rare_chance_+%",
            ],
            jackpot_suffix_stats: &[
                "map_incursion_token_chance_+%",
                "map_incursion_vaal_beacon_boss_added_to_area_chance_%",
                "map_incursion_vaal_beacon_extra_packs_+",
            ],
        },
        _ => TabletCraftPreset {
            kind_name: "Irradiated Tablet",
            summary: "+1 Random Modifier, Waystones & Unique +1 Rare Modifier",
            prefix_stats: DEFAULT_JUICE_PREFIX_STATS,
            roll_suffix_stats: &[
                "map_number_of_additional_mods",
                "map_map_item_drop_chance_+%",
                "map_unique_monster_num_additional_modifiers",
                "map_num_extra_strongboxes",
                "map_num_extra_shrines",
            ],
            jackpot_suffix_stats: &[
                "map_number_of_additional_mods",
                "map_unique_monster_num_additional_modifiers",
                "map_map_item_drop_chance_+%",
            ],
        },
    }
}

fn expand_tablet_mod_range_samples(m: &TabletModInfo) -> Vec<(Option<i32>, String)> {
    if !m.text.contains('#') {
        return vec![(None, m.text.clone())];
    }
    let lo = m.min.unwrap_or(1);
    let hi = m.max.unwrap_or(lo);
    let rng_str = if lo != hi {
        format!("({lo}-{hi})")
    } else {
        String::new()
    };
    let mut out = Vec::new();
    let step = if hi - lo > 100 { 5 } else { 1 };
    let mut v = lo;
    while v <= hi {
        let plain = m.text.replace('#', &v.to_string());
        let adv = if rng_str.is_empty() {
            plain.clone()
        } else {
            m.text.replace('#', &format!("{v}{rng_str}"))
        };
        if v == 1 {
            for (pl, sg) in [
                ("1 additional times", "an additional time"),
                ("1 additional Strongboxes", "an additional Strongbox"),
                ("1 additional Azmeri Spirits", "an additional Azmeri Spirit"),
                ("1 additional Essences", "an additional Essence"),
                ("1 additional Shrines", "an additional Shrine"),
                ("1 additional Rare Monsters", "1 additional Rare Monster"),
                ("1 buried Strongboxes", "1 buried Strongbox"),
                ("1 Vaal Relics", "1 Vaal Relic"),
                (
                    "1 Additional Verisium Sentries",
                    "1 Additional Verisium Sentry",
                ),
            ] {
                if plain.contains(pl) {
                    out.push((Some(v), plain.replace(pl, sg)));
                }
            }
            if !rng_str.is_empty() {
                let adv_times = format!("1{rng_str} additional times");
                if adv.contains(&adv_times) {
                    out.push((Some(v), adv.replace(&adv_times, "an additional time")));
                }
            }
        }
        out.push((Some(v), plain.clone()));
        if adv != plain {
            out.push((Some(v), adv));
        }
        if v == hi {
            break;
        }
        v = (v + step).min(hi);
    }
    out
}

/// Generate a compact regex matching integers in `[lo, hi]` cleanly (e.g. `13..=15` -> `1[3-5]`,
/// `2..=3` -> `[23]`, `8..=10` -> `([89]|10)`).
fn compact_int_range_regex(lo: i32, hi: i32) -> String {
    if lo >= hi {
        return lo.to_string();
    }
    if lo >= 0 && hi <= 9 {
        return if hi - lo == 1 {
            format!("[{lo}{hi}]")
        } else {
            format!("[{lo}-{hi}]")
        };
    }
    if lo >= 10 && hi <= 99 && lo / 10 == hi / 10 {
        let tens = lo / 10;
        let a = lo % 10;
        let b = hi % 10;
        return if b - a == 1 {
            format!("{tens}[{a}{b}]")
        } else {
            format!("{tens}[{a}-{b}]")
        };
    }
    if lo >= 10 && hi <= 99 && lo % 10 == 0 && hi % 10 == 9 {
        let t1 = lo / 10;
        let t2 = hi / 10;
        return if t2 - t1 == 1 {
            format!("[{t1}{t2}]\\d")
        } else {
            format!("[{t1}-{t2}]\\d")
        };
    }
    let mut parts: Vec<String> = Vec::new();
    let mut cur = lo;
    while cur <= hi {
        if cur < 10 {
            let end = hi.min(9);
            parts.push(compact_int_range_regex(cur, end));
            cur = end + 1;
        } else if cur < 100 {
            let next_ten_end = ((cur / 10) * 10 + 9).min(hi);
            // Merge whole decades if possible (e.g., 30..=40 -> 3\d|40, 20..=39 -> [23]\d)
            if cur % 10 == 0 {
                let mut end_dec = cur / 10;
                while (end_dec + 1) * 10 + 9 <= hi && end_dec < 9 {
                    end_dec += 1;
                }
                let start_dec = cur / 10;
                if end_dec > start_dec && end_dec * 10 + 9 <= hi {
                    parts.push(compact_int_range_regex(start_dec * 10, end_dec * 10 + 9));
                    cur = end_dec * 10 + 10;
                    continue;
                }
            }
            parts.push(compact_int_range_regex(cur, next_ten_end));
            cur = next_ten_end + 1;
        } else {
            parts.push(cur.to_string());
            cur += 1;
        }
    }
    if parts.len() == 1 {
        parts.pop().unwrap_or_default()
    } else {
        format!("({})", parts.join("|"))
    }
}

/// Synthesize the shortest 0-false-positive PoE2 regex token for one selected tablet mod
/// (optionally enforcing `min_roll`), verified via Thompson NFA against `safe_lines` AND any
/// sub-floor rolls of that same mod.
fn shortest_token_for_tablet_mod(
    target: &TabletModInfo,
    min_roll: Option<i32>,
    safe_lines: &[String],
) -> String {
    let all_samples = expand_tablet_mod_range_samples(target);
    let mut want_lower: Vec<String> = Vec::new();
    let mut local_safe_lower: Vec<String> = safe_lines
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    for (val_opt, sample) in all_samples {
        let keep = match (min_roll, val_opt) {
            (Some(floor), Some(v)) => v >= floor,
            _ => true,
        };
        let low = sample.to_ascii_lowercase();
        if keep {
            want_lower.push(low);
        } else {
            local_safe_lower.push(low);
        }
    }

    let is_valid_literal = |tok: &str| -> bool {
        want_lower.iter().all(|s| s.contains(tok))
            && !local_safe_lower.iter().any(|s| s.contains(tok))
    };

    let is_valid_regex = |pat: &str| -> bool {
        want_lower
            .iter()
            .all(|s| poe2_regex_matches_ascii(pat, s))
            && !local_safe_lower
                .iter()
                .any(|s| poe2_regex_matches_ascii(pat, s))
    };

    // 1. If there is a numeric floor and `#` is present, match BOTH PoE2 stash advanced format
    //    `62(35-70)%` (`\(` immediately after rolled value) AND plain `62%` (`%` or ` `), while
    //    strictly rejecting `(35-70)` inside lower rolls (where `70` is followed by `)`, never `(`/`%`).
    if let (Some(floor), Some(hash_pos)) = (min_roll, target.text.find('#')) {
        let hi = target.max.unwrap_or(floor);
        let num_re = compact_int_range_regex(floor, hi);
        let pre_raw = target.text[..hash_pos].to_ascii_lowercase();
        let post_raw = target.text[hash_pos + 1..].to_ascii_lowercase();
        let delim = if post_raw.starts_with('%') {
            r"(\(|%)"
        } else {
            r"(\(| )"
        };
        let post_after_pct = post_raw.strip_prefix('%').unwrap_or(&post_raw);

        let mut pre_toks: Vec<String> = extract_candidate_tokens(&pre_raw);
        pre_toks.sort_by_key(|s| (s.len(), s.clone()));
        pre_toks.dedup();

        let mut post_cands: Vec<String> = extract_candidate_tokens(post_after_pct);
        post_cands.sort_by_key(|s| (s.len(), s.clone()));
        post_cands.dedup();

        // Pre-contexts immediately before `#`: empty, last word, last 2 words
        let pre_words: Vec<&str> = pre_raw.split_whitespace().collect();
        let mut pre_cands: Vec<String> = vec![String::new()];
        if let Some(&last) = pre_words.last() {
            pre_cands.push(format!("{last} "));
            if pre_words.len() >= 2 {
                pre_cands.push(format!("{} {} ", pre_words[pre_words.len() - 2], last));
            }
        }

        let mut best: Option<String> = None;

        // A. Try `<pre_tok>.*<num_re><delim>` (e.g. `l fa.*([5-6]\d|70)(\(|%)`)
        for pt in pre_toks.iter().take(40) {
            let cand = format!("{pt}.*{num_re}{delim}");
            if best.as_ref().is_some_and(|b| cand.len() >= b.len()) {
                break;
            }
            if is_valid_regex(&cand) {
                best = Some(cand);
                break;
            }
        }

        // B. Try `<pre><num_re><delim>.*<post_tok>` (e.g. `2(\(| ).*wh` or `(5\d|60)(\(|%).*womb`)
        for pre in &pre_cands {
            for post_tok in post_cands.iter().take(40) {
                let cand = format!("{pre}{num_re}{delim}.*{post_tok}");
                if best.as_ref().is_some_and(|b| cand.len() >= b.len()) {
                    break;
                }
                if is_valid_regex(&cand) {
                    best = Some(cand);
                    break;
                }
            }
        }
        if let Some(b) = best {
            return b;
        }
        // C. Full fallback covering both `62(35-70)%` and `62%`
        let full = format!(
            "{}{num_re}{delim}.*{}",
            escape_poe2_regex_literal(&pre_raw),
            escape_poe2_regex_literal(post_after_pct.trim())
        );
        if is_valid_regex(&full) {
            return full;
        }
    }

    // 2. Unconstrained mod (any roll): shortest literal substring with 0 FP (O(1) str::contains!)
    let mut cands = extract_candidate_tokens(&target.text);
    cands.sort_by_key(|s| (s.len(), s.clone()));
    for tok in cands {
        if is_valid_literal(&tok) {
            return tok;
        }
    }

    // 3. Anchored fallback (e.g. `^monsters have` when a longer mod embeds this exact phrase)
    let low = target.text.to_ascii_lowercase();
    let words: Vec<&str> = low.split_whitespace().collect();
    if words.len() >= 2 {
        let anchored_start = format!("^{} {}", words[0], words[1]);
        if is_valid_regex(&anchored_start) {
            return anchored_start;
        }
    }
    anchored_mod_fallback(&target.text)
}

fn build_tablet_or_clause(
    pool: &[TabletModInfo],
    safe_headers: &[String],
    selected_stats: &[(&str, Option<i32>)],
) -> (String, usize) {
    if selected_stats.is_empty() {
        return (String::new(), 0);
    }
    let selected_map: std::collections::HashMap<&str, Option<i32>> =
        selected_stats.iter().copied().collect();

    // All non-selected mods, all sub-floor rejected rolls of selected mods, and all tooltip
    // headers/implicits MUST NOT match ANY token in the OR clause.
    let mut safe_lines: Vec<String> = safe_headers.to_vec();
    for m in pool {
        match selected_map.get(m.stat.as_str()) {
            None => {
                for (_, sample) in expand_tablet_mod_range_samples(m) {
                    safe_lines.push(sample);
                }
            }
            Some(Some(floor)) => {
                for (val_opt, sample) in expand_tablet_mod_range_samples(m) {
                    if let Some(v) = val_opt
                        && v < *floor
                    {
                        safe_lines.push(sample);
                    }
                }
            }
            Some(None) => {}
        }
    }

    let mut tokens: Vec<String> = Vec::new();
    for &(stat, floor) in selected_stats {
        let Some(m) = pool.iter().find(|x| x.stat == stat) else {
            continue;
        };
        let tok = shortest_token_for_tablet_mod(m, floor, &safe_lines);
        if !tok.is_empty() && !tokens.contains(&tok) {
            tokens.push(tok);
        }
    }
    if tokens.is_empty() {
        return (String::new(), 0);
    }
    let body = tokens.join("|");
    // Final Thompson NFA false-positive check over all non-selected mods & headers
    let fp = safe_lines
        .iter()
        .filter(|s| poe2_regex_matches_ascii(&body, s))
        .count();
    (format!("\"{body}\""), fp)
}

/// Compile verified 0-false-positive PoE2 crafting regexes (`Step 1` Roll/Stop `OR` and `Step 2`
/// Multi-Div Combo `"Prefix" "Suffix"` `AND`) for `kind_name` from `catalog` (`data/tablets/mods.json`).
pub fn compile_tablet_craft_regex(
    catalog: &TabletCatalog,
    kind_name: &str,
    prefix_stats: &[String],
    suffix_stats: &[String],
    high_rolls_only: bool,
    max_len: usize,
) -> TabletCraftRegexOutput {
    let pool = catalog.mods_for_kind(kind_name);
    let safe_headers = catalog.all_safe_header_lines();

    let pref_specs: Vec<(&str, Option<i32>)> = prefix_stats
        .iter()
        .filter(|s| pool.iter().any(|m| m.stat == **s))
        .map(|s| {
            let floor = if high_rolls_only {
                tablet_mod_high_roll_floor(s)
            } else {
                None
            };
            (s.as_str(), floor)
        })
        .collect();

    let suf_specs: Vec<(&str, Option<i32>)> = suffix_stats
        .iter()
        .filter(|s| pool.iter().any(|m| m.stat == **s))
        .map(|s| {
            let floor = if high_rolls_only {
                tablet_mod_high_roll_floor(s)
            } else {
                None
            };
            (s.as_str(), floor)
        })
        .collect();

    let (pref_clause, pref_fp) = build_tablet_or_clause(&pool, &safe_headers, &pref_specs);
    let (suf_clause, suf_fp) = build_tablet_or_clause(&pool, &safe_headers, &suf_specs);

    let roll_regex = suf_clause.clone();
    let combo_regex = match (pref_clause.is_empty(), suf_clause.is_empty()) {
        (true, true) => String::new(),
        (false, true) => pref_clause,
        (true, false) => suf_clause,
        (false, false) => format!("{pref_clause} {suf_clause}"),
    };

    TabletCraftRegexOutput {
        roll_len: roll_regex.len(),
        roll_regex,
        roll_fp: suf_fp,
        combo_len: combo_regex.len(),
        combo_regex,
        combo_fp: pref_fp + suf_fp,
        max_len,
        prefix_count: pref_specs.len(),
        suffix_count: suf_specs.len(),
    }
}

/// Compile the universal Mixed Quad-Tab All-8 Jackpot Combo regex (`"Prefix" "All-8 Suffixes"`)
/// directly from `TabletCatalog` (`<= 250` chars, verified `0` false positives across all 86 mods).
pub fn compile_mixed_tablet_jackpot_regex(catalog: &TabletCatalog) -> TabletCraftRegexOutput {
    let all_mods: Vec<TabletModInfo> = catalog
        .lines
        .iter()
        .map(|l| TabletModInfo {
            stat: l.spec.stat.clone(),
            text: l.spec.text.clone(),
            is_prefix: l.is_prefix,
            tablet: l.tablet.clone(),
            min: l.spec.min,
            max: l.spec.max,
        })
        .collect();
    let safe_headers = catalog.all_safe_header_lines();

    let pref_specs: Vec<(&str, Option<i32>)> = DEFAULT_JUICE_PREFIX_STATS
        .iter()
        .map(|&s| (s, None))
        .collect();
    let mixed_suf_specs: &[(&str, Option<i32>)] = &[
        ("map_ritual_additional_reward_rerolls", None),
        ("map_ritual_omen_chance_+%", Some(50)),
        ("map_abyss_depths_chance_+%", None),
        ("map_abyss_monster_potency_+%_per_chasm_closed", None),
        ("map_abyss_no_reward_chance_+%", None),
        ("map_unstable_breach_enrage_x_additional_rare_monsters", Some(2)),
        ("map_breach_wombgift_quantity_+%", Some(50)),
        ("map_delirium_doodads_+%_final", None),
        ("map_affliction_encounter_boss_chance_+%", None),
        ("map_expedition_remnants_surpassing_chance_%", None),
        ("maps_with_powerful_bosses_additional_strongbox_+", Some(2)),
        ("map_number_of_additional_mods", None),
        ("map_incursion_token_chance_+%", None),
    ];

    let (pref_clause, pref_fp) = build_tablet_or_clause(&all_mods, &safe_headers, &pref_specs);
    let (suf_clause, suf_fp) = build_tablet_or_clause(&all_mods, &safe_headers, mixed_suf_specs);
    let combo_regex = format!("{pref_clause} {suf_clause}");

    TabletCraftRegexOutput {
        roll_len: suf_clause.len(),
        roll_regex: suf_clause,
        roll_fp: suf_fp,
        combo_len: combo_regex.len(),
        combo_regex,
        combo_fp: pref_fp + suf_fp,
        max_len: 250,
        prefix_count: pref_specs.len(),
        suffix_count: mixed_suf_specs.len(),
    }
}

/// One sequential copy-paste regex pass inside a tablet's 4-stage PoE2 1.0 crafting workflow.
#[derive(Debug, Clone)]
pub struct TabletCraftPass {
    pub label: String,
    pub tag: String,
    pub why: String,
    pub regex: String,
    pub len: usize,
    pub fp: usize,
}

/// Full 4-stage PoE2 1.0 (`Conquerors of Wraeclast`) tablet crafting workflow (Transmute+Aug ->
/// Magic Passes -> Regal+Exalt hits / Alch misses -> Sequential Rare Passes -> Dump/3:1/Divine).
#[derive(Debug, Clone)]
pub struct TabletCraftWorkflow {
    pub kind_name: String,
    pub rank_badge: String,
    pub summary: String,
    pub base_tip: String,
    pub brick_strategy: String,
    pub finish_tip: String,
    pub magic_passes: Vec<TabletCraftPass>,
    pub rare_passes: Vec<TabletCraftPass>,
    pub chaos_spam_pass: Option<TabletCraftPass>,
}

fn build_single_or_pass(
    pool: &[TabletModInfo],
    safe_headers: &[String],
    label: &str,
    tag: &str,
    why: &str,
    specs: &[(&str, Option<i32>)],
) -> TabletCraftPass {
    let (regex, fp) = build_tablet_or_clause(pool, safe_headers, specs);
    TabletCraftPass {
        label: label.to_string(),
        tag: tag.to_string(),
        why: why.to_string(),
        len: regex.len(),
        regex,
        fp,
    }
}

fn build_and_pair_pass(
    pool: &[TabletModInfo],
    safe_headers: &[String],
    label: &str,
    tag: &str,
    why: &str,
    left: &[(&str, Option<i32>)],
    right: &[(&str, Option<i32>)],
) -> TabletCraftPass {
    let (l_rx, l_fp) = build_tablet_or_clause(pool, safe_headers, left);
    let (r_rx, r_fp) = build_tablet_or_clause(pool, safe_headers, right);
    let regex = format!("{l_rx} {r_rx}");
    TabletCraftPass {
        label: label.to_string(),
        tag: tag.to_string(),
        why: why.to_string(),
        len: regex.len(),
        regex,
        fp: l_fp + r_fp,
    }
}

/// Compile the full 4-stage PoE2 1.0 (`Conquerors of Wraeclast`) crafting workflow and sequential
/// `0`-false-positive regex passes for `kind_name` strictly from `catalog` (`data/tablets/mods.json`).
pub fn compile_tablet_craft_workflow(
    catalog: &TabletCatalog,
    kind_name: &str,
) -> TabletCraftWorkflow {
    let pool = catalog.mods_for_kind(kind_name);
    let safe = catalog.all_safe_header_lines();

    match kind_name {
        "Ritual Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#1 JACKPOT".to_string(),
            summary: "Highest jackpot (7–20d+ on 1–3 Rerolls); prefixes barely matter — only Ritual suffixes drive price.".to_string(),
            base_tip: "Buy 10-use Normal or 1-Prefix Magic Rituals (1-Prefix Magic is often cheaper since prefixes don't matter). Transmute + Augment to 2 mods.".to_string(),
            brick_strategy: "List dark Rare bricks in a dump tab (~1.3x base, step down to ~3c floor). Do NOT 3:1 Reforge while 3 bricks > 1 fresh base.".to_string(),
            finish_tip: "DIVINE ORB any 1 or 2 Reroll hit up to 3 (+3–10d lift!). Sanctifying a 3-reroll can hit 4. Avoid Vaal Orbing jackpots (~50% brick).".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "1–3 Additional Rerolls (7–10d+ alone!) OR 50–70% Omen chance. STOP — do NOT Alch highlights; Regal + Exalt to 4 mods!",
                &[
                    ("map_ritual_additional_reward_rerolls", None),
                    ("map_ritual_omen_chance_+%", Some(50)),
                ],
            )],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Standalone Singles",
                    "SINGLE",
                    "ALL 1–3 Additional Rerolls (even 1 is 7–10d -> Divine to 3!) + ALL Omen chance rolls (3d+ with any second Ritual suffix).",
                    &[
                        ("map_ritual_additional_reward_rerolls", None),
                        ("map_ritual_omen_chance_+%", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Defer Cost + Tribute",
                    "S+S",
                    "Deferring Favours reduced Tribute AND Sacrificed Monsters grant increased Tribute.",
                    &[("map_ritual_defer_reward_tribute_cost_+%", None)],
                    &[("map_ritual_tribute_+%", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 3 — Defer Cost + Reroll Cost",
                    "S+S",
                    "Deferring Favours reduced Tribute AND Rerolling Favours reduced Tribute.",
                    &[("map_ritual_defer_reward_tribute_cost_+%", None)],
                    &[("map_ritual_rewards_reroll_cost_+%_final", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 4 — Tribute + Reroll Cost",
                    "S+S",
                    "Increased Tribute gained AND Rerolling Favours reduced Tribute.",
                    &[("map_ritual_tribute_+%", None)],
                    &[("map_ritual_rewards_reroll_cost_+%_final", None)],
                ),
            ],
            chaos_spam_pass: Some(build_and_pair_pass(
                &pool,
                &safe,
                "Alt: Chaos-Spam Stop (10-Use Rares)",
                "CHAOS",
                "Optional SaVeQ/DivLite strat: spam Chaos on cheap 10-use Rare Rituals until hitting (Rerolls OR Omens) AND (Reroll Cost OR Defer Cost OR Tribute), then Divine Rerolls to 3.",
                &[
                    ("map_ritual_additional_reward_rerolls", None),
                    ("map_ritual_omen_chance_+%", None),
                ],
                &[
                    ("map_ritual_rewards_reroll_cost_+%_final", None),
                    ("map_ritual_defer_reward_tribute_cost_+%", None),
                    ("map_ritual_tribute_+%", None),
                ],
            )),
        },
        "Breach Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#2 STEADY".to_string(),
            summary: "Most consistent liquid profit — 2 Rare Monsters when Stabilised is ~1d alone, 2d w/ Effectiveness, 4d w/ double Eff.".to_string(),
            base_tip: "Buy cheap 10-use Normal/Magic Breaches. Transmute + Augment -> check Magic Pass -> Regal+Exalt hits, Alch every dark miss.".to_string(),
            brick_strategy: "When Breach bases are cheap (~1–2c), 3:1 Reforge dark Rare bricks -> ID -> Exalt 3-mod outputs to 4 mods -> re-check Rare Passes!".to_string(),
            finish_tip: "Must be roll of 2 on Unstable Breach Rares (1 is cheap). Wombgift or Hiveblood >=50% sells solo; BOTH together sell at ANY roll.".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "2 Rare Monsters when Stabilised, 50–60% Hiveblood, 50–60% Wombgifts, +1 Random Map Mod, or Rogue Exile. Regal + Exalt hits; Alch misses.",
                &[
                    ("map_unstable_breach_enrage_x_additional_rare_monsters", Some(2)),
                    ("map_breach_hiveblood_quantity_+%", Some(50)),
                    ("map_breach_wombgift_quantity_+%", Some(50)),
                    ("map_number_of_additional_mods", None),
                    ("map_spawn_extra_exiles", None),
                ],
            )],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Singles & High-Roll Jackpots",
                    "SINGLE",
                    "2 Rare Stabilised (~1d–4d+), 50–60% Hiveblood, 50–60% Wombgifts, +1 Random Mod, or Rogue Exile.",
                    &[
                        ("map_unstable_breach_enrage_x_additional_rare_monsters", Some(2)),
                        ("map_breach_hiveblood_quantity_+%", Some(50)),
                        ("map_breach_wombgift_quantity_+%", Some(50)),
                        ("map_number_of_additional_mods", None),
                        ("map_spawn_extra_exiles", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Hiveblood + Wombgifts Pair",
                    "S+S",
                    "ANY % Hiveblood AND ANY % Wombgifts on the same Rare tablet.",
                    &[("map_breach_hiveblood_quantity_+%", None)],
                    &[("map_breach_wombgift_quantity_+%", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 3 — Effectiveness + Rare/Rarity",
                    "P+P",
                    "Monsters have Effectiveness AND (Rare Monsters OR Item Rarity) — strong generic juice base.",
                    &[("map_monster_potency_+%", None)],
                    &[
                        ("map_number_of_rare_packs_+%", None),
                        ("map_item_drop_rarity_+%", None),
                    ],
                ),
            ],
            chaos_spam_pass: None,
        },
        "Abyss Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#3 SAFE".to_string(),
            summary: "Lowest downside — base & brick prices sit close together; Abyssal Depths + Double Rarity + 4-Abyss pairs sell fast.".to_string(),
            base_tip: "Buy 10-use Normal/Magic Abyss tablets -> Transmute + Augment -> run Magic Passes 1–3 -> Regal+Exalt hits, Alch dark misses.".to_string(),
            brick_strategy: "Dump dark Rare bricks at ~1.4x base and step down toward brick floor (~4–5c). Don't 3:1 while bricks recoup most of base cost.".to_string(),
            finish_tip: "Big jackpots: +1 Random Mod + (4 Abysses OR Closed Pit) = 5–8d+; Abyssal Depths + Rare Monsters + Monster Rarity = multi-div.".to_string(),
            magic_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Magic Pass 1 — Standalone Singles",
                    "REGAL+EX",
                    "Rogue Exile, Abyssal Depths, or +1 Random Map Modifier. Regal + Exalt hits!",
                    &[
                        ("map_spawn_extra_exiles", None),
                        ("map_abyss_depths_chance_+%", None),
                        ("map_number_of_additional_mods", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Magic Pass 2 — Effectiveness + Closed Pit",
                    "P+S",
                    "Monsters have Effectiveness AND Abyssal Effectiveness per closed Pit.",
                    &[("map_monster_potency_+%", None)],
                    &[("map_abyss_monster_potency_+%_per_chasm_closed", None)],
                ),
            ],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Standalone Singles",
                    "SINGLE",
                    "Rogue Exile, Abyssal Depths, or +1 Random Map Modifier.",
                    &[
                        ("map_spawn_extra_exiles", None),
                        ("map_abyss_depths_chance_+%", None),
                        ("map_number_of_additional_mods", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Double Rarity (Rare + Mon Rarity)",
                    "P+P",
                    "Rare Monsters AND Monster Rarity (BawLoch/Maxroll Abyss jackpot prefix pair).",
                    &[("map_number_of_rare_packs_+%", None)],
                    &[("map_number_of_magic_and_rare_packs_+%_and_rare_monster_modifiers_chance_%", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 3 — Effectiveness + Rare/Rarity",
                    "P+P",
                    "Monsters have Effectiveness AND (Rare Monsters OR Item Rarity).",
                    &[("map_monster_potency_+%", None)],
                    &[
                        ("map_number_of_rare_packs_+%", None),
                        ("map_item_drop_rarity_+%", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 4 — Effectiveness + Closed Pit",
                    "P+S",
                    "Monsters have Effectiveness AND Abyssal Effectiveness per closed Pit.",
                    &[("map_monster_potency_+%", None)],
                    &[("map_abyss_monster_potency_+%_per_chasm_closed", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 5 — 4 Abysses + Abyss Suffix Pair",
                    "S+S",
                    "4 Additional Abysses AND (Closed Pit OR Abyss Rare Monsters OR Abyssal Depths).",
                    &[("map_chance_for_4_additional_abysses_%", None)],
                    &[
                        ("map_abyss_monster_potency_+%_per_chasm_closed", None),
                        ("map_abyss_num_additional_rare_monsters", None),
                        ("map_abyss_depths_chance_+%", None),
                    ],
                ),
            ],
            chaos_spam_pass: None,
        },
        "Delirium Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#4 SAFE/SLOW".to_string(),
            summary: "Expensive base (~14c), high brick floor (~13c). Pair non-duration Delirium suffixes for multi-div; ignore fog duration.".to_string(),
            base_tip: "Transmute + Augment white Deliriums (Magic 2-mod bases miss 2 free rolls). Or sell dropped blanks uncrafted if you hate slow pricing.".to_string(),
            brick_strategy: "NEVER 3:1 Reforge Delirium bricks! List dark Rares at ~20c and step down to ~13c brick floor to recoup ~93% of base cost.".to_string(),
            finish_tip: "Any 2 of (Unique Bosses, Fracturing Mirrors, Mirror Shards, Simulacrum Splinters) scales up to ~7d. Extra duration adds 0 value.".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "Rogue Exile, Unique Bosses, Mirror Shards, or +1 Random Map Modifier. Regal + Exalt hits; Alch misses!",
                &[
                    ("map_spawn_extra_exiles", None),
                    ("map_affliction_encounter_boss_chance_+%", None),
                    ("map_delirium_special_event_all_chance_+%", None),
                    ("map_number_of_additional_mods", None),
                ],
            )],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Standalone Singles",
                    "SINGLE",
                    "Rogue Exile, Unique Bosses, Mirror Shards, or +1 Random Map Modifier.",
                    &[
                        ("map_spawn_extra_exiles", None),
                        ("map_affliction_encounter_boss_chance_+%", None),
                        ("map_delirium_special_event_all_chance_+%", None),
                        ("map_number_of_additional_mods", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Fracturing Mirrors + Splinters",
                    "S+S",
                    "Fracturing Mirrors AND Simulacrum Splinters (multi-div Delirium suffix pair).",
                    &[("map_delirium_doodads_+%_final", None)],
                    &[("map_delirium_splinter_stack_size_+%", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 3 — Effectiveness + Rare Monsters",
                    "P+P",
                    "Monsters have Effectiveness AND Rare Monsters (30–50c+).",
                    &[("map_monster_potency_+%", None)],
                    &[("map_number_of_rare_packs_+%", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 4 — Effectiveness + Item Rarity",
                    "P+P",
                    "Monsters have Effectiveness AND Item Rarity (20–25c+).",
                    &[("map_monster_potency_+%", None)],
                    &[("map_item_drop_rarity_+%", None)],
                ),
            ],
            chaos_spam_pass: None,
        },
        "Temple Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#5 1-MOD".to_string(),
            summary: "1-mod or bust: 5–10% Additional Crystal from Vaal Beacons (gap between 5% and 10% is >1 div — price exact roll!).".to_string(),
            base_tip: "Cheap ~1c bases. Transmute + Augment -> check Pass 1 -> Regal+Exalt Crystal hits, Alch every dark miss.".to_string(),
            brick_strategy: "3:1 Reforge dark Rare bricks -> ID -> Exalt 3-mod outputs to 4 mods -> re-run Rare Passes.".to_string(),
            finish_tip: "Always price-check exact Crystal % (9–10% sells much higher than 5–6%). Also check niche Taming combo (Pass 2).".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "Additional Crystal from Vaal Beacons (5–10%), +1 Random Map Mod, or Rogue Exile.",
                &[
                    ("map_incursion_token_chance_+%", None),
                    ("map_number_of_additional_mods", None),
                    ("map_spawn_extra_exiles", None),
                ],
            )],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Crystal & Universal Singles",
                    "SINGLE",
                    "5–10% Additional Crystal from Vaal Beacons (check exact roll!), +1 Random Mod, or Rogue Exile.",
                    &[
                        ("map_incursion_token_chance_+%", None),
                        ("map_number_of_additional_mods", None),
                        ("map_spawn_extra_exiles", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Niche Taming Combo",
                    "S+S",
                    "Unique Monsters +1 Rare Modifier AND Vaal Beacon Unique Monster.",
                    &[("map_unique_monster_num_additional_modifiers", None)],
                    &[("map_incursion_vaal_beacon_boss_added_to_area_chance_%", None)],
                ),
            ],
            chaos_spam_pass: None,
        },
        "Expedition Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#6 COMBO".to_string(),
            summary: "Verisium Remnant or bust — needs Remnant (30–40%) paired with 1–2 strong juicing/Runic mods to hit divines.".to_string(),
            base_tip: "Very cheap ~1c bases (drops 6–15/map). Transmute + Augment -> Regal+Exalt Remnant/Random Mod hits, Alch misses.".to_string(),
            brick_strategy: "3:1 Reforge dark Rare bricks -> ID -> Exalt to 4 mods -> re-run Rare Passes.".to_string(),
            finish_tip: "Additional Verisium Remnant alone is modest; paired with Effectiveness / Rare Monsters / Runic Markers it jumps into divines.".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "Additional Verisium Remnant (30–40%), +1 Random Map Mod, or Rogue Exile.",
                &[
                    ("map_expedition_remnants_surpassing_chance_%", None),
                    ("map_number_of_additional_mods", None),
                    ("map_spawn_extra_exiles", None),
                ],
            )],
            rare_passes: vec![
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Remnant + Juice Prefix",
                    "P+S",
                    "Additional Verisium Remnant AND (Effectiveness OR Rare Monsters OR Item Rarity OR Monster Rarity).",
                    &[("map_expedition_remnants_surpassing_chance_%", None)],
                    &[
                        ("map_monster_potency_+%", None),
                        ("map_number_of_rare_packs_+%", None),
                        ("map_item_drop_rarity_+%", None),
                        ("map_number_of_magic_and_rare_packs_+%_and_rare_monster_modifiers_chance_%", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Remnant + Runic Suffix",
                    "S+S",
                    "Additional Verisium Remnant AND (Runic Markers OR Additional Runic Mod OR Duplicate Runic).",
                    &[("map_expedition_remnants_surpassing_chance_%", None)],
                    &[
                        ("map_expedition_elite_marker_count_+%", None),
                        ("map_expedition_remnants_pass_2_runic_modifiers_chance_%", None),
                        ("map_expedition_twinned_elites_surpassing_chance_%", None),
                    ],
                ),
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 3 — Universal Singles",
                    "SINGLE",
                    "+1 Random Map Modifier or Rogue Exile.",
                    &[
                        ("map_number_of_additional_mods", None),
                        ("map_spawn_extra_exiles", None),
                    ],
                ),
            ],
            chaos_spam_pass: None,
        },
        "Irradiated Tablet" => TabletCraftWorkflow {
            kind_name: kind_name.to_string(),
            rank_badge: "#7 SELF-USE".to_string(),
            summary: "Generic mod pool only — oversaturated to bulk-buy, but roll your own drops for +1 Random Mod / Effectiveness + Waystones.".to_string(),
            base_tip: "Don't bulk-buy to flip; roll self-found drops via Transmute+Aug -> Magic Pass -> Alch misses.".to_string(),
            brick_strategy: "Run dark bricks yourself or 3:1 Reforge spare bricks -> ID -> Exalt to 4 mods.".to_string(),
            finish_tip: "+1 Random Map Mod + Effectiveness / Waystones sells well (your Planar Directive sold for 6d!).".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "+1 Random Map Modifier or Rogue Exile.",
                &[
                    ("map_number_of_additional_mods", None),
                    ("map_spawn_extra_exiles", None),
                ],
            )],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — Universal Singles",
                    "SINGLE",
                    "+1 Random Map Modifier or Rogue Exile.",
                    &[
                        ("map_number_of_additional_mods", None),
                        ("map_spawn_extra_exiles", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Effectiveness + Waystones",
                    "P+S",
                    "Monsters have Effectiveness AND Quantity of Waystones.",
                    &[("map_monster_potency_+%", None)],
                    &[("map_map_item_drop_chance_+%", None)],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 3 — Effectiveness + Rare/Rarity",
                    "P+P",
                    "Monsters have Effectiveness AND (Rare Monsters OR Item Rarity).",
                    &[("map_monster_potency_+%", None)],
                    &[
                        ("map_number_of_rare_packs_+%", None),
                        ("map_item_drop_rarity_+%", None),
                    ],
                ),
            ],
            chaos_spam_pass: None,
        },
        _ => TabletCraftWorkflow {
            kind_name: "Overseer Tablet".to_string(),
            rank_badge: "#8 SELF-USE".to_string(),
            summary: "Not worth bulk-buying to flip — roll self-found drops for 2 Strongboxes / 2 Spirits / +1 Random Mod.".to_string(),
            base_tip: "Use your own drops; Transmute+Aug -> Regal+Exalt hits, Alch misses.".to_string(),
            brick_strategy: "Run yourself or 3:1 Reforge spare bricks.".to_string(),
            finish_tip: "2 Additional Strongboxes + Rare Monsters/Experience still fetches several divines on live Trade2.".to_string(),
            magic_passes: vec![build_single_or_pass(
                &pool,
                &safe,
                "Magic Pass 1 — Keep BEFORE Alch",
                "REGAL+EX",
                "2 Additional Strongboxes, 2 Additional Azmeri Spirits, +1 Random Mod, or Rogue Exile.",
                &[
                    ("maps_with_powerful_bosses_additional_strongbox_+", Some(2)),
                    ("maps_with_powerful_bosses_additional_spirit_+", Some(2)),
                    ("map_number_of_additional_mods", None),
                    ("map_spawn_extra_exiles", None),
                ],
            )],
            rare_passes: vec![
                build_single_or_pass(
                    &pool,
                    &safe,
                    "Rare Pass 1 — 2 Strongboxes / 2 Spirits / Singles",
                    "SINGLE",
                    "2 Additional Strongboxes, 2 Additional Azmeri Spirits, +1 Random Mod, or Rogue Exile.",
                    &[
                        ("maps_with_powerful_bosses_additional_strongbox_+", Some(2)),
                        ("maps_with_powerful_bosses_additional_spirit_+", Some(2)),
                        ("map_number_of_additional_mods", None),
                        ("map_spawn_extra_exiles", None),
                    ],
                ),
                build_and_pair_pass(
                    &pool,
                    &safe,
                    "Rare Pass 2 — Boss Qty + Juice Prefix",
                    "P+S",
                    "(Effectiveness OR Rare Monsters OR Item Rarity) AND Quantity of Items dropped by Map Bosses.",
                    &[
                        ("map_monster_potency_+%", None),
                        ("map_number_of_rare_packs_+%", None),
                        ("map_item_drop_rarity_+%", None),
                    ],
                    &[("map_boss_dropped_item_quantity_+%", None)],
                ),
            ],
            chaos_spam_pass: None,
        },
    }
}

#[cfg(test)]
mod regex_tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_data_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
    }

    #[test]
    fn generate_poe2_number_regex_exact_and_round10_zero_false_positives() {
        for min_val in [1u32, 2, 5, 9, 10, 14, 15, 16, 20, 35, 80, 85, 99, 100, 125, 250] {
            let pat = format!("^({})$", generate_poe2_number_regex(min_val, false));
            for n in 0..=400u32 {
                let s = n.to_string();
                let got = poe2_regex_matches_ascii(&pat, &s);
                assert_eq!(
                    got,
                    n >= min_val,
                    "exact min_val={min_val} pat={pat} n={n}: expected {}, got {got}",
                    n >= min_val
                );
            }
        }

        // round10 rounds down to multiple of 10 for >= 10 (e.g. 85 -> 80) and is shorter
        let exact85 = generate_poe2_number_regex(85, false);
        let round85 = generate_poe2_number_regex(85, true);
        assert!(round85.len() < exact85.len(), "round10 should shorten regex: {round85} vs {exact85}");
        let pat = format!("^({round85})$");
        assert!(!poe2_regex_matches_ascii(&pat, "79"));
        assert!(poe2_regex_matches_ascii(&pat, "80"));
        assert!(poe2_regex_matches_ascii(&pat, "85"));
        assert!(poe2_regex_matches_ascii(&pat, "120"));
    }

    #[test]
    fn compile_waystone_regex_zero_false_positives_on_full_catalog_50_and_250_budgets() {
        let cat = WaystoneCatalog::load(repo_data_dir().join("waystones").join("mods.json"))
            .expect("load data/waystones/mods.json");
        assert!(cat.mod_texts().len() > 20, "real waystone catalog should load");

        let req_50 = WaystoneRegexRequest {
            avoid: vec!["penetrate".into(), "temporal".into(), "elemental weakness".into()],
            want: vec![],
            min_tier: Some(15),
            min_rarity: None,
            min_pack_size: None,
            min_revives: None,
            round10: false,
            max_len: 50,
        };
        let compiled_50 = compile_waystone_regex(&cat, &req_50);
        assert!(
            compiled_50.false_positives.is_empty(),
            "must have 0 false positives: {:?}",
            compiled_50.false_positives
        );
        assert!(
            compiled_50.length <= 50,
            "50-char budget must be enforced: got {} ({})",
            compiled_50.length,
            compiled_50.regex
        );
        assert!(!compiled_50.matched_avoid.is_empty());

        let req_250 = WaystoneRegexRequest {
            avoid: vec![
                "penetrate".into(),
                "temporal".into(),
                "elemental weakness".into(),
                "less recovery".into(),
                "burning ground".into(),
                "chilled ground".into(),
            ],
            want: vec![],
            min_tier: Some(15),
            min_rarity: Some(85),
            min_pack_size: None,
            min_revives: Some(2),
            round10: true,
            max_len: 250,
        };
        let compiled_250 = compile_waystone_regex(&cat, &req_250);
        assert!(compiled_250.false_positives.is_empty());
        assert!(compiled_250.within_budget);
        assert!(compiled_250.length <= 250);
        assert!(compiled_250.regex.contains("tier:"));
        assert!(compiled_250.regex.contains("m rarity:"));
        assert!(compiled_250.regex.contains("available:"));
        assert!(compiled_250.regex.contains("!\""));
    }

    #[test]
    fn compile_tablet_regex_zero_false_positives_on_full_catalog() {
        let cat = TabletCatalog::load(repo_data_dir().join("tablets").join("mods.json"))
            .expect("load data/tablets/mods.json");
        assert!(cat.mod_texts().len() > 20, "real tablet catalog should load");

        let req = WaystoneRegexRequest {
            avoid: vec!["additional shrine".into()],
            want: vec!["rarity of items".into()],
            max_len: 250,
            ..Default::default()
        };
        let compiled = compile_tablet_regex(&cat, &req);
        assert!(compiled.false_positives.is_empty());
        assert!(compiled.within_budget);
        assert!(!compiled.matched_want.is_empty());
    }

    #[test]
    fn waystone_tier_regex_is_bounded_to_1_through_16_and_compact() {
        assert_eq!(generate_poe2_waystone_tier_regex(15), "1[56]");
        assert_eq!(generate_poe2_waystone_tier_regex(16), "16");
        assert_eq!(generate_poe2_waystone_tier_regex(14), "1[4-6]");

        for min_tier in 1..=MAX_POE2_WAYSTONE_TIER {
            let pat = format!("tier: {}$", generate_poe2_waystone_tier_regex(min_tier));
            for tier in 0..=150u32 {
                let line = format!("Waystone Tier: {tier}");
                let expected = tier >= min_tier && tier <= MAX_POE2_WAYSTONE_TIER;
                assert_eq!(
                    poe2_regex_matches_ascii(&pat, &line),
                    expected,
                    "min_tier={min_tier} pat={pat} line={line}: expected {expected}"
                );
            }
        }
    }

    #[test]
    fn compile_waystone_regex_50_char_budget_drops_avoid_cleanly_and_keeps_matched_disjoint() {
        let cat = WaystoneCatalog::load(repo_data_dir().join("waystones").join("mods.json"))
            .expect("load data/waystones/mods.json");

        // Regression: min_tier=15 + min_rarity=85 + avoid terms under 50 chars previously hit
        // saturating_sub -> 0 (unlimited!) and produced an 83/50 regex with dropped_avoid=[].
        let req_tight = WaystoneRegexRequest {
            avoid: vec![
                "penetrate".into(),
                "temporal".into(),
                "elemental weakness".into(),
            ],
            want: vec![],
            min_tier: Some(15),
            min_rarity: Some(85),
            min_pack_size: None,
            min_revives: None,
            round10: false,
            max_len: 50,
        };
        let compiled_tight = compile_waystone_regex(&cat, &req_tight);
        assert!(
            compiled_tight.regex.contains("\"tier: 1[56]$\""),
            "tier 15 must use bounded 14-char tier regex, got: {}",
            compiled_tight.regex
        );
        assert!(
            compiled_tight.length <= 50,
            "tight 50-char regex must NEVER overflow to 83/50: len={} regex={}",
            compiled_tight.length,
            compiled_tight.regex
        );
        assert!(
            !compiled_tight.dropped_avoid.is_empty(),
            "overflowing avoid terms must be recorded in dropped_avoid"
        );
        for d in &compiled_tight.dropped_avoid {
            assert!(
                !compiled_tight.matched_avoid.contains(d),
                "dropped avoid mod must NOT also appear in matched_avoid: {d}"
            );
        }

        // Partial trim: min_tier=15 (14 chars) leaves 35 chars for avoid tokens -> some kept, some dropped, ZERO overlap.
        let req_partial = WaystoneRegexRequest {
            avoid: vec![
                "penetrate".into(),
                "temporal".into(),
                "elemental weakness".into(),
                "less recovery".into(),
                "burning ground".into(),
                "chilled ground".into(),
                "shocked ground".into(),
            ],
            want: vec![],
            min_tier: Some(15),
            min_rarity: None,
            min_pack_size: None,
            min_revives: None,
            round10: false,
            max_len: 32,
        };
        let compiled_partial = compile_waystone_regex(&cat, &req_partial);
        assert!(compiled_partial.false_positives.is_empty());
        assert!(compiled_partial.length <= 32, "got {}", compiled_partial.regex);
        assert!(!compiled_partial.matched_avoid.is_empty());
        assert!(!compiled_partial.dropped_avoid.is_empty());
        assert!(!compiled_partial.within_budget);
        for d in &compiled_partial.dropped_avoid {
            assert!(
                !compiled_partial.matched_avoid.contains(d),
                "mod cannot be in BOTH matched_avoid and dropped_avoid: {d}"
            );
        }
    }

    #[test]
    fn affix_prefix_is_stripped_and_other_text_survives() {
        assert_eq!(strip_affix_prefix("PREFIX Area has 20% more Rarity"), "Area has 20% more Rarity");
        assert_eq!(strip_affix_prefix("präfix Hexproof"), "präfix Hexproof");
        // Bytes 6 to 8 are inside a character.
        assert_eq!(strip_affix_prefix("abcdeü"), "abcdeü");
        assert_eq!(strip_affix_prefix("abcdefgü more"), "abcdefgü more");
    }

    #[test]
    fn tablet_craft_presets_compile_zero_fp_and_within_250_chars_for_all_8_kinds() {
        let path = repo_data_dir().join("tablets").join("mods.json");
        let cat = TabletCatalog::load(&path).expect("load tablets/mods.json");
        assert_eq!(cat.kinds.len(), 8);

        for &kind in TABLET_CRAFT_KIND_ORDER {
            let preset = default_tablet_craft_preset(kind);
            let prefs: Vec<String> = preset.prefix_stats.iter().map(|s| (*s).to_string()).collect();
            let roll_sufs: Vec<String> = preset
                .roll_suffix_stats
                .iter()
                .map(|s| (*s).to_string())
                .collect();
            let jack_sufs: Vec<String> = preset
                .jackpot_suffix_stats
                .iter()
                .map(|s| (*s).to_string())
                .collect();

            let roll_out = compile_tablet_craft_regex(&cat, kind, &prefs, &roll_sufs, false, 250);
            assert_eq!(
                roll_out.roll_fp, 0,
                "{kind} roll regex had false positives: {}",
                roll_out.roll_regex
            );
            assert_eq!(
                roll_out.combo_fp, 0,
                "{kind} broad combo regex had false positives: {}",
                roll_out.combo_regex
            );
            assert!(
                roll_out.combo_len <= 250,
                "{kind} broad combo exceeded 250 chars ({}): {}",
                roll_out.combo_len,
                roll_out.combo_regex
            );

            let high_out = compile_tablet_craft_regex(&cat, kind, &prefs, &jack_sufs, true, 250);
            assert_eq!(
                high_out.roll_fp, 0,
                "{kind} high-roll suffix regex had false positives: {}",
                high_out.roll_regex
            );
            assert_eq!(
                high_out.combo_fp, 0,
                "{kind} high-roll combo regex had false positives: {}",
                high_out.combo_regex
            );
            assert!(
                high_out.combo_len <= 250,
                "{kind} high-roll combo exceeded 250 chars ({}): {}",
                high_out.combo_len,
                high_out.combo_regex
            );
        }

        let mixed = compile_mixed_tablet_jackpot_regex(&cat);
        assert_eq!(mixed.combo_fp, 0, "mixed combo had FPs: {}", mixed.combo_regex);
        assert!(
            mixed.combo_len <= 250,
            "mixed combo exceeded 250 chars ({}): {}",
            mixed.combo_len,
            mixed.combo_regex
        );

        // Verify ALL 8 4-stage workflows have 0 FP, <=250 chars, AND match PoE2 `VALUE(MIN-MAX)` format!
        for &kind in TABLET_CRAFT_KIND_ORDER {
            let wf = compile_tablet_craft_workflow(&cat, kind);
            assert!(!wf.magic_passes.is_empty(), "{kind} missing magic passes");
            assert!(!wf.rare_passes.is_empty(), "{kind} missing rare passes");
            for p in wf
                .magic_passes
                .iter()
                .chain(wf.rare_passes.iter())
                .chain(wf.chaos_spam_pass.iter())
            {
                assert_eq!(p.fp, 0, "{kind} pass '{}' had FPs: {}", p.label, p.regex);
                assert!(
                    p.len <= 250,
                    "{kind} pass '{}' exceeded 250 chars ({}): {}",
                    p.label,
                    p.len,
                    p.regex
                );
            }
        }

        // Critical PoE2 `VALUE(MIN-MAX)` regression: Ritual Magic MUST match `an additional time` (1 reroll!)
        // and `62(35-70)%` Omens, while REJECTING `40(35-70)%` Omens (must NOT match `70` inside `(35-70)`!).
        let rit = compile_tablet_craft_workflow(&cat, "Ritual Tablet");
        let rit_magic_body = rit.magic_passes[0].regex.trim_matches('"');
        assert!(
            poe2_regex_matches_ascii(
                rit_magic_body,
                "Ritual Altars in Map allow rerolling Favours an additional time"
            ),
            "Ritual Magic must catch 1-reroll (7-10d!): {rit_magic_body}"
        );
        assert!(
            poe2_regex_matches_ascii(
                rit_magic_body,
                "Ritual Favours in Map have 62(35-70)% increased chance to be Omens"
            ),
            "Ritual Magic must match PoE2 advanced range 62(35-70)%: {rit_magic_body}"
        );
        assert!(
            !poe2_regex_matches_ascii(
                rit_magic_body,
                "Ritual Favours in Map have 40(35-70)% increased chance to be Omens"
            ),
            "Ritual Magic must NOT false-positive on 70 inside 40(35-70)%: {rit_magic_body}"
        );

        // Breach Singles must match `2(1-2)` Rare Stabilised and reject `1(1-2)`
        let br = compile_tablet_craft_workflow(&cat, "Breach Tablet");
        let br_body = br.magic_passes[0].regex.trim_matches('"');
        assert!(
            poe2_regex_matches_ascii(
                br_body,
                "Unstable Breaches in Map spawn 2(1-2) additional Rare Monsters when Stabilised"
            ),
            "Breach must match 2(1-2) Rare Stabilised: {br_body}"
        );
        assert!(
            !poe2_regex_matches_ascii(
                br_body,
                "Unstable Breaches in Map spawn 1(1-2) additional Rare Monsters when Stabilised"
            ),
            "Breach must NOT match 1(1-2) Rare Stabilised: {br_body}"
        );
    }
}
