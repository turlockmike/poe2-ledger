//! Authoritative, zero-IO Path of Exile 2 (`1.0.1 Conquerors of Wraeclast`) crafting
//! ground-truth law sheet and deterministic, negation-aware claim verifier.
//!
//! Every rule in this module is grounded directly in `docs/POE2_1_0_CRAFTING_MECHANICS.md`
//! and verified against `poe2-craft-solver` / `poe2-craft-sim` invariants.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Patch version stamped onto all grounding documents and verification reports.
pub const CRAFTING_GROUND_TRUTH_PATCH: &str = "1.0.1";
pub const CRAFTING_GROUND_TRUTH_LEAGUE: &str = "Conquerors of Wraeclast";

/// Compact, high-signal, patch-stamped PoE2 1.0.1 crafting law sheet for LLM grounding.
pub const CRAFTING_LAWS_MARKDOWN: &str = r#"# Path of Exile 2 (1.0.1 *Conquerors of Wraeclast*) — Authoritative Crafting Laws

> **Patch Stamp:** PoE2 `1.0.1` (*Conquerors of Wraeclast*). Never fall back on Path of Exile 1 crafting rules. Always cross-check specific items with `pcb_legal_moves` / `pcb_advise` and audit proposed recipes with `pcb_check_crafting_claim`.

## 1. Removed PoE1 Mechanics (NEVER Recommend)
- **No Crafting Bench** (no hideout bench-crafting mods onto gear).
- **No Orb of Alteration** and **No Orb of Scouring** — item rarity moves strictly upward (`Normal -> Magic -> Rare`).
- **No Orb of Fusing / Chromatic Orb / gear socket-link rolling** — skill sockets live on Skill Gems, not equipment.
- **No Recombinator** — never model, recommend, or reference recombinating.
- **No Metamods** (`Prefixes Cannot Be Changed`, `Suffixes Cannot Be Changed`, `Cannot Roll Attack/Caster`, `Multimod`).
- **No `Prismatic Catalyst`** and **No Utility Flasks / `Glassblower's Bauble`** flask crafting.
- **No `Omen of Homogenising`** — removed from dropping in PoE2 1.0 trade leagues.

## 2. Essences & Verisium Alloys (`{ Crafted }` Cap & Crystallisation)
- **ALL Essences** (Lesser, Normal, Greater, Perfect, Corrupted) and **Verisium Alloys** stamp **`{ Crafted }`** and consume the **`1/1` Crafted modifier cap**.
- **`Astrid's Creativity`** permanently consumes **`1` Augment/Rune socket** to raise the Crafted modifier cap from **`1` to `2`**.
- **Greater Essences (`poe2db` `"essence"`):** **Magic -> Rare ONLY**. Never use on Rare items, never pair with Crystallisation Omens, and never apply to bases destined for `Essence of Horror` / a Perfect Essence without removing it or socketing `Astrid's Creativity`.
- **Perfect / Corrupted Essences & Verisium Alloys (`poe2db` `"perfect_essence"`):** **Rare -> Rare ONLY**. Remove `1` random unfractured mod and add their guaranteed `{ Crafted }` mod. They **cannot remove `Fractured` modifiers**.
- **No-Omen Full-Side Rule:** When the target side is already full (`3/3`, or `2/2` on `Lament Amulet` Prefixes) with at least `1` unfractured mod, a same-side Perfect Essence/Alloy requires **NO `Sinistral`/`Dextral Crystallisation` Omen**. If `max_side - 1` mods on that full side are `Fractured` (e.g., `2/3` Fractured Suffixes + `1` unfractured Suffix), removal of the sole unfractured mod is **100% deterministic with 0 Omens**.
- **Cross-Side Crystallisation:** `Omen of Dextral Crystallisation` + a **Prefix** Essence removes a Suffix and fills an open Prefix at `0%` risk to existing Prefixes (`Sinistral Crystallisation` + a **Suffix** Essence is symmetric).
- **`ilvl = 1` Whittling Trap:** `Essence of Horror` and `Essence of Insanity` carry `ilvl = 1` — a plain `Omen of Whittling` targets them first unless paired with `Omen of Sinistral/Dextral Erasure` (or Whittle before applying Horror/Insanity).
- **`Essence of the Breach`** (Rings & Amulets, Prefix `{ Fractured, Crafted }`, `ilvl 72`): Adds `+20% to Maximum Quality` (`40%` standard, `60%` Breach Ring) and **fractures itself (`Fractured Item`)** — apply any Forgemarks or Bloodvials **BEFORE** `Essence of the Breach`.
- **1.0.1 Corrupted Essences (Suffix `ilvl 63`):** `Essence of the Sanguar` (**Wands & Staves ONLY**); `Bloodbound Essence` (**14 Martial Weapons incl. Traps** — NOT Claws, Wands, Staves, or Sceptres).

