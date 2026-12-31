//! Every crafting number and rule the engines use that the game data does not contain.
//!
//! Each one is defined once, here, with its source and how far to trust it. Results that depend on one carry
//! its [`Estimate`], and the CLI and app print it. The `poe2-craftsim` project keeps the same list in its
//! `estimates.py`; change both together.

/// One of the 3 Well of Souls choices is always a Desecrated-only mod. Each other choice is one this often.
pub const EXTRA_DESECRATED_ONLY_CHANCE: f64 = 0.08;

/// Weight of every mod in a pool whose weights are all hidden, so that all are equally likely.
pub const HIDDEN_WEIGHT: u32 = 1;

/// Chance that a bone without a Necromancy omen goes to the prefix side while both sides have room.
pub const BONE_PREFIX_CHANCE: f64 = 0.5;

/// Omen of Catalysing Exaltation multiplies matching mod weights by `1 + rate * quality`:
/// `+0.20` per `1%` quality up to `20%` (`5.0x` at `Q20%`), then `+0.12` per `1%` above `20%`
/// (`7.4x` at `Q40%`, `9.8x` at `Q60%`). Synced with `poe2-craftsim/src/poe2_craftsim/estimates.py`.
pub const CATALYST_BASE_QUALITY: u8 = 20;
pub const CATALYST_RATE: f64 = 0.20;
pub const CATALYST_RATE_ABOVE: f64 = 0.12;

/// Multiplicative weight boost granted by `Omen of Catalysing Exaltation` at `quality` %.
pub fn catalyst_weight_multiplier(quality: u8) -> f64 {
    let base_q = f64::from(quality.min(CATALYST_BASE_QUALITY));
    let above_q = f64::from(quality.saturating_sub(CATALYST_BASE_QUALITY));
    1.0 + CATALYST_RATE * base_q + CATALYST_RATE_ABOVE * above_q
}

/// Live-verified PoE2 1.0.1 Breach Catalyst quality gain per orb by item rarity:
/// - Normal: `+5%` (`4x` for `Q20%`)
/// - Magic: `+2%` (`10x` for `Q20%`)
/// - Rare: `+1%` base with `~25%` chance for `+1%` extra (`1.25%` expected -> `16x` expected
///   for `Q20%`, worst-case `20x`).
pub const CATALYST_NORMAL_GAIN: f64 = 5.0;
pub const CATALYST_MAGIC_GAIN: f64 = 2.0;
pub const CATALYST_RARE_BASE_GAIN: u8 = 1;
pub const CATALYST_RARE_BONUS_CHANCE: f64 = 0.25;
pub const CATALYST_RARE_EXPECTED_GAIN: f64 = 1.0 + CATALYST_RARE_BONUS_CHANCE;

/// Expected quality `%` gained per Breach Catalyst orb for an item of `rarity`.
pub fn catalyst_expected_gain_for_rarity(rarity: &str) -> f64 {
    if rarity.eq_ignore_ascii_case("normal") {
        CATALYST_NORMAL_GAIN
    } else if rarity.eq_ignore_ascii_case("magic") {
        CATALYST_MAGIC_GAIN
    } else {
        CATALYST_RARE_EXPECTED_GAIN
    }
}

/// Expected number of Breach Catalyst orbs required to add `missing_quality` `%` quality on an
/// item of `rarity`: `ceil(missing_quality / catalyst_expected_gain_for_rarity(rarity))`.
pub fn expected_catalysts_for_quality_and_rarity(missing_quality: u8, rarity: &str) -> u32 {
    if missing_quality == 0 {
        return 0;
    }
    let gain = catalyst_expected_gain_for_rarity(rarity).max(1.0);
    (f64::from(missing_quality) / gain).ceil() as u32
}

/// Expected number of Breach Catalyst orbs required to add `missing_quality` `%` quality on a
/// Rare item (`1.25%` expected per orb -> `16x` expected for `Q20%`, worst-case `20x`).
pub fn expected_catalysts_for_quality(missing_quality: u8, _ilvl: u8) -> u32 {
    expected_catalysts_for_quality_and_rarity(missing_quality, "Rare")
}

/// Something a result assumes because the game data does not say.
#[derive(Debug, PartialEq, Eq)]
pub struct Estimate {
    /// A few words, for places without room for `text`.
    pub name: &'static str,
    /// What is assumed, in one line.
    pub text: &'static str,
    /// `likely` has independent support; `assumed` is the best guess with little or none.
    pub confidence: &'static str,
    pub source: &'static str,
}

