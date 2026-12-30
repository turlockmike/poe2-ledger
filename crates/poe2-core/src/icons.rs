//! Official PoE2 currency, omen, essence, bone, rune, and orb icon resolver
//! backed by `data/catalog/catalog.json` + `data/catalog/images/*.webp`.
//!
//! Pure Rust, zero UI/OS coupling: resolves normalized item names and crafting
//! move descriptions to local `.webp` paths for both GPUI (`gpui::img`) and
//! Direct2D (`ID2D1Bitmap1` cache in `poe2-win`).

use crate::models::Catalog;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Normalized name -> local `.webp` icon path index loaded from `data/catalog/catalog.json`.
#[derive(Debug, Clone, Default)]
pub struct IconCatalog {
    catalog_dir: PathBuf,
    by_key: HashMap<String, PathBuf>,
}

/// Normalize a PoE2 item / currency name into a lookup key:
/// lowercase ASCII alphanumeric tokens separated by single spaces, stripping apostrophes/punctuation.
pub fn normalize_icon_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        } else if ch == '\'' || ch == '’' {
            // Strip apostrophes ("Blacksmith's" -> "blacksmiths") so both with/without match.
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Common crafting abbreviations and shorthand aliases -> canonical PoE2 catalog `nameEn`.
fn alias_canonical(norm_key: &str) -> Option<&'static str> {
    match norm_key {
        "div" | "divine" | "d" => Some("Divine Orb"),
        "chaos" | "c" => Some("Chaos Orb"),
        "greater chaos" | "gchaos" => Some("Greater Chaos Orb"),
        "perfect chaos" | "pchaos" => Some("Perfect Chaos Orb"),
        "exalt" | "exalted" | "ex" => Some("Exalted Orb"),
        "greater exalt" | "greater exalted" | "gexalt" => Some("Greater Exalted Orb"),
        "perfect exalt" | "perfect exalted" | "pexalt" => Some("Perfect Exalted Orb"),
        "annul" | "annulment" => Some("Orb of Annulment"),
        "regal" => Some("Regal Orb"),
        "greater regal" => Some("Greater Regal Orb"),
        "perfect regal" => Some("Perfect Regal Orb"),
        "transmute" | "transmutation" => Some("Orb of Transmutation"),
        "greater transmute" | "greater transmutation" => Some("Greater Orb of Transmutation"),
        "perfect transmute" | "perfect transmutation" => Some("Perfect Orb of Transmutation"),
        "augment" | "augmentation" => Some("Orb of Augmentation"),
        "greater augment" | "greater augmentation" => Some("Greater Orb of Augmentation"),
        "perfect augment" | "perfect augmentation" => Some("Perfect Orb of Augmentation"),
        "alchemy" | "alch" => Some("Orb of Alchemy"),
        "vaal" => Some("Vaal Orb"),
        "chance" => Some("Orb of Chance"),
        "mirror" => Some("Mirror of Kalandra"),
        "artificer" | "artificers" => Some("Artificer's Orb"),
        "scrap" | "armourers scrap" => Some("Armourer's Scrap"),
        "whetstone" | "blacksmiths whetstone" => Some("Blacksmith's Whetstone"),
        "etcher" | "arcanists etcher" => Some("Arcanist's Etcher"),
        "rib" | "desecrate rib" => Some("Preserved Rib"),
        "jawbone" | "desecrate jawbone" => Some("Preserved Jawbone"),
        "collarbone" | "desecrate collarbone" => Some("Preserved Collarbone"),
        "cranium" | "preserved cranium" => Some("Preserved Cranium"),
        "ancient rib" => Some("Ancient Rib"),
        "ancient jawbone" => Some("Ancient Jawbone"),
        "ancient collarbone" => Some("Ancient Collarbone"),
        "gnawed rib" => Some("Gnawed Rib"),
        "gnawed jawbone" => Some("Gnawed Jawbone"),
        "gnawed collarbone" => Some("Gnawed Collarbone"),
        "crimson leather" => Some("Sanguar Thread"),
        "crimson copper" => Some("Sanguar Resin"),
        "crimson silver" => Some("Sanguar Oil"),
        "essence of the sanguar" | "sanguar essence" => Some("Essence of the Sanguar"),
        "bloodbound essence" => Some("Bloodbound Essence"),
        "bat idol" => Some("Bat Idol"),
        "blazing flux" => Some("Blazing Flux"),
        "chilling flux" => Some("Chilling Flux"),
        "crackling flux" => Some("Crackling Flux"),
        "void flux" => Some("Void Flux"),
        "whittling" => Some("Omen of Whittling"),
        "dextral crystallisation" | "dextral crystallization" | "dextral" => {
            Some("Omen of Dextral Crystallisation")
        }
        "sinistral crystallisation" | "sinistral crystallization" | "sinistral" => {
            Some("Omen of Sinistral Crystallisation")
        }
        "dextral erasure" => Some("Omen of Dextral Erasure"),
        "sinistral erasure" => Some("Omen of Sinistral Erasure"),
        "dextral annulment" => Some("Omen of Dextral Annulment"),
        "sinistral annulment" => Some("Omen of Sinistral Annulment"),
        "dextral exaltation" => Some("Omen of Dextral Exaltation"),
        "sinistral exaltation" => Some("Omen of Sinistral Exaltation"),
        "dextral necromancy" => Some("Omen of Dextral Necromancy"),
        "sinistral necromancy" => Some("Omen of Sinistral Necromancy"),
        "greater exaltation" => Some("Omen of Greater Exaltation"),
        "catalysing exaltation" | "catalyzing exaltation" => {
            Some("Omen of Catalysing Exaltation")
        }
        "homogenising exaltation" | "homogenizing exaltation" => {
            Some("Omen of Homogenising Exaltation")
        }
        "abyssal echoes" => Some("Omen of Abyssal Echoes"),
        "omen of the liege" | "liege" => Some("Omen of the Liege"),
        "omen of the sovereign" | "sovereign" => Some("Omen of the Sovereign"),
        "omen of the blackblooded" | "blackblooded" => Some("Omen of the Blackblooded"),
        "omen of light" | "light" => Some("Omen of Light"),
        "iron rune" | "ironrune" => Some("Iron Rune"),
        "greater iron rune" => Some("Greater Iron Rune"),
        "perfect iron rune" => Some("Perfect Iron Rune"),
        _ => None,
    }
}

