//! Reading the notable stats out of one Trade2 listing.

/// Strip PoE2 1.0 Trade2 inline bracket markup (`[Tag|Label]` -> `Label`, `[Label]` -> `Label`).
pub fn strip_poe2_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find(']') {
            let inside = &after[..close];
            if let Some(bar) = inside.rfind('|') {
                out.push_str(&inside[bar + 1..]);
            } else {
                out.push_str(inside);
            }
            rest = &after[close + 1..];
        } else {
            out.push('[');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn mod_notability_priority(clean_mod: &str) -> u8 {
    let low = clean_mod.to_ascii_lowercase();
    if low.contains("to level of all") {
        0
    } else if low.contains("increased movement speed")
        || low.contains("more spell damage")
        || (low.contains("to spirit") && !low.contains("increased"))
    {
        1
    } else if low.contains("minions have")
        || low.contains("minions deal")
        || low.contains("cast speed")
        || low.contains("mana cost efficiency")
        || low.contains("attack speed")
        || low.contains("armour also applies to elemental damage")
        || low.contains("increased spell damage")
        || low.contains("elemental damage with attacks")
    {
        2
    } else if low.contains("chaos resistance")
        || low.contains("all elemental resistances")
        || low.contains("rarity of items found")
        || low.contains("critical")
    {
        3
    } else if low.contains("fire resistance")
        || low.contains("cold resistance")
        || low.contains("lightning resistance")
        || low.contains("to intelligence")
        || low.contains("to dexterity")
        || low.contains("to strength")
        || low.contains("to all attributes")
    {
        4
    } else if low.contains("to maximum life") || low.contains("to maximum mana") {
        5
    } else {
        6
    }
}

fn compact_mod_snippet(clean_mod: &str) -> String {
    let trimmed = clean_mod.trim();
    if trimmed.chars().count() <= 44 {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(41).collect();
        format!("{head}...")
    }
}

/// Extract clean `key_stats` directly from GGG Trade2 `item.extended` (`es`/`ev`/`ar`/`dps`/`pdps`)
/// and top 2–3 notable explicit/desecrated/crafted/fractured mods with `[Tag|Label]` stripped.
pub fn extract_listing_key_stats(item: &serde_json::Value, ilvl: u8) -> String {
    let mut stat_bits: Vec<String> = Vec::new();
    let mut got_es = false;
    let mut got_ev = false;
    let mut got_ar = false;
    let mut got_dps = false;

    if let Some(ext) = item.get("extended") {
        for (key, abbr, flag) in [
            ("es", "ES", &mut got_es),
            ("ev", "EV", &mut got_ev),
            ("ar", "AR", &mut got_ar),
        ] {
            if let Some(v) = ext.get(key).and_then(|v| v.as_f64())
                && v > 0.0
            {
                stat_bits.push(format!("{} {abbr}", v.round() as i64));
                *flag = true;
            }
        }
        if let Some(dps) = ext.get("dps").and_then(|v| v.as_f64())
            && dps > 0.0
        {
            let pdps = ext.get("pdps").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if pdps > 0.0 && (dps - pdps).abs() > 1.0 {
                stat_bits.push(format!(
                    "{} DPS ({} pDPS)",
                    dps.round() as i64,
                    pdps.round() as i64
                ));
            } else {
                stat_bits.push(format!("{} DPS", dps.round() as i64));
            }
            got_dps = true;
        }
    }

    // Fallback to `properties` with PoE2 1.0 `[Tag|Label]` markup stripped when `extended` lacks defences
    if (!got_es || !got_ev || !got_ar)
        && let Some(props) = item.get("properties").and_then(|v| v.as_array())
    {
        for p in props {
            let raw_name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let pname = strip_poe2_markup(raw_name);
            let pname_t = pname.trim();
            let abbr = match pname_t {
                "Energy Shield" if !got_es => {
                    got_es = true;
                    Some("ES")
                }
                "Evasion Rating" if !got_ev => {
                    got_ev = true;
                    Some("EV")
                }
                "Armour" if !got_ar => {
                    got_ar = true;
                    Some("AR")
                }
                _ => None,
            };
            if let Some(abbr) = abbr
                && let Some(val) = p
                    .get("values")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_str())
            {
                stat_bits.push(format!("{val} {abbr}"));
            }
        }
    }
    let _ = got_dps;

    if ilvl > 0 {
        stat_bits.push(format!("i{ilvl}"));
    }

    // Include top 3 notable explicit/desecrated/crafted/fractured mods (markup stripped)
    let mut notable: Vec<(u8, usize, String)> = Vec::new();
    let mut seq = 0usize;
    for (field, tag) in [
        ("desecratedMods", Some("desec")),
        ("fracturedMods", Some("frac")),
        ("craftedMods", Some("craft")),
        ("explicitMods", None),
    ] {
        if let Some(arr) = item.get(field).and_then(|v| v.as_array()) {
            for mv in arr {
                let raw_opt = mv
                    .as_str()
                    .or_else(|| mv.get("description").and_then(|d| d.as_str()));
                if let Some(raw) = raw_opt {
                    let clean = strip_poe2_markup(raw).replace('\n', " / ");
                    let clean_t = clean.trim();
                    if clean_t.is_empty() {
                        continue;
                    }
                    let low = clean_t.to_ascii_lowercase();
                    // Skip pure local ES/EV/AR lines already summarized by extended defences
                    if (got_es || got_ev || got_ar)
                        && (low.contains("increased energy shield")
                            || low.contains("to maximum energy shield")
                            || low.contains("increased evasion")
                            || low.contains("to evasion rating")
                            || low.contains("increased armour")
                            || low.contains("to armour"))
                        && !low.contains("minions")
                        && !low.contains("life")
                        && !low.contains("mana")
                    {
                        continue;
                    }
                    let prio = mod_notability_priority(clean_t);
                    let snip = compact_mod_snippet(clean_t);
                    let decorated = match tag {
                        Some(t) => format!("{snip} ({t})"),
                        None => snip,
                    };
                    notable.push((prio, seq, decorated));
                    seq += 1;
                }
            }
        }
    }
    notable.sort_by_key(|&(prio, idx, _)| (prio, idx));
    for (_, _, mod_txt) in notable.into_iter().take(3) {
        stat_bits.push(mod_txt);
    }

    stat_bits.join(" · ")
}

