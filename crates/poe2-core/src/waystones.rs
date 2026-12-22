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
                });
            }
        }
        Ok(Self { lines })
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
            for l in m.lines {
                let key_en = mod_key(&l.text);
                let key_de = l.de.as_deref().map(mod_key);
                lines.push(IndexedLine {
                    spec: l,
                    key_en,
                    key_de,
                    tablet: m.tablet.clone(),
                });
            }
        }
        Ok(Self {
            kinds: file.kinds,
            lines,
        })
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
        if t.len() > p.len() && t[..p.len()].eq_ignore_ascii_case(p) {
            return t[p.len()..].trim_start();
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