impl IconCatalog {
    /// Load `catalog.json` from `<data_dir>/catalog/catalog.json`.
    pub fn load_from_data_dir(data_dir: &Path) -> Option<Self> {
        let catalog_dir = data_dir.join("catalog");
        let catalog_json = catalog_dir.join("catalog.json");
        if !catalog_json.is_file() {
            return None;
        }
        let catalog = Catalog::load(&catalog_json).ok()?;
        let mut by_key = HashMap::with_capacity(catalog.items.len() * 2);
        for item in catalog.items {
            let img_path = catalog_dir.join(&item.image);
            if !img_path.is_file() {
                continue;
            }
            let name_key = normalize_icon_key(&item.name_en);
            if !name_key.is_empty() {
                by_key.entry(name_key).or_insert_with(|| img_path.clone());
            }
            let id_key = normalize_icon_key(&item.id);
            if !id_key.is_empty() {
                by_key.entry(id_key).or_insert(img_path);
            }
        }
        Some(Self {
            catalog_dir,
            by_key,
        })
    }

    /// Number of indexed icon keys.
    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    pub fn catalog_dir(&self) -> &Path {
        &self.catalog_dir
    }

    /// Resolve a currency, omen, essence, bone, rune, or orb name to its `.webp` path.
    pub fn resolve(&self, name: &str) -> Option<PathBuf> {
        let stripped = strip_qty_prefix(name);
        let key = normalize_icon_key(stripped);
        if key.is_empty() {
            return None;
        }
        if let Some(p) = self.by_key.get(&key) {
            return Some(p.clone());
        }
        if let Some(canon) = alias_canonical(&key) {
            let ck = normalize_icon_key(canon);
            if let Some(p) = self.by_key.get(&ck) {
                return Some(p.clone());
            }
        }
        // Try prefixing "omen of " if it looks like a bare omen name
        if !key.starts_with("omen of ") {
            let with_omen = format!("omen of {key}");
            if let Some(p) = self.by_key.get(&with_omen) {
                return Some(p.clone());
            }
        }
        // Try suffixing " orb" for bare orb names
        if !key.ends_with(" orb") {
            let with_orb = format!("{key} orb");
            if let Some(p) = self.by_key.get(&with_orb) {
                return Some(p.clone());
            }
        }
        None
    }

    /// Resolve `(omen_icon_path, currency_icon_path)` for a solver crafting move.
    pub fn resolve_move_icons(
        &self,
        action: &str,
        short_name: &str,
        kind: &str,
    ) -> (Option<PathBuf>, Option<PathBuf>) {
        let (omen_name, curr_name) = resolve_move_icon_names(action, short_name, kind);
        let omen_path = omen_name.as_deref().and_then(|n| self.resolve(n));
        let curr_path = curr_name.as_deref().and_then(|n| self.resolve(n));
        (omen_path, curr_path)
    }

    /// Resolve ALL stacked `(omen_icon_paths, currency_icon_path)` for a solver crafting move.
    pub fn resolve_move_icon_paths(
        &self,
        action: &str,
        short_name: &str,
        kind: &str,
    ) -> (Vec<PathBuf>, Option<PathBuf>) {
        let (omen_names, curr_name) = resolve_move_icon_stack(action, short_name, kind);
        let omen_paths = omen_names
            .iter()
            .filter_map(|n| self.resolve(n))
            .collect();
        let curr_path = curr_name.as_deref().and_then(|n| self.resolve(n));
        (omen_paths, curr_path)
    }
}

/// Strip leading quantity prefixes like `"2x "` or `"2× "` so stacked Forgemark / Exalt
/// names resolve cleanly to their underlying PoE2 item icon.
fn strip_qty_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    for pfx in ["2x ", "2X ", "2× ", "3x ", "3X ", "3× "] {
        if let Some(rest) = trimmed.strip_prefix(pfx) {
            return rest.trim();
        }
    }
    trimmed
}