/// Extract parsed defences, sockets, quality, explicit/desecrated/fractured/crafted modifiers,
/// and implicit modifiers directly from a GGG Trade2 `item` JSON object (with `[Tag|Label]`
/// markup stripped) for Item-vs-Comp dominance reconciliation (`k82`).
#[allow(clippy::type_complexity)]
pub fn extract_listing_parsed_fields(
    item: &serde_json::Value,
) -> (i32, i32, i32, f64, u8, u8, Vec<String>, Vec<String>) {
    let mut es = 0i32;
    let mut ev = 0i32;
    let mut ar = 0i32;
    let mut total_dps = 0.0f64;
    let mut quality = 0u8;

    if let Some(ext) = item.get("extended") {
        if let Some(v) = ext.get("es").and_then(|v| v.as_f64())
            && v > 0.0
        {
            es = v.round() as i32;
        }
        if let Some(v) = ext.get("ev").and_then(|v| v.as_f64())
            && v > 0.0
        {
            ev = v.round() as i32;
        }
        if let Some(v) = ext.get("ar").and_then(|v| v.as_f64())
            && v > 0.0
        {
            ar = v.round() as i32;
        }
        if let Some(v) = ext.get("dps").and_then(|v| v.as_f64())
            && v > 0.0
        {
            total_dps = v;
        }
    }

    if let Some(props) = item.get("properties").and_then(|v| v.as_array()) {
        for p in props {
            let raw_name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let pname = strip_poe2_markup(raw_name);
            let pname_t = pname.trim();
            let first_val = p
                .get("values")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let digits: String = first_val
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let parsed_num = digits.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
            if let Some(v) = parsed_num {
                if pname_t == "Energy Shield" && es == 0 {
                    es = v.round() as i32;
                } else if pname_t == "Evasion Rating" && ev == 0 {
                    ev = v.round() as i32;
                } else if pname_t == "Armour" && ar == 0 {
                    ar = v.round() as i32;
                } else if pname_t.starts_with("Quality") && quality == 0 {
                    quality = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    let sockets = item
        .get("sockets")
        .and_then(|v| v.as_array())
        .map_or(0u8, |arr| arr.len().min(255) as u8);

    let mut mods: Vec<String> = Vec::new();
    for field in [
        "fracturedMods",
        "desecratedMods",
        "craftedMods",
        "explicitMods",
    ] {
        if let Some(arr) = item.get(field).and_then(|v| v.as_array()) {
            for mv in arr {
                let raw_opt = mv
                    .as_str()
                    .or_else(|| mv.get("description").and_then(|d| d.as_str()));
                if let Some(raw) = raw_opt {
                    let clean = strip_poe2_markup(raw).replace('\n', " + ");
                    let clean_t = clean.trim();
                    if !clean_t.is_empty() {
                        mods.push(clean_t.to_string());
                    }
                }
            }
        }
    }

    let mut implicits: Vec<String> = Vec::new();
    if let Some(arr) = item.get("implicitMods").and_then(|v| v.as_array()) {
        for mv in arr {
            let raw_opt = mv
                .as_str()
                .or_else(|| mv.get("description").and_then(|d| d.as_str()));
            if let Some(raw) = raw_opt {
                let clean = strip_poe2_markup(raw).replace('\n', " + ");
                let clean_t = clean.trim();
                if !clean_t.is_empty() {
                    implicits.push(clean_t.to_string());
                }
            }
        }
    }

    (es, ev, ar, total_dps, sockets, quality, mods, implicits)
}
