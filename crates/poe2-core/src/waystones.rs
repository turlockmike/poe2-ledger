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