/// Pure string heuristic mapping a crafting solver move (`action`, `short_name`, `kind`)
/// into canonical `(omen_names, currency_name)` pairs for multi-omen icon stack lookup.
pub fn resolve_move_icon_stack(
    action: &str,
    short_name: &str,
    kind: &str,
) -> (Vec<String>, Option<String>) {
    let combined = format!("{action} | {short_name}");
    let low = combined.to_ascii_lowercase();
    let kind_low = kind.to_ascii_lowercase();

    if kind_low == "stop" || action.eq_ignore_ascii_case("stop") || low.contains("sell as-is") {
        return (Vec::new(), Some("Divine Orb".to_string()));
    }
    if low.contains("vendor for gold") {
        return (Vec::new(), Some("Chaos Orb".to_string()));
    }

    // 1. Detect ALL stacked Omen components (in order, deduplicated)
    let mut omens: Vec<String> = Vec::new();
    let mut push_omen = |name: &str| {
        if !omens.iter().any(|existing| existing == name) {
            omens.push(name.to_string());
        }
    };

    if low.contains("whittling") {
        push_omen("Omen of Whittling");
    }
    if low.contains("dextral crystallisation") || low.contains("dextral crystallization") {
        push_omen("Omen of Dextral Crystallisation");
    }
    if low.contains("sinistral crystallisation") || low.contains("sinistral crystallization") {
        push_omen("Omen of Sinistral Crystallisation");
    }
    if low.contains("dextral erasure") {
        push_omen("Omen of Dextral Erasure");
    }
    if low.contains("sinistral erasure") {
        push_omen("Omen of Sinistral Erasure");
    }
    if low.contains("dextral annulment") || low.contains("dextral annul") {
        push_omen("Omen of Dextral Annulment");
    }
    if low.contains("sinistral annulment") || low.contains("sinistral annul") {
        push_omen("Omen of Sinistral Annulment");
    }
    if low.contains("dextral exaltation") || low.contains("dextral exalt") {
        push_omen("Omen of Dextral Exaltation");
    }
    if low.contains("sinistral exaltation") || low.contains("sinistral exalt") {
        push_omen("Omen of Sinistral Exaltation");
    }
    if low.contains("catalysing")
        || low.contains("catalyzing")
        || kind_low == "catalyse_p"
        || kind_low == "catalyse_s"
    {
        push_omen("Omen of Catalysing Exaltation");
    }
    if low.contains("greater exaltation")
        || low.contains("gr. exaltation")
        || kind_low == "exalt_p2"
        || kind_low == "exalt_s2"
        || low.contains("2× greater exalt")
        || low.contains("2× perfect exalt")
        || low.contains("2x greater exalt")
        || low.contains("2x perfect exalt")
    {
        push_omen("Omen of Greater Exaltation");
    }
    if low.contains("homogenising") || low.contains("homogenizing") {
        push_omen("Omen of Homogenising Exaltation");
    }
    if low.contains("dextral necromancy") || low.contains("dextral necro") || low.contains("d.necro") {
        push_omen("Omen of Dextral Necromancy");
    }
    if low.contains("sinistral necromancy")
        || low.contains("sinistral necro")
        || low.contains("s.necro")
    {
        push_omen("Omen of Sinistral Necromancy");
    }
    if low.contains("omen of the liege")
        || (low.contains("liege")
            && (kind_low == "lord_desec"
                || kind_low.starts_with("essence_desec_cycle")
                || low.contains("desecrat")
                || low.contains("amanamu")
                || low.contains("omen")))
    {
        push_omen("Omen of the Liege");
    }
    if low.contains("omen of the sovereign")
        || (low.contains("sovereign")
            && !low.contains("sovereign iron")
            && !low.contains("sovereign alloy")
            && (kind_low == "lord_desec"
                || kind_low.starts_with("essence_desec_cycle")
                || low.contains("desecrat")
                || low.contains("ulaman")
                || low.contains("omen")))
    {
        push_omen("Omen of the Sovereign");
    }
    if low.contains("omen of the blackblooded") || low.contains("blackblooded") {
        push_omen("Omen of the Blackblooded");
    }
    if low.contains("abyssal echoes") || kind_low == "unveil_echo" {
        push_omen("Omen of Abyssal Echoes");
    }
    if low.contains("omen of light") || kind_low == "omen_light" {
        push_omen("Omen of Light");
    }

    // 2. Detect Currency / Essence / Alloy / Forgemark / Bone / Flux / Orb component
    let has_greater_exalt_orb = low.contains("greater exalted")
        || low.matches("greater exalt").count() > low.matches("greater exaltation").count()
        || low.matches("gr. exalt").count() > low.matches("gr. exaltation").count();

    let currency = if kind_low == "finish_catalyse" || kind_low == "catalyse" {
        extract_catalyst_name(&combined)
    } else if let Some(ess_idx) = low.find("perfect essence of ") {
        let tail = &combined[ess_idx..];
        Some(extract_item_phrase(tail))
    } else if let Some(ess_idx) = low.find("greater essence of ") {
        let tail = &combined[ess_idx..];
        Some(extract_item_phrase(tail))
    } else if let Some(ess_idx) = low.find("essence of ") {
        let tail = &combined[ess_idx..];
        Some(extract_item_phrase(tail))
    } else if low.contains("bloodbound essence") {
        Some("Bloodbound Essence".to_string())
    } else if low.contains("bat idol") {
        Some("Bat Idol".to_string())
    } else if low.contains("runebinder's alloy") {
        Some("The Runebinder's Alloy".to_string())
    } else if low.contains("runefather's alloy") {
        Some("The Runefather's Alloy".to_string())
    } else if low.contains("adaptive alloy") {
        Some("Adaptive Alloy".to_string())
    } else if low.contains("celestial alloy") {
        Some("Celestial Alloy".to_string())
    } else if low.contains("cyclonic alloy") {
        Some("Cyclonic Alloy".to_string())
    } else if low.contains("expansive alloy") {
        Some("Expansive Alloy".to_string())
    } else if low.contains("mystic alloy") {
        Some("Mystic Alloy".to_string())
    } else if low.contains("prismatic alloy") {
        Some("Prismatic Alloy".to_string())
    } else if low.contains("protective alloy") {
        Some("Protective Alloy".to_string())
    } else if low.contains("runic alloy") {
        Some("Runic Alloy".to_string())
    } else if low.contains("sovereign alloy") {
        Some("Sovereign Alloy".to_string())
    } else if low.contains("swift alloy") {
        Some("Swift Alloy".to_string())
    } else if low.contains("transcendent alloy") {
        Some("Transcendent Alloy".to_string())
    } else if low.contains("incurable hide") {
        Some("Incurable Hide".to_string())
    } else if low.contains("undying hide") {
        Some("Undying Hide".to_string())
    } else if low.contains("scarlet hide") {
        Some("Scarlet Hide".to_string())
    } else if low.contains("sanguine iron") {
        Some("Sanguine Iron".to_string())
    } else if low.contains("sovereign iron") {
        Some("Sovereign Iron".to_string())
    } else if low.contains("crimson iron") {
        Some("Crimson Iron".to_string())
    } else if low.contains("auric gold") {
        Some("Auric Gold".to_string())
    } else if low.contains("eternal gold") {
        Some("Eternal Gold".to_string())
    } else if low.contains("vermilion gold") {
        Some("Vermilion Gold".to_string())
    } else if low.contains("raw bloodstone") {
        Some("Raw Bloodstone".to_string())
    } else if low.contains("sanguar thread") || low.contains("crimson leather") {
        Some("Sanguar Thread".to_string())
    } else if low.contains("sanguar resin") || low.contains("crimson copper") {
        Some("Sanguar Resin".to_string())
    } else if low.contains("sanguar oil") || low.contains("crimson silver") {
        Some("Sanguar Oil".to_string())
    } else if low.contains("bloodvial of eldra") {
        Some("Bloodvial of Eldra".to_string())
    } else if low.contains("bloodvial of komaki") {
        Some("Bloodvial of Komaki".to_string())
    } else if low.contains("bloodvial of rithva") {
        Some("Bloodvial of Rithva".to_string())
    } else if low.contains("bloodvial of sevira") {
        Some("Bloodvial of Sevira".to_string())
    } else if low.contains("ancient rib") {
        Some("Ancient Rib".to_string())
    } else if low.contains("ancient jawbone") {
        Some("Ancient Jawbone".to_string())
    } else if low.contains("ancient collarbone") {
        Some("Ancient Collarbone".to_string())
    } else if low.contains("gnawed rib") {
        Some("Gnawed Rib".to_string())
    } else if low.contains("gnawed jawbone") {
        Some("Gnawed Jawbone".to_string())
    } else if low.contains("gnawed collarbone") {
        Some("Gnawed Collarbone".to_string())
    } else if low.contains("preserved cranium") || low.contains("cranium") {
        Some("Preserved Cranium".to_string())
    } else if low.contains("preserved rib") || (low.contains("desecrat") && low.contains("rib")) {
        Some("Preserved Rib".to_string())
    } else if low.contains("preserved jawbone") || low.contains("jawbone") {
        Some("Preserved Jawbone".to_string())
    } else if low.contains("preserved collarbone") || low.contains("collarbone") {
        Some("Preserved Collarbone".to_string())
    } else if low.contains("reveal bloodmark")
        || (low.contains("bloodmark") && !low.contains("reveal forgemark"))
    {
        if low.contains("rithva") {
            Some("Bloodvial of Rithva".to_string())
        } else if low.contains("sevira") {
            Some("Bloodvial of Sevira".to_string())
        } else if low.contains("komaki") {
            Some("Bloodvial of Komaki".to_string())
        } else {
            Some("Bloodvial of Eldra".to_string())
        }
    } else if kind_low == "unveil_fm" || low.contains("reveal forgemark") {
        Some("Incurable Hide".to_string())
    } else if kind_low == "unveil_echo"
        || kind_low == "unveil_no_echo"
        || low.contains("desecrat")
        || low.contains("unveil")
    {
        Some("Preserved Rib".to_string())
    } else if low.contains("void flux") {
        Some("Void Flux".to_string())
    } else if low.contains("blazing flux") {
        Some("Blazing Flux".to_string())
    } else if low.contains("chilling flux") {
        Some("Chilling Flux".to_string())
    } else if low.contains("crackling flux") {
        Some("Crackling Flux".to_string())
    } else if low.contains("fracturing orb") || kind_low == "fracture" {
        Some("Fracturing Orb".to_string())
    } else if low.contains("perfect chaos") {
        Some("Perfect Chaos Orb".to_string())
    } else if low.contains("greater chaos") {
        Some("Greater Chaos Orb".to_string())
    } else if low.contains("chaos") || low.contains("whittling") || low.contains("erasure") {
        Some("Chaos Orb".to_string())
    } else if low.contains("perfect exalt") || low.contains("perf. exalt") {
        Some("Perfect Exalted Orb".to_string())
    } else if has_greater_exalt_orb {
        Some("Greater Exalted Orb".to_string())
    } else if low.contains("exalt") {
        Some("Exalted Orb".to_string())
    } else if low.contains("annul") {
        Some("Orb of Annulment".to_string())
    } else if low.contains("perfect regal") {
        Some("Perfect Regal Orb".to_string())
    } else if low.contains("greater regal") {
        Some("Greater Regal Orb".to_string())
    } else if low.contains("regal") {
        Some("Regal Orb".to_string())
    } else if low.contains("perfect orb of transmutation")
        || low.contains("perfect transmute")
        || low.contains("perfect transmutation")
        || low.contains("perf. transmute")
    {
        Some("Perfect Orb of Transmutation".to_string())
    } else if low.contains("greater orb of transmutation")
        || low.contains("greater transmute")
        || low.contains("greater transmutation")
        || low.contains("gr. transmute")
    {
        Some("Greater Orb of Transmutation".to_string())
    } else if low.contains("transmut") {
        Some("Orb of Transmutation".to_string())
    } else if low.contains("perfect orb of augmentation")
        || low.contains("perfect augment")
        || low.contains("perfect augmentation")
        || low.contains("perf. aug")
    {
        Some("Perfect Orb of Augmentation".to_string())
    } else if low.contains("greater orb of augmentation")
        || low.contains("greater augment")
        || low.contains("greater augmentation")
        || low.contains("gr. aug")
    {
        Some("Greater Orb of Augmentation".to_string())
    } else if low.contains("augment") {
        Some("Orb of Augmentation".to_string())
    } else if low.contains("alchemy") || low.contains("alch") {
        Some("Orb of Alchemy".to_string())
    } else if kind_low == "mdp_restart_3to1"
        || low.contains("3-to-1 reforge")
        || low.contains("3:1 reforge")
    {
        Some("Chaos Orb".to_string())
    } else if low.contains("vaal") || low.contains("corrupt") {
        Some("Vaal Orb".to_string())
    } else if low.contains("divine") {
        Some("Divine Orb".to_string())
    } else if low.contains("perfect iron rune") || low.contains("perf. iron") {
        Some("Perfect Iron Rune".to_string())
    } else if low.contains("greater iron rune") {
        Some("Greater Iron Rune".to_string())
    } else if low.contains("iron rune") {
        Some("Iron Rune".to_string())
    } else if let Some(cat_name) = extract_catalyst_name(&combined) {
        Some(cat_name)
    } else {
        // Fallback: try short_name directly (stripping leading "2x " / "2× ")
        let trimmed = strip_qty_prefix(short_name);
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    };

    // 3. When Omen of Catalysing Exaltation is active alongside an Exalted Orb (not a pure
    //    `finish_catalyse` move), include the required `<Name> Catalyst` in the pedestal stack.
    //    Insert at index 0 when `< 3` omens are active (chronological craft order: Catalyst ->
    //    Catalysing -> Greater Exaltation -> Exalt); append when 3 required omens are already
    //    present so a 3-slot pedestal never drops a required Omen.
    let has_catalysing_omen = omens
        .iter()
        .any(|o| o == "Omen of Catalysing Exaltation");
    let curr_is_catalyst = currency
        .as_deref()
        .is_some_and(|c| c.to_ascii_lowercase().ends_with(" catalyst"));
    if has_catalysing_omen
        && !curr_is_catalyst
        && let Some(cat_name) = extract_catalyst_name(&combined)
        && !omens.iter().any(|existing| existing == &cat_name)
    {
        if omens.len() < 3 {
            omens.insert(0, cat_name);
        } else {
            omens.push(cat_name);
        }
    }

    (omens, currency)
}