## 3. Forgemarks, Bloodvials & Multi-Veil Stacking
- **Targeted Choice + Multi-Veil Stacking + Single Reveal:** Forgemarks (`Hide`, `Gold`, `Iron`, `Sanguar` upgrades) and Bloodvials (`Eldra`, `Rithva`, `Sevira`, `Komaki`, `Raw Bloodstone`) let you **CHOOSE** a target non-fractured, revealed modifier (`0%` risk to kept mods). **Revealed `Desecrated` modifiers ARE eligible** — veiling a bad revealed Desecrated mod clears its `Desecrated` tag cheaply (vs `Omen of Light`); only unrevealed veils are locked.
- You can **stack MULTIPLE Forgemarks** (plus up to `1` Bloodmark) onto distinct modifiers of the same unfractured item **BEFORE clicking Reveal**. Each item gets **exactly `1` Reveal**, which unveils and locks **all** pending veils as `Fractured` simultaneously (after which no further Forgemarks or Bloodvials can be applied).
- **Unrevealed Veil Fragility:** Unrevealed veils are **NOT fractured yet** — Annul, Chaos, or Perfect Essence can destroy them before Reveal, and Forgemarks do **NOT** shield `Omen of Whittling`.
- **Forgemark Tier Gates:**
  - Base (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`): **`item ilvl <= 64` ONLY** (illegal on `i65+` endgame bases).
  - Greater (`Incurable Hide` / `Auric Gold` / `Sanguine Iron`): `min_ilvl 35` (Family Retention).
  - Perfect (`Undying Hide` / `Eternal Gold` / `Sovereign Iron`): `min_ilvl 50` (Family Retention).
  - Upgrading (`Sanguar Thread` / `Sanguar Oil` / `Sanguar Resin`): target mod `ilvl <= 35`; upgrades `+1` tier and fractures on Reveal.
  - Belts accept **both** `Hide` and `Gold` Forgemarks.
- **Bloodvial Slot Gates (`1.0.1`, `ilvl >= 65`, Suffix ONLY, max `1` Bloodmark per item, `Fractured: No`):**
  - `Bloodvial of Eldra`: **Armour** (`Helmet`, `Body Armour`, `Gloves`, `Boots`) + **`Focus` (3 mods) & `Shields`/`Buckler` (4 mods)** — **NOT** Belt, Ring, Amulet, Weapon, or Quiver.
  - `Bloodvial of Rithva`: **`Rings` & `Amulets`** — NOT Belts, Armour, or Weapons.
  - `Bloodvial of Sevira`: **`Belts` & `Amulets`** (drop level `75`) — NOT Rings, Armour, or Weapons.
  - `Bloodvial of Komaki`: **Weapons incl. `Sceptre`** (`2`-mod Sceptre pool) — **NOT** Quiver, Axe, Claw, Flail, Armour, or Jewellery.
  - `Raw Bloodstone` / `Bloodstone of Sevira`: **Jewels** (`2P / 2S`).
- **Weighting Caveat (`weight_known: false`):** Bloodmark and Desecrated pools have non-uniform server-side weights stripped from client data; treat uniform odds as approximate upper bounds.

## 4. Abyssal Desecration, Omens & Fracturing Orb
- **Desecrated Cap:** Max **`1` Desecrated modifier** per item (veiled or revealed).
- **Abyssal Lord Omens (`Omen of the Sovereign` / Ulaman, `Omen of the Liege` / Amanamu, `Omen of the Blackblooded` / Kurgal):** Apply **ONLY** to `Preserved`/`Ancient` **`Jawbone`** (Weapons incl. Swords, Traps, Daggers [1.0.1 fix] & Quivers) and **`Collarbone`** (Jewellery & Belts) — **NEVER** `Rib` (Armour/Focus/Shields/Buckler), `Cranium` (Jewels), `Altered Collarbone`, or any `Gnawed` bone.
- **`Omen of Abyssal Echoes`:** Must be activated **BEFORE** opening the Well of Souls and is **ALWAYS consumed on reveal** once activated (even if you pick from the first 3 choices without rerolling).
- **`Omen of Sinistral / Dextral Necromancy` on a Full `3/3` Side:** Works cleanly even when the opposite side has `< 3` mods (removes `1` random unfractured mod on the target side and adds a veiled Desecrated mod on that side).
- **`Omen of Whittling` + `Omen of Sinistral/Dextral Erasure`:** Stack on the same Chaos Orb to target the lowest-`ilvl` modifier strictly on the chosen side.
- **`Fracturing Orb` Gate:** Requires **`>= 4` fracturable (non-desecrated, non-unrevealed)** explicit modifiers. Desecrated modifiers **cannot** be fractured and do **NOT** count toward the 4-mod gate.

## 5. Minimum Modifier Levels & Family Retention
- **Family Retention Rule:** If a modifier family's highest rollable tier (T1) has required level `< min_ilvl`, that family is **NOT removed** — its highest rollable tier is retained.
- `Greater Transmute` / `Greater Augment`: `min_ilvl 44` (Family Retention: Yes).
- `Perfect Transmute` / `Perfect Augment`: `min_ilvl 70` (Family Retention: Yes).
- `Greater Regal` / `Greater Exalt` / `Greater Chaos` / `Greater Forgemark`: `min_ilvl 35` (Family Retention: Yes).
- `Perfect Regal` / `Perfect Exalt` / `Perfect Chaos` / `Perfect Forgemark`: `min_ilvl 50` (Family Retention: Yes).
- `Ancient Rib / Collarbone / Jawbone`: `min_ilvl 40` (requires item `ilvl >= 40`, Family Retention: Yes).
- `Gnawed Rib / Collarbone / Jawbone` & Base Forgemarks: **`max_ilvl 64`** (illegal on `i65+`).

## 6. Void Flux, Catalysts & Non-Extractable Augments
- **`Void Flux`:** Converts `1` random unfractured, non-crafted explicit single Elemental Resistance (`Fire`/`Cold`/`Lightning`, **NOT** `All Elemental Resistances`) into **Chaos Resistance at the exact same tier** (up to T1 `25%`). Requires `explicit_chaos_res == 0` (**Amethyst Rings** with Chaos implicit ARE eligible); ignores `(crafted)` and `(rune)` lines.
- **Breach Catalysts (`1.0.1`):** Standard Catalysts apply to **Rings & Amulets**; **`Refined ... Catalysts` apply to JEWELS ONLY** (never Rings/Amulets). Resistance catalysts are single-element (`Xoph's` Fire, `Tul's` Cold, `Esh's` Lightning, `Chayula's` Chaos); `Adaptive Catalyst` is **Attributes** (NOT Resistances); `Necrotic Catalyst` is **Minions**. Rare jewellery gains `+1%` quality per click (~25% chance for `+1%` extra — budget `16–20×`).
- **Amulet `+3 -> +4` Skill Catalyst Breakpoint (`>= 34%` Q via `Essence of the Breach`):** Scales `+3 Spell` (`Sibilant`), `+3 Minion` (`Necrotic`), `+3 Melee` (`Reaver`). **`+3 Projectile Skills` and `+3 Trap Skills` have empty `ImplicitTags` and CANNOT scale to `+4` with any Catalyst.**
- **Non-Extractable Augments & `Limit: 1` Pools:** Socketed Runes, Soul Cores, Idols, and Abyssal Gazes (`Amanamu's Gaze`, `Idol of Ralakesh`, `Idol of Sirrius`, `Rabbit Idol`, `Bat Idol`) **can be overwritten but CANNOT be extracted**. `Limited to: 1` pools (`GenericLimit1`, `AncientAugment` Gazes, `AldursLegacyLimit1`) apply per character.

## 7. Key Slot Caps, Affix Limits & 1.0.1 Breakpoints
- **Affix Caps:** Standard Rare Equipment `3P / 3S`; Rare Jewels `2P / 2S`; **`Lament Amulet`** `2P / 3S`.
- **Boots Movement Speed:** `35%` MS (`Hellion's`) requires **`ilvl >= 82`** (`ilvl 80–81` caps at `30%`).
- **Minion Skills:** Helmet `+2` Suffix (`ilvl 41`), Amulet `+3` Suffix (`ilvl 75`), Sceptre `+4` Prefix (`ilvl 78`), Focus `+1` Desecrated Prefix (`ilvl 65`).
- **Caster Weapon `+Skills` (Prefixes):** Wand `+4` Ele Spell (`ilvl 75`), Staff `+5` Ele Spell (`ilvl 78`), Focus `+1` Spell (`ilvl 33`).
- **Item Rarity (IIR):** Gloves & Boots Suffix ONLY `(15–18)%` (`ilvl 40`); Helmet, Ring & Amulet Prefix `(16–19)%` (`ilvl 47`) + Suffix `(15–18)%` (`ilvl 40`) up to `37%` explicit; Body Armour `0%` explicit (`Rabbit Idol` = `+12%`, Body Armour only).
- **1.0.1 Jewellery Buffs:** Ring `% increased Ele/Chaos Damage` Prefix `6` tiers up to T1 `35–40%` (`i75`, `+50%` weight); Amulet `% increased Spell Damage` Prefix `6` tiers up to T1 `42–48%` (`i75`); Cast Speed `+25%` weight; Life Regen `-20%` weight.
- **Atlas `Armaments of Evil` (`1.0.1`):** Drops Tier 5 Abyssal rares with normal max sockets (`1S` Gloves/Boots/Helm, `2S` Body Armour), **NOT** Exceptional `+1` socket (`2S`/`3S`) bases.

## 8. 3-to-1 Reforging Bench
- Non-corrupted items can be 3-to-1 reforged at the Reforging Bench for base recovery (never Corrupted items; `1.0.1` fixed Komaki-bloodmarked Sceptres).
"#;

/// Render the authoritative PoE2 1.0.1 crafting laws sheet as Markdown.
pub fn render_crafting_laws_markdown() -> String {
    CRAFTING_LAWS_MARKDOWN.to_string()
}

/// Severity of a detected crafting claim violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViolationSeverity {
    Error,
    Warning,
}

/// A single detected PoE2 1.0.1 crafting violation with its verified correction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftingViolation {
    pub id: String,
    pub severity: ViolationSeverity,
    pub claim: String,
    pub correction: String,
    pub rule_section: String,
}

/// Structured output returned by [`check_crafting_claim`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftingClaimReport {
    pub patch: String,
    pub clean: bool,
    pub violation_count: usize,
    pub violations: Vec<CraftingViolation>,
    pub next_tools: Vec<String>,
}

/// Optional numeric gate predicate applied to normalized clause words.
#[derive(Debug, Clone, Copy)]
enum NumericGate {
    /// No extra numeric gate required.
    None,
    /// Clause mentions an explicit `ilvl >= 65` OR matches one of the high-ilvl fallback keywords.
    IlvlAtLeast65OrEndgame,
    /// Clause mentions an explicit `ilvl <= 81` (e.g. `ilvl 75..=81`).
    IlvlBelow82,
}

/// Declarative PoE2 1.0.1 crafting violation rule.
#[derive(Debug, Clone, Copy)]
struct CraftingRule {
    id: &'static str,
    severity: ViolationSeverity,
    rule_section: &'static str,
    claim: &'static str,
    correction: &'static str,
    /// AND of groups; each group is `|`-separated phrases.
    match_all: &'static [&'static str],
    /// Any matching phrase in the same clause vetoes the rule.
    unless: &'static [&'static str],
    /// If `true`, standard negation ("not", "never", "cannot", local "no") vetoes the match
    /// because the sentence is denying the bad claim rather than recommending it.
    /// Set `false` for "false-negative myth" rules whose claim itself contains negation words.
    allow_negation_veto: bool,
    numeric_gate: NumericGate,
    next_tools: &'static [&'static str],
}