impl Estimate {
    /// The line users see next to a result that depends on this.
    pub fn label(&self) -> String {
        format!("Estimate ({}): {}", self.confidence, self.text)
    }
}

pub static WELL_SPLIT: Estimate = Estimate {
    name: "Well of Souls split",
    text: "one Well of Souls choice is always a Desecrated-only mod and each other choice is one 8% of the time",
    confidence: "likely",
    source: "At least one: poe2wiki, and 563 of 563 counted ring reveals. 8%: Craft of Exile 2 beta \
             (84.64/14.72/0.64%), which fits those reveals (480/78/5). Untested on other slots and since 1.0.",
};

pub static HIDDEN_WEIGHTS: Estimate = Estimate {
    name: "equal Desecrated weights",
    text: "Desecrated-only mods have hidden weights and count as equally likely",
    confidence: "assumed",
    source: "poe2db.tw lists them at a placeholder weight of 1. The ring count above suggests the real ones are uneven.",
};

pub static HIDDEN_ORDINARY_WEIGHTS: Estimate = Estimate {
    name: "some hidden weights",
    text: "a few ordinary mods in this pool have hidden weights and count as the middle weight of the pool",
    confidence: "assumed",
    source: "poe2db.tw does not list their weights.",
};

pub static LORD_FILL: Estimate = Estimate {
    name: "Lord mods shown first",
    text: "a Lord omen shows that Lord's mods first and ordinary mods fill what is left",
    confidence: "assumed",
    source: "Follows from poe2wiki's 'if possible' for Omen of the Sovereign. Craft of Exile 2 guarantees only one Lord mod.",
};

pub static BONE_SIDE: Estimate = Estimate {
    name: "50/50 side",
    text: "a bone without a Necromancy omen picks prefix or suffix 50/50 while both have room",
    confidence: "assumed",
    source: "Craft of Exile 2 code; no published test.",
};

pub static SIDE_BY_WEIGHT: Estimate = Estimate {
    name: "side by weight",
    text: "with both sides open, a new mod is drawn from prefixes and suffixes together, by weight",
    confidence: "likely",
    source: "Craft of Exile 2, stable and beta; no official statement.",
};

pub static SIDE_SPLIT: Estimate = Estimate {
    name: "50/50 side",
    text: "with both sides open, a new mod is a prefix or a suffix 50/50",
    confidence: "assumed",
    source: "One guide states it without a source; Craft of Exile 2 draws by weight.",
};

pub static BLOODMARK_WEIGHTS: Estimate = Estimate {
    name: "equal Bloodmark weights",
    text: "Bloodmarks have hidden weights and count as equally likely",
    confidence: "assumed",
    source: "poe2db.tw lists most of them at a placeholder weight of 1.",
};

pub static FORGEMARK_REVEAL: Estimate = Estimate {
    name: "one mod per Forgemark",
    text: "a revealed Forgemark becomes one random mod, with no choice between several",
    confidence: "likely",
    source: "Two player guides (conquestcapped.com, u4gm.com) describe a random replacement and none a choice. \
             No official statement, and no capture of the reveal window; the screen reader still accepts 2-3 choices there.",
};

pub static CATALYST_WEIGHT: Estimate = Estimate {
    name: "Catalysing Exaltation weight boost",
    text: "Catalysing Exaltation makes matching mods 1 + 0.2 per quality % as likely up to 20%, then + 0.12 per %",
    confidence: "likely",
    source: "Craft of Exile 2 formula. x5 at 20% matches poe2wiki, credited to Prohibited Library testing in 0.4; \
             at 40% it gives x7.4 against the wiki's x7.5; other values are untested.",
};

pub static CATALYST_GAIN: Estimate = Estimate {
    name: "catalyst quality per orb",
    text: "quality per catalyst depends on rarity: Normal +5% (4x/Q20), Magic +2% (10x/Q20), Rare +1% with ~25% bonus +1% (1.25% avg -> ~16x/Q20, worst-case 20x)",
    confidence: "likely",
    source: "Live-verified PoE2 1.0.1 Rare/Magic/Normal jewellery catalyst testing.",
};

/// `estimates` without repeats, as the lines users see.
pub fn labels(estimates: impl IntoIterator<Item = &'static Estimate>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for label in estimates.into_iter().map(Estimate::label) {
        if !out.contains(&label) {
            out.push(label);
        }
    }
    out
}