/// Pure string heuristic mapping a crafting solver move (`action`, `short_name`, `kind`)
/// into canonical `(omen_name, currency_name)` pairs for icon lookup.
pub fn resolve_move_icon_names(
    action: &str,
    short_name: &str,
    kind: &str,
) -> (Option<String>, Option<String>) {
    let (omens, currency) = resolve_move_icon_stack(action, short_name, kind);
    (omens.into_iter().next(), currency)
}

fn extract_item_phrase(tail: &str) -> String {
    let mut out = String::new();
    for (idx, ch) in tail.char_indices() {
        if tail[idx..].starts_with("->")
            || matches!(ch, '(' | ')' | '+' | '·' | '|' | '[' | ']' | ',' | '—' | '→')
        {
            break;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

/// Extract the canonical `"<Name> Catalyst"` (or `"Refined <Name> Catalyst"`) token dynamically
/// from an action/short_name string so all 13 PoE2 1.0 catalysts resolve cleanly without suffixes
/// like `"Q40%"` leaking into the catalog lookup.
fn extract_catalyst_name(raw: &str) -> Option<String> {
    let low = raw.to_ascii_lowercase();
    let cat_pos = low.find(" catalyst")?;
    let trimmed = raw[..cat_pos].trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let word_start = trimmed
        .char_indices()
        .rfind(|&(_, c)| !c.is_ascii_alphanumeric() && !matches!(c, '\'' | '’' | '-'))
        .map_or(0, |(idx, c)| idx + c.len_utf8());
    let prefix = trimmed[word_start..].trim();
    if prefix.is_empty() {
        return None;
    }
    let before_prefix = trimmed[..word_start].trim_end();
    let is_refined = before_prefix
        .rsplit(|c: char| !c.is_ascii_alphabetic())
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("refined"));
    if is_refined {
        Some(format!("Refined {prefix} Catalyst"))
    } else {
        Some(format!("{prefix} Catalyst"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_icon_key_strips_punctuation_and_lowercases() {
        assert_eq!(normalize_icon_key("Artificer's Orb"), "artificers orb");
        assert_eq!(
            normalize_icon_key("  Omen of Dextral Crystallisation  "),
            "omen of dextral crystallisation"
        );
        assert_eq!(normalize_icon_key("Preserved_Rib"), "preserved rib");
    }

    #[test]
    fn resolve_move_icon_names_extracts_omen_and_currency() {
        let (o1, c1) = resolve_move_icon_names(
            "Omen of Whittling + Chaos Orb",
            "Whittling + Chaos",
            "chaos",
        );
        assert_eq!(o1.as_deref(), Some("Omen of Whittling"));
        assert_eq!(c1.as_deref(), Some("Chaos Orb"));

        let (o2, c2) = resolve_move_icon_names(
            "Omen of Dextral Crystallisation + Perfect Essence of Haste",
            "Dextral + Perfect Essence of Haste",
            "essence",
        );
        assert_eq!(o2.as_deref(), Some("Omen of Dextral Crystallisation"));
        assert_eq!(c2.as_deref(), Some("Perfect Essence of Haste"));

        let (o3, c3) = resolve_move_icon_names("Desecrate (Preserved Rib)", "Preserved Rib", "desecrate");
        assert_eq!(o3, None);
        assert_eq!(c3.as_deref(), Some("Preserved Rib"));

        let (o4, c4) = resolve_move_icon_names("STOP", "Sell As-Is", "stop");
        assert_eq!(o4, None);
        assert_eq!(c4.as_deref(), Some("Divine Orb"));
    }

    #[test]
    fn icon_catalog_resolves_shipped_poe2_currencies_and_omens() {
        let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data");
        let cat = IconCatalog::load_from_data_dir(&data_dir)
            .expect("shipped data/catalog/catalog.json should load");
        assert!(cat.len() > 100, "expected >100 catalog icons, got {}", cat.len());

        for name in [
            "Divine Orb",
            "Chaos Orb",
            "Exalted Orb",
            "Greater Exalted Orb",
            "Orb of Annulment",
            "Preserved Rib",
            "Preserved Cranium",
            "Gnawed Rib",
            "Gnawed Collarbone",
            "Gnawed Jawbone",
            "Omen of Whittling",
            "Omen of Dextral Crystallisation",
            "Omen of Dextral Erasure",
            "Omen of the Liege",
            "Omen of the Sovereign",
            "Omen of the Blackblooded",
            "Incurable Hide",
            "Undying Hide",
            "Scarlet Hide",
            "Sanguine Iron",
            "Sovereign Iron",
            "Crimson Iron",
            "Auric Gold",
            "Eternal Gold",
            "Vermilion Gold",
            "Raw Bloodstone",
            "Sanguar Thread",
            "Sanguar Resin",
            "Sanguar Oil",
            "Blazing Flux",
            "Chilling Flux",
            "Crackling Flux",
            "Void Flux",
            "2x Sanguine Iron",
            "2× Incurable Hide",
            "divine",
            "whittling",
            "rib",
            "gexalt",
        ] {
            let resolved = cat.resolve(name);
            assert!(
                resolved.as_ref().is_some_and(|p| p.is_file()),
                "expected catalog icon to resolve on disk for {name:?}, got {resolved:?}"
            );
        }
    }

    #[test]
    fn resolve_move_icon_stack_supports_multi_omens_lords_forgemarks_and_2x_strip() {
        // Multi-omen: Whittling + Sinistral Erasure + Perfect Chaos
        let (o, c) = resolve_move_icon_stack(
            "Omen of Whittling + Omen of Sinistral Erasure + Perfect Chaos Orb",
            "Whittling + Sinistral Erasure + Perfect Chaos",
            "WHITTLE_ERASURE_P",
        );
        assert_eq!(
            o,
            vec!["Omen of Whittling", "Omen of Sinistral Erasure"]
        );
        assert_eq!(c.as_deref(), Some("Perfect Chaos Orb"));

        // Multi-omen: Dextral Exaltation + Greater Exaltation + Perfect Exalted Orb
        let (o, c) = resolve_move_icon_stack(
            "Omen of Dextral Exaltation + Omen of Greater Exaltation + Perfect Exalted Orb",
            "2× Perfect Exalt",
            "EXALT_S2",
        );
        assert_eq!(
            o,
            vec!["Omen of Dextral Exaltation", "Omen of Greater Exaltation"]
        );
        assert_eq!(c.as_deref(), Some("Perfect Exalted Orb"));

        // Multi-omen: Sinistral Necromancy + Omen of the Liege + Preserved Collarbone
        let (o, c) = resolve_move_icon_stack(
            "Omen of Sinistral Necromancy + Omen of the Liege + Preserved Collarbone",
            "Omen of the Liege",
            "LORD_DESEC",
        );
        assert_eq!(
            o,
            vec!["Omen of Sinistral Necromancy", "Omen of the Liege"]
        );
        assert_eq!(c.as_deref(), Some("Preserved Collarbone"));

        // Abyssal Lords: Sovereign & Blackblooded (and Sovereign Iron must NOT trigger Sovereign Omen)
        let (o_sov, c_sov) = resolve_move_icon_stack(
            "Omen of the Sovereign + Preserved Jawbone (Prefix Desecration)",
            "Omen of the Sovereign",
            "LORD_DESEC",
        );
        assert_eq!(o_sov, vec!["Omen of the Sovereign"]);
        assert_eq!(c_sov.as_deref(), Some("Preserved Jawbone"));

        let (o_bb, c_bb) = resolve_move_icon_stack(
            "Omen of the Blackblooded + Ancient Collarbone",
            "Omen of the Blackblooded",
            "LORD_DESEC",
        );
        assert_eq!(o_bb, vec!["Omen of the Blackblooded"]);
        assert_eq!(c_bb.as_deref(), Some("Ancient Collarbone"));

        // Stacked 2x Forgemark must strip "2x " and NOT produce Omen of the Sovereign on Sovereign Iron
        let (o_fm1, c_fm1) = resolve_move_icon_stack(
            "2x Sanguine Iron (stack 2 veils -> Reveal)",
            "2x Sanguine Iron",
            "HIDE_2X_P",
        );
        assert!(o_fm1.is_empty());
        assert_eq!(c_fm1.as_deref(), Some("Sanguine Iron"));

        let (o_fm2, c_fm2) = resolve_move_icon_stack(
            "2x Sovereign Iron (i50+)",
            "2x Sovereign Iron",
            "HIDE_2X_P",
        );
        assert!(o_fm2.is_empty(), "Sovereign Iron must not match Omen of the Sovereign");
        assert_eq!(c_fm2.as_deref(), Some("Sovereign Iron"));

        // Unveil + Abyssal Echoes
        let (o_ue, c_ue) = resolve_move_icon_stack(
            "Unveil + Omen of Abyssal Echoes",
            "Unveil + Abyssal Echoes",
            "UNVEIL_ECHO",
        );
        assert_eq!(o_ue, vec!["Omen of Abyssal Echoes"]);
        assert_eq!(c_ue.as_deref(), Some("Preserved Rib"));

        // Gnawed Bone, Cranium, Flux, Sanguar upgrades
        assert_eq!(
            resolve_move_icon_stack("Gnawed Rib", "Gnawed Rib", "GNAWED_RIB_P").1.as_deref(),
            Some("Gnawed Rib")
        );
        assert_eq!(
            resolve_move_icon_stack("Preserved Cranium", "Preserved Cranium", "RIB_P").1.as_deref(),
            Some("Preserved Cranium")
        );
        assert_eq!(
            resolve_move_icon_stack("Blazing Flux", "Blazing Flux", "BLAZING_FLUX").1.as_deref(),
            Some("Blazing Flux")
        );
        assert_eq!(
            resolve_move_icon_stack("Sanguar Oil", "Sanguar Oil", "UPGRADE_FM").1.as_deref(),
            Some("Sanguar Oil")
        );

        // Double-Fracture Essence-Desecration Cycle icon stacks (Essences, Alloys, + Lord Omen)
        let (o_vr, c_vr) = resolve_move_icon_stack(
            "Essence Cycle [PREFIX]: Perfect Essence of the Body -> Sinistral Necromancy + Preserved Rib (~6.2 cyc, 3.5d avg)",
            "Cycle: Perf. Body + S.Necro",
            "ESSENCE_DESEC_CYCLE_P",
        );
        assert_eq!(o_vr, vec!["Omen of Sinistral Necromancy"]);
        assert_eq!(c_vr.as_deref(), Some("Perfect Essence of the Body"));

        let (o_sc, c_sc) = resolve_move_icon_stack(
            "Essence Cycle [SUFFIX]: Perfect Essence of Command -> Dextral Necromancy + Preserved Jawbone (~5.0 cyc, 2.1d avg)",
            "Cycle: Perf. Command + D.Necro",
            "ESSENCE_DESEC_CYCLE_S",
        );
        assert_eq!(o_sc, vec!["Omen of Dextral Necromancy"]);
        assert_eq!(c_sc.as_deref(), Some("Perfect Essence of Command"));

        let (o_xb, c_xb) = resolve_move_icon_stack(
            "Essence Cycle [SUFFIX]: Perfect Essence of Haste -> Dextral Necromancy + Omen of the Liege + Preserved Jawbone (~4.1 cyc, 2.2d avg)",
            "Cycle: Perf. Haste + D.Necro + Liege",
            "ESSENCE_DESEC_CYCLE_S",
        );
        assert_eq!(
            o_xb,
            vec!["Omen of Dextral Necromancy", "Omen of the Liege"]
        );
        assert_eq!(c_xb.as_deref(), Some("Perfect Essence of Haste"));

        let (o_al, c_al) = resolve_move_icon_stack(
            "Essence Cycle [SUFFIX]: Prismatic Alloy -> Dextral Necromancy + Preserved Jawbone (~4.5 cyc, 1.9d avg)",
            "Cycle: Prismatic Alloy + D.Necro",
            "ESSENCE_DESEC_CYCLE_S",
        );
        assert_eq!(o_al, vec!["Omen of Dextral Necromancy"]);
        assert_eq!(c_al.as_deref(), Some("Prismatic Alloy"));

        // PoE2 1.0.1 currencies: Essence of the Sanguar, Bloodbound Essence, Bat Idol
        let (o_sg, c_sg) = resolve_move_icon_stack(
            "Omen of Dextral Crystallisation + Essence of the Sanguar",
            "Essence of the Sanguar",
            "ESSENCE_RARE",
        );
        assert_eq!(o_sg, vec!["Omen of Dextral Crystallisation"]);
        assert_eq!(c_sg.as_deref(), Some("Essence of the Sanguar"));

        let (o_bb, c_bb) = resolve_move_icon_stack(
            "Omen of Sinistral Crystallisation + Bloodbound Essence",
            "Bloodbound Essence",
            "ESSENCE_RARE",
        );
        assert_eq!(o_bb, vec!["Omen of Sinistral Crystallisation"]);
        assert_eq!(c_bb.as_deref(), Some("Bloodbound Essence"));

        let (o_bi, c_bi) = resolve_move_icon_stack("Socket Bat Idol", "Bat Idol", "SOCKET");
        assert!(o_bi.is_empty());
        assert_eq!(c_bi.as_deref(), Some("Bat Idol"));

        // Omen of Greater Exaltation (plain, side-omen, and stacked Catalysing Exaltation)
        let (o_ge1, c_ge1) = resolve_move_icon_stack(
            "Omen of Greater Exaltation + Perfect Exalted Orb (P+S: P3+S3)",
            "Gr. Exaltation + Perf. Exalt (P+S)",
            "EXALT",
        );
        assert_eq!(o_ge1, vec!["Omen of Greater Exaltation"]);
        assert_eq!(c_ge1.as_deref(), Some("Perfect Exalted Orb"));

        let (o_ge2, c_ge2) = resolve_move_icon_stack(
            "Omen of Sinistral Exaltation + Omen of Greater Exaltation + Greater Exalted Orb (2P: P2+P3)",
            "Sinistral + Gr. Exaltation (2P)",
            "EXALT",
        );
        assert_eq!(
            o_ge2,
            vec!["Omen of Sinistral Exaltation", "Omen of Greater Exaltation"]
        );
        assert_eq!(c_ge2.as_deref(), Some("Greater Exalted Orb"));

        let (o_ge3, c_ge3) = resolve_move_icon_stack(
            "Q20% Xoph's Catalyst + Omen of Dextral Exaltation + Catalysing Exaltation + Greater Exaltation + Perfect Exalted Orb (S2+S3)",
            "Dextral + Xoph's Cat. + Catalysing + Gr. Exaltation + Perf. Exalt",
            "EXALT",
        );
        assert_eq!(
            o_ge3,
            vec![
                "Omen of Dextral Exaltation",
                "Omen of Catalysing Exaltation",
                "Omen of Greater Exaltation",
                "Xoph's Catalyst",
            ]
        );
        assert_eq!(c_ge3.as_deref(), Some("Perfect Exalted Orb"));

        // 1P+1S stacked Catalysing + Greater Exaltation (Corpse Coil): Flesh Catalyst +
        // Catalysing Exaltation + Greater Exaltation all fit in the 3-slot pedestal + Perf. Exalt
        let (o_cc, c_cc) = resolve_move_icon_stack(
            "Q20% Flesh Catalyst + Catalysing Exaltation + Greater Exaltation + Perfect Exalted Orb (P3+S3)",
            "Flesh Cat. + Catalysing + Gr. Exaltation + Perf. Exalt",
            "catalysed_greater_exaltation_ps",
        );
        assert_eq!(
            o_cc,
            vec![
                "Flesh Catalyst",
                "Omen of Catalysing Exaltation",
                "Omen of Greater Exaltation",
            ]
        );
        assert_eq!(c_cc.as_deref(), Some("Perfect Exalted Orb"));

        // Perfect Iron Rune vs Greater Iron Rune finishing icon resolution
        let (o_pi, c_pi) = resolve_move_icon_stack(
            "Finish: Perfect Iron Runes (680 -> 700 AR)",
            "Perf. Iron Runes",
            "FINISH",
        );
        assert!(o_pi.is_empty());
        assert_eq!(c_pi.as_deref(), Some("Perfect Iron Rune"));

        let (o_gi, c_gi) = resolve_move_icon_stack(
            "Finish: Q20 + Greater Iron Runes (170 -> 261 ES)",
            "Q20 + Iron Runes",
            "FINISH",
        );
        assert!(o_gi.is_empty());
        assert_eq!(c_gi.as_deref(), Some("Greater Iron Rune"));

        // Magic Orb of Annulment + Perfect Orb of Augmentation icon resolution
        let (o_an, c_an) = resolve_move_icon_stack(
            "Orb of Annulment + Perfect Orb of Augmentation (50/50 P1/S1, stays Magic, min ilvl 70)",
            "Annul + Perf. Aug",
            "ANNUL",
        );
        assert!(o_an.is_empty());
        assert_eq!(c_an.as_deref(), Some("Orb of Annulment"));
    }

    #[test]
    fn k23a_pedestal_icons_resolve_catalysts_bloodmarks_transmute_augment_and_3to1_on_disk() {
        let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data");
        let cat = IconCatalog::load_from_data_dir(&data_dir)
            .expect("shipped data/catalog/catalog.json should load");

        // 1. All 13 PoE2 1.0 Catalysts via `finish_catalyse`
        for catalyst in [
            "Adaptive Catalyst",
            "Carapace Catalyst",
            "Chayula's Catalyst",
            "Esh's Catalyst",
            "Flesh Catalyst",
            "Necrotic Catalyst",
            "Neural Catalyst",
            "Reaver Catalyst",
            "Sibilant Catalyst",
            "Skittering Catalyst",
            "Tul's Catalyst",
            "Uul-Netol's Catalyst",
            "Xoph's Catalyst",
        ] {
            let short_prefix = catalyst.strip_suffix(" Catalyst").unwrap();
            let action = format!("Finish: Q40% {catalyst}");
            let short_name = format!("{short_prefix} Catalyst Q40%");
            let (omens, curr) = resolve_move_icon_stack(&action, &short_name, "finish_catalyse");
            assert!(omens.is_empty(), "unexpected omens for {catalyst}: {omens:?}");
            assert_eq!(curr.as_deref(), Some(catalyst));
            let path = cat.resolve(curr.as_deref().unwrap());
            assert!(
                path.as_ref().is_some_and(|p| p.is_file()),
                "catalog icon missing on disk for {catalyst}: {path:?}"
            );
        }

        // 2. Reveal Bloodmark (all 4 Conquerors + generic fallback)
        for (action, short_name, expected) in [
            (
                "Reveal Bloodmark (Eldra) at Reforging Bench (4 mods)",
                "Reveal Bloodmark",
                "Bloodvial of Eldra",
            ),
            (
                "Reveal Bloodmark (Rithva) at Reforging Bench (5 mods)",
                "Reveal Bloodmark",
                "Bloodvial of Rithva",
            ),
            (
                "Reveal Bloodmark (Sevira) at Reforging Bench (4 mods)",
                "Reveal Bloodmark",
                "Bloodvial of Sevira",
            ),
            (
                "Reveal Bloodmark (Komaki) at Reforging Bench (2 mods)",
                "Reveal Bloodmark",
                "Bloodvial of Komaki",
            ),
            (
                "Reveal Bloodmark at Reforging Bench (2x stacked)",
                "Reveal Bloodmark (2x)",
                "Bloodvial of Eldra",
            ),
        ] {
            let (omens, curr) = resolve_move_icon_stack(action, short_name, "unveil_required");
            assert!(omens.is_empty());
            assert_eq!(curr.as_deref(), Some(expected), "failed for {action}");
            let path = cat.resolve(expected);
            assert!(
                path.as_ref().is_some_and(|p| p.is_file()),
                "catalog icon missing on disk for {expected}: {path:?}"
            );
        }

        // 3. Greater / Perfect / Base Orb of Transmutation & Augmentation
        for (action, short_name, kind, expected) in [
            (
                "Perfect Orb of Transmutation (Exact Bellman MDP)",
                "Perfect Orb of Transmutation",
                "mdp_perfect_orb_of_transmutation",
                "Perfect Orb of Transmutation",
            ),
            (
                "Greater Orb of Transmutation (Exact Bellman MDP)",
                "Greater Orb of Transmutation",
                "mdp_greater_orb_of_transmutation",
                "Greater Orb of Transmutation",
            ),
            (
                "Orb of Transmutation (min ilvl 0, Normal -> Magic)",
                "Transmute",
                "magic_transmute",
                "Orb of Transmutation",
            ),
            (
                "Perfect Orb of Augmentation (Exact Bellman MDP)",
                "Perfect Orb of Augmentation",
                "mdp_perfect_orb_of_augmentation",
                "Perfect Orb of Augmentation",
            ),
            (
                "Greater Orb of Augmentation (Exact Bellman MDP)",
                "Greater Orb of Augmentation",
                "mdp_greater_orb_of_augmentation",
                "Greater Orb of Augmentation",
            ),
            (
                "Orb of Augmentation (min ilvl 0)",
                "Augment",
                "magic_augment",
                "Orb of Augmentation",
            ),
        ] {
            let (omens, curr) = resolve_move_icon_stack(action, short_name, kind);
            assert!(omens.is_empty());
            assert_eq!(curr.as_deref(), Some(expected), "failed for {action}");
            let path = cat.resolve(expected);
            assert!(
                path.as_ref().is_some_and(|p| p.is_file()),
                "catalog icon missing on disk for {expected}: {path:?}"
            );
        }

        // 4. 3-to-1 Reforge (`mdp_restart_3to1`) resolves to a catalog-verified icon (no blank socket)
        let (o_3to1, c_3to1) = resolve_move_icon_stack(
            "3-to-1 Reforge Bench (Restart Base)",
            "3-to-1 Reforge",
            "mdp_restart_3to1",
        );
        assert!(o_3to1.is_empty());
        let icon_3to1 = c_3to1.expect("3-to-1 Reforge must map to an icon name");
        let path_3to1 = cat.resolve(&icon_3to1);
        assert!(
            path_3to1.as_ref().is_some_and(|p| p.is_file()),
            "catalog icon missing on disk for 3-to-1 Reforge ({icon_3to1}): {path_3to1:?}"
        );

        // 5. Essence of the Breach resolves cleanly on disk
        let (o_br, c_br) = resolve_move_icon_stack(
            "Omen of Sinistral Crystallisation + Essence of the Breach",
            "Sinistral + Breach",
            "essence_breach",
        );
        assert_eq!(o_br, vec!["Omen of Sinistral Crystallisation"]);
        assert_eq!(c_br.as_deref(), Some("Essence of the Breach"));
        assert!(
            cat.resolve("Essence of the Breach")
                .as_ref()
                .is_some_and(|p| p.is_file())
        );
    }
}