/// Authoritative catalog of 34 verified PoE2 1.0.1 crafting violation rules.
const CRAFTING_RULES: &[CraftingRule] = &[
    // --- Section 1: Removed PoE1 Mechanics (9 rules) ---
    CraftingRule {
        id: "poe1_crafting_bench",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends PoE1 hideout Crafting Bench / bench-crafting mods onto gear.",
        correction: "PoE2 1.0.1 has NO Crafting Bench. Use Essences / Verisium Alloys (Rare->Rare for Perfect/Corrupted), Abyssal Desecration, Runes/Soul Cores/Idols, or Forgemarks/Bloodvials instead.",
        match_all: &["crafting bench|bench craft|benchcraft|craft on the bench|mastercraft|hideout bench"],
        unless: &["reforging bench", "salvage bench", "poe2 crafting bench", "poe2-crafting-bench", "no crafting bench"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "poe1_orb_of_alteration",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends Orb of Alteration / alt-spamming / alt-regal crafting.",
        correction: "PoE2 1.0.1 has NO Orb of Alteration. Start from clean Normal/Magic bases with Greater/Perfect Transmute & Augment (min_ilvl 44/70 with Family Retention), or recover bases via the 3-to-1 Reforging Bench.",
        match_all: &["orb of alteration|alteration orb|alteration spam|alt spam|alt-spam|spamming alterations|alt regal|alt-regal|spam alteration|roll with alteration|use alteration"],
        unless: &["no orb of alteration", "no alteration"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_odds", "pcb_sweetspot"],
    },
    CraftingRule {
        id: "poe1_orb_of_scouring",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends Orb of Scouring / scouring an item back to Normal.",
        correction: "PoE2 1.0.1 has NO Orb of Scouring — rarity moves strictly upward (Normal -> Magic -> Rare). Use Chaos Orbs, Omens (Whittling/Erasure/Annulment), Perfect Essences, or 3-to-1 Reforging on fresh bases.",
        match_all: &["orb of scouring|scouring orb|scour and|scour the|scour it|scour back|scour to|scouring"],
        unless: &["no orb of scouring", "no scouring"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "poe1_recombinator",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends Recombinator / recombinating items.",
        correction: "There is NO Recombinator in PoE2 1.0.1 (Conquerors of Wraeclast). Never recommend or model recombinating; use Forgemark/Bloodvial multi-veil fracturing, Essences, and Abyssal Desecration.",
        match_all: &["recombinat"],
        unless: &["no recombinat"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "poe1_metamods",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends PoE1 Metamods (Prefixes/Suffixes Cannot Be Changed, Cannot Roll, Multimod).",
        correction: "PoE2 1.0.1 has NO Metamods. Protect prefixes or suffixes using Sinistral/Dextral Omens (Exaltation, Annulment, Crystallisation, Erasure, Necromancy) or Fracturing (Forgemark/Bloodvial Reveal or Fracturing Orb).",
        match_all: &["prefixes cannot be changed|suffixes cannot be changed|cannot roll attack|cannot roll caster|can have up to 3 crafted|multimod|multi mod|meta craft|metacraft|lock prefixes|lock suffixes|prefix lock|suffix lock"],
        unless: &["no metamod", "no meta craft"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "poe1_socket_link_orbs",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends PoE1 Orb of Fusing, Chromatic Orb, or linking equipment sockets.",
        correction: "PoE2 1.0.1 has NO Orb of Fusing or Chromatic Orb. Support sockets live on Skill Gems (expanded via Lesser/Greater/Perfect Jeweller's Orbs), while equipment Augment sockets use Artificer's Orbs and Runes/Soul Cores/Idols.",
        match_all: &["orb of fusing|fusing orb|chromatic orb|chromatics|recolor sockets|recolour sockets|6 link your|six link your|link sockets on"],
        unless: &["no orb of fusing", "no chromatic"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "poe1_prismatic_catalyst",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends PoE1 Prismatic Catalyst.",
        correction: "PoE1's Prismatic Catalyst does NOT exist in PoE2 1.0.1. Resistance catalysts are single-element: Xoph's (Fire), Tul's (Cold), Esh's (Lightning), and Chayula's (Chaos).",
        match_all: &["prismatic catalyst"],
        unless: &["no prismatic catalyst"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "poe1_utility_flask_bauble",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends PoE1 Glassblower's Bauble or Utility Flask rolling (Quicksilver/Granite/Jade/Diamond/Instilling/Enkindling).",
        correction: "PoE2 1.0.1 has NO Glassblower's Bauble or PoE1 Utility Flasks (Life/Mana flasks + belt Charms replaced them).",
        match_all: &["glassblower|utility flask|quicksilver flask|granite flask|jade flask|diamond flask|instilling orb|enkindling orb"],
        unless: &["no glassblower", "no utility flask"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "poe2_removed_omen_homogenising",
        severity: ViolationSeverity::Error,
        rule_section: "Removed PoE1 Mechanics",
        claim: "Recommends Omen of Homogenising (removed in PoE2 1.0).",
        correction: "Omen of Homogenising is disabled from dropping in PoE2 1.0+ trade leagues (outdated pre-1.0 guide). Never recommend it.",
        match_all: &["homogenising|homogenizing"],
        unless: &["no omen of homogenising", "removed"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },

    // --- Section 2: Essences & Verisium Alloys (6 rules) ---
    CraftingRule {
        id: "greater_essence_on_rare",
        severity: ViolationSeverity::Error,
        rule_section: "Essences & Verisium Alloys",
        claim: "Applies a Greater Essence to a Rare item or pairs it with a Crystallisation Omen.",
        correction: "Greater Essences (`poe2db` \"essence\") are Magic -> Rare ONLY. They are illegal on Rare items and cannot be paired with Sinistral/Dextral Crystallisation. Use a Perfect/Corrupted Essence or Verisium Alloy for Rare -> Rare.",
        match_all: &[
            "greater essence",
            "rare|crystallisation|crystallization|remove a|overwrite",
        ],
        unless: &["magic to rare", "magic -> rare", "on a magic", "on magic", "instead of greater"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "greater_essence_crafted_cap_myth",
        severity: ViolationSeverity::Error,
        rule_section: "Essences & Verisium Alloys",
        claim: "Claims Greater/Normal Essences do not stamp `{ Crafted }` or can freely stack with Essence of Horror / a 2nd Essence without Astrid's Creativity.",
        correction: "ALL Essences (Lesser, Normal, Greater, Perfect, Corrupted) and Verisium Alloys stamp `{ Crafted }` and consume the 1/1 Crafted cap. You cannot add Essence of Horror or a second Essence unless the first is removed or Astrid's Creativity consumes 1 Rune socket to raise the cap to 2/2.",
        match_all: &[
            "greater essence|normal essence|lesser essence",
            "not crafted|no crafted|doesn t stamp|does not stamp|does not count as crafted|free to add horror|then essence of horror|then apply horror|stack with horror",
        ],
        unless: &["astrid", "all essences", "always stamp", "consume the 1", "myth", "false"],
        allow_negation_veto: false,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "essence_of_breach_before_forgemark",
        severity: ViolationSeverity::Error,
        rule_section: "Essences & Verisium Alloys",
        claim: "Applies Forgemarks, Bloodvials, or a Fracturing Orb AFTER Essence of the Breach.",
        correction: "Essence of the Breach adds `{ Fractured, Crafted }` `+20% to Maximum Quality` and marks the item `Fractured Item`, permanently blocking any Forgemark, Bloodvial, or Fracturing Orb afterwards. Always apply Forgemarks/Bloodvials BEFORE Essence of the Breach.",
        match_all: &[
            "essence of the breach|breach essence",
            "then forgemark|then hide|then gold|then bloodvial|then rithva|then sevira|then fracture|forgemark after|bloodvial after|fracture after",
        ],
        unless: &["before essence of the breach", "before breach"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "whittle_with_horror_unprotected",
        severity: ViolationSeverity::Error,
        rule_section: "Essences & Verisium Alloys",
        claim: "Uses plain Omen of Whittling on an item carrying Essence of Horror / Insanity without Erasure protection.",
        correction: "Essence of Horror and Essence of Insanity carry `ilvl = 1`, making them a plain Omen of Whittling magnet. Always Whittle BEFORE applying Horror/Insanity, or stack Omen of Whittling + Omen of Sinistral/Dextral Erasure to restrict Whittling to the opposite side.",
        match_all: &[
            "whittl",
            "essence of horror|essence of insanity|horror mod|insanity mod",
        ],
        unless: &[
            "erasure",
            "before horror",
            "before applying horror",
            "before insanity",
            "deletes horror",
            "targets horror",
            "hits horror",
            "removes horror",
            "whittle magnet",
            "magnet",
        ],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "unnecessary_crystallisation_full_side",
        severity: ViolationSeverity::Warning,
        rule_section: "Essences & Verisium Alloys",
        claim: "Requires Sinistral/Dextral Crystallisation when applying a same-side Perfect Essence to an already full 3/3 side.",
        correction: "When the target side is already full (3/3, or 2/2 Lament Prefixes) with at least 1 unfractured mod, a same-side Perfect Essence/Alloy MUST remove a mod from that side — NO Crystallisation Omen is needed (and with 2/3 Fractured, removal of the 3rd unfractured mod is 100% deterministic at 0 Omen cost).",
        match_all: &[
            "need|must use|require|mandatory",
            "crystallisation|crystallization",
            "full|3 3|three suffix|3 suffix|three prefix|3 prefix",
        ],
        unless: &["cross side", "opposite side", "open prefix", "open suffix"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "sanguar_or_bloodbound_wrong_slot",
        severity: ViolationSeverity::Error,
        rule_section: "Essences & Verisium Alloys",
        claim: "Applies 1.0.1 Essence of the Sanguar or Bloodbound Essence to an ineligible base class.",
        correction: "In PoE2 1.0.1, `Essence of the Sanguar` works on Wands & Staves ONLY (NOT Focus/Sceptre/Martial Weapons), and `Bloodbound Essence` works on 14 Martial Weapons incl. Traps (NOT Claws, Wands, Staves, or Sceptres).",
        match_all: &[
            "essence of the sanguar|bloodbound essence",
            "focus|sceptre|scepter|claw|boots|gloves|helmet|ring|amulet|belt|shield",
        ],
        unless: &["wand", "staff", "staves"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },

    // --- Section 3: Forgemarks & Bloodvials (8 rules) ---
    CraftingRule {
        id: "single_forgemark_per_item_myth",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Claims you can only apply 1 Forgemark per item (cannot stack multiple Forgemarks before Reveal).",
        correction: "You CAN stack MULTIPLE Forgemarks (plus up to 1 Bloodmark) onto distinct modifiers of the same unfractured item BEFORE clicking Reveal. You only get 1 Reveal per item, which unveils and locks ALL pending veils as Fractured simultaneously.",
        match_all: &[
            "only 1|only one|only apply 1|only apply one|only use 1|only use one|only put 1|only put one|max 1|maximum 1|limit 1|limited to 1|cannot stack|can t stack|one per item|1 per item|single",
            "forgemark|hide forgemark|incurable hide|undying hide|auric gold|eternal gold|sanguine iron|sovereign iron",
        ],
        unless: &["bloodmark", "bloodvial", "only 1 reveal", "only one reveal", "single reveal", "can stack", "not limited", "myth", "false"],
        allow_negation_veto: false,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "desecrated_cannot_be_forgemarked_myth",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Claims Forgemarks/Bloodvials cannot target a revealed Desecrated modifier.",
        correction: "Verified live in PoE2 1.0: Forgemarks, Bloodvials, and Sanguar Upgrading Forgemarks CAN target a revealed Desecrated modifier on an unfractured item, clearing its `Desecrated` tag cheaply (~0.39d vs ~10-12d Omen of Light). Only unrevealed veiled mods are locked.",
        match_all: &[
            "cannot|can t|unable to|never|illegal",
            "forgemark|hide|bloodvial|veil",
            "revealed desecrated|desecrated mod",
        ],
        unless: &["unrevealed", "are eligible", "can target", "clears its desecrated", "fractured", "myth", "false"],
        allow_negation_veto: false,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "base_forgemark_high_ilvl",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Uses a Base Forgemark (Scarlet Hide / Vermilion Gold / Crimson Iron) on an endgame ilvl 65+ base.",
        correction: "Base Forgemarks (Scarlet Hide, Vermilion Gold, Crimson Iron) cap at `item ilvl <= 64` and CANNOT be used on ilvl 65+ bases. Use Greater (`Incurable Hide` / `Auric Gold` / `Sanguine Iron`, min_ilvl 35) or Perfect (`Undying Hide` / `Eternal Gold` / `Sovereign Iron`, min_ilvl 50).",
        match_all: &["scarlet hide|vermilion gold|crimson iron"],
        unless: &["64", "cap", "below 65", "under 65"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::IlvlAtLeast65OrEndgame,
        next_tools: &["pcb_legal_moves", "pcb_odds"],
    },
    CraftingRule {
        id: "forgemark_shields_whittling_myth",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Claims an unrevealed Forgemark/Bloodmark veil is already fractured or shields Omen of Whittling / Chaos / Annul.",
        correction: "Unrevealed Forgemark/Bloodmark veils are NOT fractured yet until you click Reveal. Annul, Chaos, or Perfect Essence can overwrite and destroy an unrevealed veil, and Forgemarks do NOT shield Omen of Whittling.",
        match_all: &[
            "unrevealed|forgemark|veil",
            "shields whittl|shield whittl|protects from whittl|safe from whittl|safe from chaos|safe from annul|already fractured",
        ],
        unless: &["not fractured", "do not shield", "does not shield", "can overwrite", "can destroy", "myth", "false"],
        allow_negation_veto: false,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "bloodvial_eldra_wrong_slot",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Applies Bloodvial of Eldra to an ineligible slot (Belt, Ring, Amulet, Weapon, or Quiver).",
        correction: "In PoE2 1.0.1, `Bloodvial of Eldra` applies ONLY to Armour (Helmet, Body Armour, Gloves, Boots) plus Focus, Shields, and Bucklers (ilvl >= 65, Suffix, Fractured: No). Use `Rithva` (Rings/Amulets), `Sevira` (Belts/Amulets), or `Komaki` (Weapons).",
        match_all: &[
            "bloodvial of eldra|eldra",
            "belt|ring|amulet|weapon|quiver|sceptre|scepter|wand|bow|staff|crossbow|spear|sword|dagger",
        ],
        unless: &["focus", "shield", "buckler", "boots", "gloves", "helmet", "body armour", "body armor", "armour", "armor"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "bloodvial_komaki_wrong_slot",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Applies Bloodvial of Komaki to an ineligible slot (Quiver, Axe, Claw, Flail, Armour, or Jewellery).",
        correction: "In PoE2 1.0.1, `Bloodvial of Komaki` applies to Weapons (including Sceptres, Crossbows, Quarterstaves, Spears, Talismans, Traps, Bows, Wands, Staves, Swords, Maces, Daggers) — it has ZERO Domain=30 mods on Quivers, Axes, Claws, or Flails, and never applies to Armour or Jewellery.",
        match_all: &[
            "bloodvial of komaki|komaki",
            "quiver|axe|claw|flail|boots|gloves|helmet|body armour|body armor|ring|amulet|belt|focus|shield|buckler",
        ],
        unless: &["sceptre", "scepter", "crossbow", "quarterstaff", "spear", "talisman", "bow", "wand", "staff", "sword", "mace", "dagger"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "bloodvial_rithva_wrong_slot",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Applies Bloodvial of Rithva to an ineligible slot (Belt, Armour, Offhand, or Weapon).",
        correction: "`Bloodvial of Rithva` applies ONLY to Rings and Amulets (ilvl >= 65, Suffix, Fractured: No). Use `Bloodvial of Sevira` for Belts/Amulets or `Bloodvial of Eldra` for Armour/Focus/Shields.",
        match_all: &[
            "bloodvial of rithva|rithva",
            "belt|boots|gloves|helmet|body armour|body armor|focus|shield|buckler|weapon|quiver|sceptre|wand|bow",
        ],
        unless: &["ring", "amulet"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "bloodvial_sevira_wrong_slot",
        severity: ViolationSeverity::Error,
        rule_section: "Forgemarks & Bloodvials",
        claim: "Applies Bloodvial of Sevira to an ineligible slot (Ring, Armour, Offhand, or Weapon).",
        correction: "`Bloodvial of Sevira` applies ONLY to Belts and Amulets (drop level 75, ilvl >= 65, Suffix, Fractured: No). For Rings use `Bloodvial of Rithva`; for Jewels use `Bloodstone of Sevira`.",
        match_all: &[
            "bloodvial of sevira",
            "ring|boots|gloves|helmet|body armour|body armor|focus|shield|buckler|weapon|quiver|sceptre|wand|bow",
        ],
        unless: &["belt", "amulet", "bloodstone of sevira", "equipped ring"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },

    // --- Section 4: Abyssal Desecration & Fracturing Orb (4 rules) ---
    CraftingRule {
        id: "abyssal_lord_omen_on_armour_or_rib",
        severity: ViolationSeverity::Error,
        rule_section: "Abyssal Desecration & Fracturing",
        claim: "Pairs an Abyssal Lord Omen (Sovereign/Liege/Blackblooded) with a Rib, Cranium, Gnawed bone, or Armour/Focus/Shield/Buckler.",
        correction: "Omen of the Sovereign (Ulaman), Omen of the Liege (Amanamu), and Omen of the Blackblooded (Kurgal) apply STRICTLY to Preserved/Ancient Jawbone (Weapons incl. Swords/Traps/Daggers & Quivers) and Collarbone (Jewellery/Belts) ONLY — NEVER Rib (Armour/Focus/Shields/Buckler), Cranium (Jewels), or Gnawed bones.",
        match_all: &[
            "omen of the sovereign|omen of the liege|omen of the blackblooded|ulaman|amanamu|kurgal|abyssal lord omen|lord omen",
            "rib|cranium|gnawed|armour|armor|helmet|boots|gloves|body|focus|shield|buckler|jewel",
        ],
        unless: &[
            "from equipped body armour",
            "from equipped body armor",
            "body armour es",
            "amanamu s gaze",
            "amanamu gaze",
            "kurgal s gaze",
            "ulaman s gaze",
            "only on weapon",
            "only on jawbone",
        ],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_odds"],
    },
    CraftingRule {
        id: "gnawed_bone_high_ilvl",
        severity: ViolationSeverity::Error,
        rule_section: "Abyssal Desecration & Fracturing",
        claim: "Uses a Gnawed Rib / Collarbone / Jawbone on an endgame ilvl 65+ base.",
        correction: "Gnawed Abyssal Bones (`Gnawed Rib`, `Gnawed Collarbone`, `Gnawed Jawbone`) cap at `item ilvl <= 64` and are illegal on ilvl 65+ bases. Use `Preserved` or `Ancient` (`min_ilvl 40`) bones instead.",
        match_all: &["gnawed rib|gnawed collarbone|gnawed jawbone|gnawed bone"],
        unless: &["64", "cap", "below 65", "under 65"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::IlvlAtLeast65OrEndgame,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "fracturing_orb_below_4_mods",
        severity: ViolationSeverity::Error,
        rule_section: "Abyssal Desecration & Fracturing",
        claim: "Uses a Fracturing Orb with fewer than 4 non-desecrated explicit modifiers (or tries to fracture a Desecrated mod).",
        correction: "`Fracturing Orb` requires `>= 4` fracturable (non-desecrated, non-unrevealed) explicit modifiers. Desecrated modifiers CANNOT be fractured and do NOT count toward the 4-mod gate.",
        match_all: &[
            "fracturing orb|fracture",
            "3 mod|three mod|2 mod|two mod|3 explicit|three explicit|1 desecrated|a desecrated|the desecrated|desecrated mod",
        ],
        unless: &["4 non desecrated", "four non desecrated", "at least 4", "requires 4", "need 4", "needs 4", "cannot be fractured", "do not count"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves", "pcb_advise"],
    },
    CraftingRule {
        id: "abyssal_echoes_not_consumed_myth",
        severity: ViolationSeverity::Error,
        rule_section: "Abyssal Desecration & Fracturing",
        claim: "Claims Omen of Abyssal Echoes can be activated after opening the Well of Souls or is saved if you do not click reroll.",
        correction: "`Omen of Abyssal Echoes` MUST be activated BEFORE opening the Well of Souls and is ALWAYS consumed on reveal once activated — even if you select one of the first 3 options without rerolling.",
        match_all: &[
            "abyssal echoes",
            "after opening|only consumed if|not consumed|isn t consumed|saved if|refunded|kept if you don|kept if you pick",
        ],
        unless: &["always consumed", "before opening", "myth", "false"],
        allow_negation_veto: false,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_odds"],
    },

    // --- Section 5: Catalysts, Void Flux & Non-Extractable Augments (5 rules) ---
    CraftingRule {
        id: "refined_catalyst_on_jewellery",
        severity: ViolationSeverity::Error,
        rule_section: "Catalysts & Non-Extractable Augments",
        claim: "Applies a `Refined ... Catalyst` to a Ring, Amulet, or Belt.",
        correction: "`Refined ... Catalysts` apply to JEWELS ONLY (never Rings, Amulets, or Belts). Use standard Breach Catalysts (`Xoph's`, `Tul's`, `Esh's`, `Chayula's`, `Adaptive`, `Necrotic`, `Flesh`, `Reaver`, `Sibilant`, etc.) on Rings and Amulets.",
        match_all: &[
            "refined",
            "catalyst",
            "ring|amulet|belt|jewellery|jewelry",
        ],
        unless: &["jewel only", "jewels only", "on a jewel", "on jewels"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "adaptive_catalyst_for_resists",
        severity: ViolationSeverity::Error,
        rule_section: "Catalysts & Non-Extractable Augments",
        claim: "Uses `Adaptive Catalyst` to scale Resistances.",
        correction: "`Adaptive Catalyst` scales ATTRIBUTES (Strength/Dexterity/Intelligence), NOT Resistances. Resistance catalysts are single-element: `Xoph's` (Fire), `Tul's` (Cold), `Esh's` (Lightning), `Chayula's` (Chaos).",
        match_all: &[
            "adaptive catalyst",
            "resist|fire res|cold res|lightning res|chaos res",
        ],
        unless: &["attribute", "not resist"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "catalyst_on_proj_or_trap_amulet",
        severity: ViolationSeverity::Error,
        rule_section: "Catalysts & Non-Extractable Augments",
        claim: "Attempts to Catalyst-scale `+3 Projectile Skills` or `+3 Trap Skills` on an Amulet to `+4`.",
        correction: "Verified in PoE2 1.0.1 `Mods.datc64`: `+3 Projectile Skills` and `+3 Trap Skills` carry empty `ImplicitTags` (`[]`) and CANNOT be scaled to `+4` by any Catalyst. Only `+3 Spell` (`Sibilant`), `+3 Minion` (`Necrotic`), and `+3 Melee` (`Reaver`) scale to `+4` at `>= 34%` quality.",
        match_all: &[
            "catalyst|quality",
            "projectile skill|trap skill",
        ],
        unless: &["empty", "cannot be scaled", "cannot scale", "3 spell", "3 minion", "3 melee"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "extract_socketed_augment",
        severity: ViolationSeverity::Error,
        rule_section: "Catalysts & Non-Extractable Augments",
        claim: "Recommends extracting/unsocketing a Rune, Soul Core, Idol, or Abyssal Gaze to reuse it.",
        correction: "Socketed Runes, Soul Cores, Idols, and Abyssal Gazes (`Amanamu's Gaze`, `Idol of Ralakesh`, `Idol of Sirrius`, `Rabbit Idol`, `Bat Idol`) can be overwritten but CANNOT be extracted. Always budget a fresh copy when replacing gear.",
        match_all: &[
            "extract|unsocket|pull out|remove and reuse|reclaim|salvage the gaze|take out your",
            "rune|soul core|idol|gaze|amanamu|ulaman|kurgal|tecrod|ralakesh|sirrius|rabbit|bat idol|augment",
        ],
        unless: &["overwrite", "overwritten", "fresh copy", "new copy"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "void_flux_invalid_target",
        severity: ViolationSeverity::Error,
        rule_section: "Catalysts & Non-Extractable Augments",
        claim: "Uses Void Flux on an item with existing explicit Chaos Res, or expects it to convert All Elemental Resistances / crafted / rune lines.",
        correction: "`Void Flux` requires `explicit_chaos_res == 0` (Amethyst Ring Chaos implicit IS eligible), converts only 1 explicit single Elemental Resistance (Fire/Cold/Lightning), and ignores `All Elemental Resistances`, `(crafted)`, and `(rune)` lines.",
        match_all: &[
            "void flux",
            "already has chaos|existing explicit chaos|all elemental resist|all elemental res|all resist|all res|crafted resist|crafted res|rune resist|rune res",
        ],
        unless: &["implicit", "amethyst", "ignores", "requires 0", "zero explicit"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },

    // --- Section 6: Slot Caps, ilvl Gates & Reforging (6 rules) ---
    CraftingRule {
        id: "boots_35ms_below_ilvl82",
        severity: ViolationSeverity::Error,
        rule_section: "Slot Caps & ilvl Gates",
        claim: "Attempts to roll `35%` Movement Speed on Boots below `ilvl 82`.",
        correction: "Boots `35%` Movement Speed (`Hellion's`) requires **`ilvl >= 82`** (`ilvl 80–81` caps at `30%`). Buy or farm an `ilvl 82+` base before rolling for 35% MS.",
        match_all: &[
            "35",
            "movement speed|move speed|ms",
            "boot",
        ],
        unless: &["requires 82", "require 82", "requires ilvl 82", "needs 82", "needs ilvl 82", "caps at 30", "cap at 30"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::IlvlBelow82,
        next_tools: &["pcb_sweetspot", "pcb_odds"],
    },
    CraftingRule {
        id: "corrupted_item_reforge",
        severity: ViolationSeverity::Error,
        rule_section: "Reforging & Recovery",
        claim: "Recommends 3-to-1 reforging Corrupted items at the Reforging Bench.",
        correction: "Corrupted items CANNOT be 3-to-1 reforged at the Reforging Bench (only non-corrupted items are eligible for 3-to-1 recovery).",
        match_all: &[
            "3 to 1|3-to-1|reforg",
            "corrupted",
        ],
        unless: &["non corrupted", "uncorrupted", "never corrupted"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
    CraftingRule {
        id: "body_armour_explicit_rarity",
        severity: ViolationSeverity::Error,
        rule_section: "Slot Caps & ilvl Gates",
        claim: "Attempts to roll explicit Item Rarity (IIR) prefix/suffix on Body Armour.",
        correction: "Body Armour has `0%` explicit Item Rarity in PoE2 1.0.1. The only Body Armour IIR source is socketing a `Rabbit Idol` (`+12%`, `Limited to: 1`).",
        match_all: &[
            "body armour|body armor|chest",
            "explicit rarity|rarity prefix|rarity suffix|roll rarity|roll iir|craft rarity",
        ],
        unless: &["rabbit idol", "0 explicit", "zero explicit"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_odds"],
    },
    CraftingRule {
        id: "gloves_boots_prefix_rarity",
        severity: ViolationSeverity::Error,
        rule_section: "Slot Caps & ilvl Gates",
        claim: "Attempts to roll double (Prefix + Suffix) explicit Item Rarity on Gloves or Boots.",
        correction: "On Gloves and Boots, explicit Item Rarity is Suffix-ONLY `(15–18)%` (`ilvl 40`) — there is NO Rarity Prefix on Gloves or Boots (double Prefix+Suffix Rarity up to 37% exists only on Helmets, Rings, and Amulets).",
        match_all: &[
            "glove|boot",
            "rarity prefix|prefix rarity|double rarity|37 rarity|dual rarity",
        ],
        unless: &["suffix only", "helmet", "ring", "amulet"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_odds"],
    },
    CraftingRule {
        id: "armaments_of_evil_exceptional_bases",
        severity: ViolationSeverity::Warning,
        rule_section: "Slot Caps & ilvl Gates",
        claim: "Claims Atlas node `Armaments of Evil` drops Exceptional `+1` socket (`2S`/`3S`) bases.",
        correction: "In PoE2 1.0.1, `Armaments of Evil` drops Tier 5 Abyssal rares with **normal maximum sockets** (`1S` Gloves/Boots/Helms, `2S` Body Armour) as an opt-out from forced Desecration — it does NOT drop Exceptional `+1` socket (`2S`/`3S`) bases.",
        match_all: &[
            "armaments of evil",
            "exceptional|2s|3s|extra socket|2 socket glove|2 socket boot|3 socket body",
        ],
        unless: &["normal maximum sockets", "normal max sockets", "not exceptional"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_prices"],
    },
    CraftingRule {
        id: "lament_amulet_3_prefixes",
        severity: ViolationSeverity::Error,
        rule_section: "Slot Caps & ilvl Gates",
        claim: "Assumes a `Lament Amulet` can hold 3 Prefixes.",
        correction: "`Lament Amulet` carries the `-1 Prefix Modifier allowed` implicit, capping it at **`2` Prefixes / `3` Suffixes (`2P / 3S`)**.",
        match_all: &[
            "lament amulet|lament",
            "3 prefix|three prefix|3p 3s|third prefix",
        ],
        unless: &["2 prefix", "2p 3s", "two prefix", "-1 prefix"],
        allow_negation_veto: true,
        numeric_gate: NumericGate::None,
        next_tools: &["pcb_legal_moves"],
    },
];

/// Return the total number of registered PoE2 1.0.1 crafting verification rules.
pub fn crafting_rule_count() -> usize {
    CRAFTING_RULES.len()
}

/// Render the full structured PoE1/1.0.1 crafting traps catalog as JSON (used by `pcb://poe1-crafting-traps`).
pub fn render_traps_catalog_json() -> String {
    let rules: Vec<Value> = CRAFTING_RULES
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "severity": r.severity,
                "rule_section": r.rule_section,
                "claim": r.claim,
                "correction": r.correction,
                "next_tools": r.next_tools,
            })
        })
        .collect();
    let payload = json!({
        "patch": CRAFTING_GROUND_TRUTH_PATCH,
        "league": CRAFTING_GROUND_TRUTH_LEAGUE,
        "rule_count": rules.len(),
        "rules": rules,
    });
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
}

/// Render a compact Markdown table of all PoE1/1.0.1 crafting traps (used by `pcb --skill traps`).
pub fn render_traps_markdown() -> String {
    let mut out = format!(
        "# PoE2 {} ({}) — Crafting Traps & Hallucination Guard ({} Rules)\n\n",
        CRAFTING_GROUND_TRUTH_PATCH,
        CRAFTING_GROUND_TRUTH_LEAGUE,
        CRAFTING_RULES.len()
    );
    out.push_str("| Rule ID | Section | Bad Claim / Trap | Verified PoE2 1.0.1 Replacement |\n");
    out.push_str("|---|---|---|---|\n");
    for r in CRAFTING_RULES {
        out.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            r.id, r.rule_section, r.claim, r.correction
        ));
    }
    out
}

/// Strong clause-level negation words that clearly indicate a warning or denial.
const STRONG_NEGATION_WORDS: &[&str] = &[
    "never",
    "cannot",
    "illegal",
    "invalid",
    "removed",
    "disabled",
    "forbidden",
    "myth",
    "false",
    "impossible",
    "unusable",
    "ineligible",
    "blocked",
    "wrong",
    "trap",
    "traps",
    "avoid",
    "unlike",
];

/// Contractions & two-word negation phrases (after alphanumeric normalization).
const STRONG_NEGATION_BIGRAMS: &[(&str, &str)] = &[
    ("do", "not"),
    ("does", "not"),
    ("did", "not"),
    ("can", "not"),
    ("will", "not"),
    ("is", "not"),
    ("are", "not"),
    ("should", "not"),
    ("must", "not"),
    ("may", "not"),
    ("no", "longer"),
    ("don", "t"),
    ("doesn", "t"),
    ("didn", "t"),
    ("can", "t"),
    ("won", "t"),
    ("isn", "t"),
    ("aren", "t"),
    ("shouldn", "t"),
    ("couldn", "t"),
    ("wouldn", "t"),
    ("haven", "t"),
    ("hasn", "t"),
    ("wasn", "t"),
    ("stop", "using"),
    ("zero", "chance"),
    ("instead", "of"),
];

/// Local negation words checked immediately before a matched trigger span.
const LOCAL_NEGATION_WORDS: &[&str] = &["no", "not", "without", "nor"];

/// Lowercase, replace non-alphanumeric chars with spaces, and split into normalized tokens.
fn normalize_words(s: &str) -> Vec<String> {
    let mapped: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    mapped.split_whitespace().map(str::to_string).collect()
}

/// Split free text into sentence/clause segments while preserving decimal numbers like `1.0.1` or `3.5d`.
fn split_clauses(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut clauses = Vec::new();
    let mut cur = String::new();
    for i in 0..chars.len() {
        let c = chars[i];
        let is_sentence_dot = c == '.'
            && !(i > 0
                && i + 1 < chars.len()
                && chars[i - 1].is_ascii_digit()
                && chars[i + 1].is_ascii_digit());
        if matches!(c, '\n' | ';' | '!' | '?') || is_sentence_dot {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                clauses.push(trimmed.to_string());
            }
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        clauses.push(trimmed.to_string());
    }
    clauses
}

/// Word `w` matches phrase word `p`: exact equality for 1–3 chars (or digits), else prefix match.
fn word_matches(w: &str, p: &str) -> bool {
    if p.chars().count() <= 3 || p.chars().all(|c| c.is_ascii_digit()) {
        w == p
    } else {
        w.starts_with(p)
    }
}

/// Find the first `(start_idx, end_idx_exclusive)` span where `phrase` matches consecutive `words`.
fn find_phrase_span(words: &[&str], phrase: &[String]) -> Option<(usize, usize)> {
    if phrase.is_empty() || phrase.len() > words.len() {
        return None;
    }
    for i in 0..=(words.len() - phrase.len()) {
        if words[i..i + phrase.len()]
            .iter()
            .zip(phrase.iter())
            .all(|(w, p)| word_matches(w, p))
        {
            return Some((i, i + phrase.len()));
        }
    }
    None
}

/// Check whether a `|`-separated phrase group matches `words`, returning its matched span.
fn match_group_span(words: &[&str], group: &str) -> Option<(usize, usize)> {
    for raw_phrase in group.split('|') {
        let p = normalize_words(raw_phrase);
        if let Some(span) = find_phrase_span(words, &p) {
            return Some(span);
        }
    }
    None
}

/// Check whether any `unless` phrase appears in `words`.
fn any_unless_matches(words: &[&str], unless: &[&str]) -> bool {
    for raw_phrase in unless {
        let p = normalize_words(raw_phrase);
        if find_phrase_span(words, &p).is_some() {
            return true;
        }
    }
    false
}

/// Extract explicit item levels mentioned in a clause (`ilvl 80`, `item level 80`, `ilvl80`, `i80`).
fn extract_ilvls(words: &[&str]) -> Vec<u32> {
    let mut out = Vec::new();
    for i in 0..words.len() {
        let w = words[i];
        if (w == "ilvl" || w == "itemlevel")
            && let Some(next) = words.get(i + 1)
            && let Ok(n) = next.parse::<u32>()
            && (1..=100).contains(&n)
        {
            out.push(n);
        } else if w == "item"
            && words.get(i + 1).copied() == Some("level")
            && let Some(next) = words.get(i + 2)
            && let Ok(n) = next.parse::<u32>()
            && (1..=100).contains(&n)
        {
            out.push(n);
        } else if let Some(rest) = w.strip_prefix("ilvl")
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit())
            && let Ok(n) = rest.parse::<u32>()
            && (1..=100).contains(&n)
        {
            out.push(n);
        } else if w.starts_with('i')
            && w.len() == 3
            && w[1..].chars().all(|c| c.is_ascii_digit())
            && let Ok(n) = w[1..].parse::<u32>()
            && (10..=100).contains(&n)
        {
            out.push(n);
        }
    }
    out
}

/// Evaluate a rule's optional numeric gate against the clause words.
fn numeric_gate_matches(gate: NumericGate, words: &[&str]) -> bool {
    match gate {
        NumericGate::None => true,
        NumericGate::IlvlAtLeast65OrEndgame => {
            let ilvls = extract_ilvls(words);
            if ilvls.iter().any(|&lv| lv >= 65) {
                return true;
            }
            if !ilvls.is_empty() {
                return false;
            }
            // Fallback when no explicit ilvl number was written: check endgame keywords
            words.iter().any(|&w| w == "endgame" || w == "t1")
                || words
                    .windows(2)
                    .any(|p| p == ["high", "ilvl"] || p == ["end", "game"])
        }
        NumericGate::IlvlBelow82 => {
            let ilvls = extract_ilvls(words);
            ilvls.iter().any(|&lv| lv <= 81)
        }
    }
}

/// Return `true` if word index `idx` lies inside any matched trigger span.
fn inside_any_span(idx: usize, matched_spans: &[(usize, usize)]) -> bool {
    matched_spans
        .iter()
        .any(|&(start, end)| idx >= start && idx < end)
}

/// Determine whether a clause negates the matched trigger spans.
fn is_negated_in_clause(words: &[&str], matched_spans: &[(usize, usize)]) -> bool {
    // 1. Strong clause-level denial words outside the matched trigger spans themselves
    //    (so e.g. "Prefixes Cannot Be Changed" does not self-negate on its own "cannot").
    if words
        .iter()
        .enumerate()
        .any(|(i, w)| !inside_any_span(i, matched_spans) && STRONG_NEGATION_WORDS.contains(w))
    {
        return true;
    }
    // 2. Strong two-word negation phrases outside matched trigger spans
    if words.windows(2).enumerate().any(|(i, p)| {
        !inside_any_span(i, matched_spans)
            && !inside_any_span(i + 1, matched_spans)
            && STRONG_NEGATION_BIGRAMS.contains(&(p[0], p[1]))
    }) {
        return true;
    }
    // 3. Local negation ("no", "not", "without", "nor") within 1..=4 words BEFORE any matched trigger.
    //    This ensures "PoE2 has no Recombinator" IS negated while
    //    "Use Greater Essence on this rare ring with no fractured mods" is NOT falsely negated.
    for &(start, _end) in matched_spans {
        let win_start = start.saturating_sub(4);
        if words[win_start..start]
            .iter()
            .enumerate()
            .any(|(off, w)| {
                !inside_any_span(win_start + off, matched_spans) && LOCAL_NEGATION_WORDS.contains(w)
            })
        {
            return true;
        }
    }
    false
}

/// Deterministically verify free-text crafting advice, recipes, or claims against
/// all PoE2 1.0.1 crafting rules with negation awareness.
pub fn check_crafting_claim(text: &str) -> CraftingClaimReport {
    let clauses = split_clauses(text);
    let mut violations = Vec::new();
    let mut seen_ids = std::collections::BTreeSet::new();
    let mut next_tools_set = std::collections::BTreeSet::new();

    for clause in &clauses {
        let owned_words = normalize_words(clause);
        if owned_words.is_empty() {
            continue;
        }
        let words: Vec<&str> = owned_words.iter().map(String::as_str).collect();

        for rule in CRAFTING_RULES {
            if seen_ids.contains(rule.id) {
                continue;
            }
            if !numeric_gate_matches(rule.numeric_gate, &words) {
                continue;
            }
            if any_unless_matches(&words, rule.unless) {
                continue;
            }
            let mut spans = Vec::with_capacity(rule.match_all.len());
            let mut all_matched = true;
            for group in rule.match_all {
                if let Some(span) = match_group_span(&words, group) {
                    spans.push(span);
                } else {
                    all_matched = false;
                    break;
                }
            }
            if !all_matched {
                continue;
            }
            if rule.allow_negation_veto && is_negated_in_clause(&words, &spans) {
                continue;
            }

            seen_ids.insert(rule.id);
            for &t in rule.next_tools {
                next_tools_set.insert(t.to_string());
            }
            violations.push(CraftingViolation {
                id: rule.id.to_string(),
                severity: rule.severity,
                claim: rule.claim.to_string(),
                correction: rule.correction.to_string(),
                rule_section: rule.rule_section.to_string(),
            });
        }
    }

    if next_tools_set.is_empty() {
        next_tools_set.insert("pcb_legal_moves".to_string());
        next_tools_set.insert("pcb_advise".to_string());
    }

    let violation_count = violations.len();
    CraftingClaimReport {
        patch: CRAFTING_GROUND_TRUTH_PATCH.to_string(),
        clean: violation_count == 0,
        violation_count,
        violations,
        next_tools: next_tools_set.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_caught(text: &str, expected_id: &str) {
        let rep = check_crafting_claim(text);
        let ids: Vec<&str> = rep.violations.iter().map(|v| v.id.as_str()).collect();
        assert!(
            !rep.clean && ids.contains(&expected_id),
            "Expected rule `{expected_id}` to catch: {text:?}\nGot violations: {ids:?}"
        );
    }

    fn assert_clean(text: &str) {
        let rep = check_crafting_claim(text);
        let ids: Vec<&str> = rep.violations.iter().map(|v| v.id.as_str()).collect();
        assert!(
            rep.clean,
            "Expected CLEAN for valid PoE2 1.0.1 statement: {text:?}\nGot false-positive violations: {ids:?}"
        );
    }

    #[test]
    fn catalog_has_at_least_25_rules_and_valid_json() {
        assert!(crafting_rule_count() >= 25);
        let raw = render_traps_catalog_json();
        let parsed: Value = serde_json::from_str(&raw).expect("valid traps catalog JSON");
        assert_eq!(parsed["patch"], "1.0.1");
        assert_eq!(
            parsed["rule_count"].as_u64().unwrap() as usize,
            crafting_rule_count()
        );
        let md = render_crafting_laws_markdown();
        assert!(md.contains("1.0.1"));
        assert!(md.contains("Conquerors of Wraeclast"));
        assert!(md.contains("Bloodvial of Eldra"));
        assert!(md.contains("Astrid's Creativity"));
    }

    #[test]
    fn catches_28_plus_bad_poe1_and_poe2_crafting_claims() {
        // 1-9: Removed PoE1 mechanics
        assert_caught("Bench craft fire resistance onto your boots.", "poe1_crafting_bench");
        assert_caught("Use the Crafting Bench to finish the open suffix.", "poe1_crafting_bench");
        assert_caught("Scour and alt spam this magic ring until T1 life.", "poe1_orb_of_alteration");
        assert_caught("Use an Orb of Scouring to reset the rare base to normal.", "poe1_orb_of_scouring");
        assert_caught("Recombinate two high-ES rings together.", "poe1_recombinator");
        assert_caught("Craft Prefixes Cannot Be Changed and then veiled chaos.", "poe1_metamods");
        assert_caught("Lock suffixes before slamming a veiled prefix.", "poe1_metamods");
        assert_caught("Use Orb of Fusing to 6-link your body armour.", "poe1_socket_link_orbs");
        assert_caught("Spam Chromatic Orbs to recolor sockets on your gloves.", "poe1_socket_link_orbs");
        assert_caught("Apply 20 Prismatic Catalysts to cap all elemental resistances on your ring.", "poe1_prismatic_catalyst");
        assert_caught("Roll a Quicksilver Flask with Glassblower's Baubles.", "poe1_utility_flask_bauble");
        assert_caught("Use Omen of Homogenising to weight the exalt slam.", "poe2_removed_omen_homogenising");

        // 10-15: Essences & Verisium Alloys
        assert_caught("Use Greater Essence of Electricity on this rare ring with Sinistral Crystallisation.", "greater_essence_on_rare");
        assert_caught("Use a Greater Essence on this rare item with no fractured mods.", "greater_essence_on_rare");
        assert_caught("A Greater Essence does not count as crafted so you can stack with Horror.", "greater_essence_crafted_cap_myth");
        assert_caught("Apply Essence of the Breach first, then Forgemark the remaining suffix.", "essence_of_breach_before_forgemark");
        assert_caught("Use Omen of Whittling on your boots after hitting Essence of Horror.", "whittle_with_horror_unprotected");
        assert_caught("You must use Dextral Crystallisation when suffixes are full 3/3.", "unnecessary_crystallisation_full_side");
        assert_caught("Slam Essence of the Sanguar on your endgame Sceptre.", "sanguar_or_bloodbound_wrong_slot");

        // 16-23: Forgemarks & Bloodvials
        assert_caught("Remember you can only apply 1 hide forgemark per item.", "single_forgemark_per_item_myth");
        assert_caught("You cannot stack multiple forgemarks on the same item.", "single_forgemark_per_item_myth");
        assert_caught("You cannot forgemark a revealed desecrated mod on an unfractured item.", "desecrated_cannot_be_forgemarked_myth");
        assert_caught("Use Scarlet Hide on an ilvl 82 base to lock a suffix.", "base_forgemark_high_ilvl");
        assert_caught("An unrevealed forgemark veil shields whittling so Chaos won't touch it.", "forgemark_shields_whittling_myth");
        assert_caught("Apply Bloodvial of Eldra to your ilvl 80 Belt.", "bloodvial_eldra_wrong_slot");
        assert_caught("Use Bloodvial of Komaki on your ilvl 82 Quiver.", "bloodvial_komaki_wrong_slot");
        assert_caught("Apply Bloodvial of Rithva to your ilvl 80 Belt.", "bloodvial_rithva_wrong_slot");
        assert_caught("Apply Bloodvial of Sevira to your ilvl 82 Ring.", "bloodvial_sevira_wrong_slot");

        // 24-27: Abyssal Desecration & Fracturing
        assert_caught("Use Omen of the Sovereign with a Preserved Rib on your boots.", "abyssal_lord_omen_on_armour_or_rib");
        assert_caught("Pair Omen of the Blackblooded with a Focus.", "abyssal_lord_omen_on_armour_or_rib");
        assert_caught("Apply a Gnawed Rib to your ilvl 82 gloves.", "gnawed_bone_high_ilvl");
        assert_caught("Use a Fracturing Orb on this 3-mod item with 1 desecrated mod.", "fracturing_orb_below_4_mods");
        assert_caught("Omen of Abyssal Echoes is not consumed if you pick from the first 3 choices.", "abyssal_echoes_not_consumed_myth");

        // 28-32: Catalysts, Void Flux & Augments
        assert_caught("Put Refined Adaptive Catalyst on your amulet for 20% quality.", "refined_catalyst_on_jewellery");
        assert_caught("Use Adaptive Catalyst on your ring to boost fire and cold resistances.", "adaptive_catalyst_for_resists");
        assert_caught("Use Catalysts at 34% quality to scale +3 Projectile Skills on your amulet to +4.", "catalyst_on_proj_or_trap_amulet");
        assert_caught("Extract your Amanamu's Gaze before swapping to the new chest.", "extract_socketed_augment");
        assert_caught("Use Void Flux to convert All Elemental Resistances to Chaos Resistance.", "void_flux_invalid_target");

        // 33-38: Slot caps, ilvl gates & reforging
        assert_caught("Roll 35% movement speed on ilvl 80 boots.", "boots_35ms_below_ilvl82");
        assert_caught("3-to-1 reforge three corrupted rings at the bench.", "corrupted_item_reforge");
        assert_caught("Roll explicit rarity prefix on your Body Armour.", "body_armour_explicit_rarity");
        assert_caught("Try to hit a rarity prefix on your boots.", "gloves_boots_prefix_rarity");
        assert_caught("Run Armaments of Evil to farm Exceptional 2S gloves and 3S body armour.", "armaments_of_evil_exceptional_bases");
        assert_caught("Craft 3 prefixes onto your Lament Amulet.", "lament_amulet_3_prefixes");
    }

    #[test]
    fn zero_false_positives_on_valid_poe2_1_0_1_statements_and_negations() {
        let valid_statements = [
            "PoE2 has no Crafting Bench, no Orb of Alteration, no Orb of Scouring, and no Recombinator.",
            "Do not use Greater Essence on a rare item; Greater Essences are Magic -> Rare only.",
            "Never pair Omen of the Sovereign with a Preserved Rib or Armour.",
            "PoE2 has no Prismatic Catalyst; use Xoph's Catalyst for Fire Resistance instead.",
            "You cannot extract your Amanamu's Gaze once socketed — budget a fresh copy.",
            "Scarlet Hide caps at ilvl 64 and is unusable on ilvl 82 bases; use Incurable Hide instead.",
            "You can stack multiple Incurable Hide forgemarks onto distinct mods before clicking Reveal once.",
            "Apply Incurable Hide and Bloodvial of Rithva BEFORE Essence of the Breach.",
            "Use Bloodvial of Eldra on an ilvl 82 Focus, Tower Shield, or Buckler.",
            "Use Bloodvial of Komaki on an ilvl 80 Rattling Sceptre or Crossbow.",
            "Use Omen of the Blackblooded with an Ancient Jawbone on an ilvl 82 Sword or Dagger.",
            "Amulet Prefix + Omen of the Blackblooded (Kurgal) can roll increased Energy Shield from Equipped Body Armour.",
            "Use Omen of Whittling + Omen of Sinistral Erasure to protect your Essence of Horror suffix.",
            "Use Refined Adaptive Catalyst on a Rare Sapphire Jewel (Jewels only).",
            "Use Void Flux on an Amethyst Ring with 0 explicit chaos resistance.",
            "Boots 35% movement speed requires ilvl 82 (ilvl 80-81 caps at 30%).",
            "Use a Fracturing Orb only when the item has at least 4 non-desecrated explicit modifiers.",
            "Omen of Abyssal Echoes must be activated before opening the Well of Souls and is always consumed on reveal.",
            "3-to-1 reforge three non-corrupted bases at the Reforging Bench.",
            "Use Astrid's Creativity to consume 1 Rune socket and allow 2 Crafted Essence modifiers.",
            "Lament Amulet has 2 Prefixes and 3 Suffixes (2P/3S).",
            "Body Armour has 0% explicit rarity; socket a Rabbit Idol for +12% IIR.",
            "Armaments of Evil drops Tier 5 Abyssal rares with normal maximum sockets, not Exceptional bases.",
        ];
        for stmt in valid_statements {
            assert_clean(stmt);
        }
    }

    #[test]
    fn multi_clause_input_does_not_leak_negation_across_sentences() {
        let text = "PoE2 has no Recombinator. Next, use an Orb of Alteration to roll T1 life on this magic ring.";
        let rep = check_crafting_claim(text);
        assert!(!rep.clean);
        let ids: Vec<&str> = rep.violations.iter().map(|v| v.id.as_str()).collect();
        assert!(!ids.contains(&"poe1_recombinator"), "Clause 1 was negated");
        assert!(ids.contains(&"poe1_orb_of_alteration"), "Clause 2 must still be caught");
    }

    #[test]
    fn catches_alteration_spam_variants_without_false_positives() {
        assert_caught(
            "Alteration spam this magic ring until you hit T1 life.",
            "poe1_orb_of_alteration",
        );
        assert_caught(
            "Alt spam your magic boots for 35% movement speed.",
            "poe1_orb_of_alteration",
        );
        assert_caught(
            "Try spamming alterations on your wand base first.",
            "poe1_orb_of_alteration",
        );
        assert_clean("PoE2 has no alteration spam or alt spam; start with Greater Transmute.");
        assert_clean("Never use alteration spam in Path of Exile 2.");
    }
}
