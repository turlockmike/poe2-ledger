//! Automated Black-Box End-to-End User Workflow Suite (`pcb.exe`).
//!
//! Spawns the real compiled `pcb` binary across realistic Path of Exile 2 1.0.1 user flows
//! (Ctrl+C crafting advice, pricing, legal moves, Well of Souls unveils, odds/sweetspot,
//! Waystone regex, 10-slot recipes, local model overrides, cached merchant/craft-stash
//! resilience, MCP JSON-RPC stdio, daily cockpit JSON, and adversarial garbage inputs).
//!
//! 100% offline, deterministic, and isolated in per-test temp directories — zero network calls,
//! zero Trade2 rate-limit hits, and zero mutation of `%LOCALAPPDATA%`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static E2E_SEQ: AtomicU64 = AtomicU64::new(0);

struct E2eEnv {
    state_dir: PathBuf,
    league_dir: PathBuf,
    data_dir: PathBuf,
}

impl E2eEnv {
    fn new(tag: &str) -> Self {
        let id = E2E_SEQ.fetch_add(1, Ordering::Relaxed);
        let state_dir = std::env::temp_dir().join(format!(
            "poe2-e2e-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&state_dir);
        let league_dir = state_dir
            .join("leagues")
            .join("conquerors_of_wraeclast");
        fs::create_dir_all(&league_dir).expect("create league_dir");
        fs::create_dir_all(state_dir.join("ninja")).expect("create ninja dir");

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let data_dir = manifest_dir
            .parent()
            .expect("crates/")
            .parent()
            .expect("repo root")
            .join("data");

        let env = Self {
            state_dir,
            league_dir,
            data_dir,
        };
        env.seed_poe2db();
        env.seed_price_book();
        env
    }

    fn seed_poe2db(&self) {
        // Minimal realistic PoE2 1.0.1 poe2db covering Focus, Gloves (STR), Helmet (INT),
        // Amulet (5 distinct +3 Skill types sharing IncreaseSocketedGemLevel!), Ring,
        // Sceptre, Emerald Jewel, and One-Hand Mace.
        let db_json = r#"{
  "Focus": {
    "prefix": [
      {
        "family": "IncreaseSocketedGemLevel",
        "tags": ["caster", "gem"],
        "tiers": [
          { "ilvl": 33, "weight": 500, "weight_known": true, "str": "+1 to Level of all Spell Skills", "name": "Mage's" }
        ]
      },
      {
        "family": "BaseLocalDefences",
        "tags": ["defences", "energy_shield"],
        "tiers": [
          { "ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(81—90) to maximum Energy Shield", "name": "Incandescent" },
          { "ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(74—80) to maximum Energy Shield", "name": "Scintillating" }
        ]
      },
      {
        "family": "LocalIncreasedEnergyShieldPercent",
        "tags": ["defences", "energy_shield"],
        "tiers": [
          { "ilvl": 72, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unfaltering" },
          { "ilvl": 60, "weight": 1000, "weight_known": true, "str": "(79—91)% increased Energy Shield", "name": "Resplendent" }
        ]
      },
      {
        "family": "LocalIncreasedEnergyShieldPercentAndMana",
        "tags": ["defences", "energy_shield", "mana"],
        "tiers": [
          { "ilvl": 65, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield + +(27—32) to maximum Mana", "name": "Heavenly" }
        ]
      },
      {
        "family": "IncreasedMana",
        "tags": ["resource", "mana"],
        "tiers": [
          { "ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(150—164) to maximum Mana", "name": "Blue" }
        ]
      },
      {
        "family": "SpellDamage",
        "tags": ["caster_damage", "damage", "caster"],
        "tiers": [
          { "ilvl": 75, "weight": 800, "weight_known": true, "str": "(65—74)% increased Spell Damage", "name": "Runic" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "Intelligence",
        "tags": ["attribute"],
        "tiers": [
          { "ilvl": 74, "weight": 1000, "weight_known": true, "str": "+(31—33) to Intelligence", "name": "of the Genius" },
          { "ilvl": 44, "weight": 1000, "weight_known": true, "str": "+(21—24) to Intelligence", "name": "of the Philosopher" }
        ]
      },
      {
        "family": "ColdResistance",
        "tags": ["elemental", "cold", "resistance"],
        "tiers": [
          { "ilvl": 82, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Cold Resistance", "name": "of the Yeti" },
          { "ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Walrus" }
        ]
      },
      {
        "family": "FireResistance",
        "tags": ["elemental", "fire", "resistance"],
        "tiers": [
          { "ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Fire Resistance", "name": "of the Volcano" }
        ]
      },
      {
        "family": "ChaosResistance",
        "tags": ["chaos", "resistance"],
        "tiers": [
          { "ilvl": 81, "weight": 250, "weight_known": true, "str": "+(24—27)% to Chaos Resistance", "name": "of Bameth" }
        ]
      },
      {
        "family": "SpellCastSpeed",
        "tags": ["caster", "speed"],
        "tiers": [
          { "ilvl": 72, "weight": 1000, "weight_known": true, "str": "(26—31)% increased Cast Speed", "name": "of Mastery" }
        ]
      }
    ],
    "desecrated_prefix": [],
    "desecrated_suffix": [],
    "bloodmark": [
      { "side": "suffix", "family": "EldraSpell", "ilvl": 65, "weight": 1000, "weight_known": false, "str": "15% increased Spell Damage", "name": "of Eldra" }
    ],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  },
  "Amulet": {
    "prefix": [
      {
        "family": "IncreasedLife",
        "tags": ["resource", "life"],
        "tiers": [
          { "ilvl": 73, "weight": 1000, "weight_known": true, "str": "+(130—149) to maximum Life", "name": "Prime" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "IncreaseSocketedGemLevel",
        "tags": ["gem"],
        "tiers": [
          { "ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage" },
          { "ilvl": 45, "weight": 200, "weight_known": true, "str": "+2 to Level of all Spell Skills", "name": "of the Sorcerer" },
          { "ilvl": 1,  "weight": 400, "weight_known": true, "str": "+1 to Level of all Spell Skills", "name": "of the Apprentice" },
          { "ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Commander" },
          { "ilvl": 45, "weight": 200, "weight_known": true, "str": "+2 to Level of all Minion Skills", "name": "of the Leader" },
          { "ilvl": 1,  "weight": 400, "weight_known": true, "str": "+1 to Level of all Minion Skills", "name": "of the Shepherd" },
          { "ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Warlord" },
          { "ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Deadeye" },
          { "ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Trap Skills", "name": "of the Saboteur" }
        ]
      },
      {
        "family": "ColdResistance",
        "tags": ["elemental", "cold", "resistance"],
        "tiers": [
          { "ilvl": 82, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Cold Resistance", "name": "of the Yeti" },
          { "ilvl": 1,  "weight": 1000, "weight_known": true, "str": "+(6—10)% to Cold Resistance", "name": "of the Inuit" }
        ]
      }
    ],
    "desecrated_prefix": [],
    "desecrated_suffix": [],
    "bloodmark": [],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  },
  "Gloves (STR)": {
    "prefix": [
      {
        "family": "IncreasedLife",
        "tags": ["resource", "life"],
        "tiers": [
          { "ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's" },
          { "ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(100—119) to maximum Life", "name": "Vigorous" }
        ]
      },
      {
        "family": "LocalIncreasedPhysicalDamageReductionRating",
        "tags": ["defences", "armour"],
        "tiers": [
          { "ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(160—190) to Armour", "name": "Encased" }
        ]
      },
      {
        "family": "LocalIncreasedArmourPercentAndLife",
        "tags": ["defences", "armour", "life"],
        "tiers": [
          { "ilvl": 68, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Armour + +(42—49) to maximum Life", "name": "Crocodile's" }
        ]
      },
      {
        "family": "AddedLightningDamage",
        "tags": ["damage", "elemental", "lightning", "attack"],
        "tiers": [
          { "ilvl": 40, "weight": 1000, "weight_known": true, "str": "Adds (1—2) to (41—47) Lightning damage to Attacks", "name": "Shocking" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "Strength",
        "tags": ["attribute"],
        "tiers": [
          { "ilvl": 74, "weight": 1000, "weight_known": true, "str": "+(31—33) to Strength", "name": "of the Titan" }
        ]
      },
      {
        "family": "ChaosResistance",
        "tags": ["chaos", "resistance"],
        "tiers": [
          { "ilvl": 65, "weight": 250, "weight_known": true, "str": "+(20—23)% to Chaos Resistance", "name": "of Exile" }
        ]
      },
      {
        "family": "ItemFoundRarityIncrease",
        "tags": ["drop"],
        "tiers": [
          { "ilvl": 40, "weight": 500, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Archaeology" }
        ]
      }
    ],
    "desecrated_prefix": [],
    "desecrated_suffix": [],
    "bloodmark": [
      { "side": "suffix", "family": "EldraArmour", "ilvl": 65, "weight": 1000, "weight_known": false, "str": "20% increased Armour", "name": "of Eldra" }
    ],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  },
  "Helmet (INT)": {
    "prefix": [
      {
        "family": "BaseLocalDefences",
        "tags": ["defences", "energy_shield"],
        "tiers": [
          { "ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(74—85) to maximum Energy Shield", "name": "Incandescent" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "LightningResistance",
        "tags": ["elemental", "lightning", "resistance"],
        "tiers": [
          { "ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance", "name": "of the Lightning" }
        ]
      }
    ],
    "desecrated_prefix": [],
    "desecrated_suffix": [],
    "bloodmark": [],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  },
  "Ring": {
    "prefix": [
      {
        "family": "IncreasedLife",
        "tags": ["resource", "life"],
        "tiers": [
          { "ilvl": 73, "weight": 1000, "weight_known": true, "str": "+(80—89) to maximum Life", "name": "Vigorous" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "ColdResistance",
        "tags": ["elemental", "cold", "resistance"],
        "tiers": [
          { "ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Walrus" }
        ]
      }
    ],
    "desecrated_prefix": [
      { "side": "prefix", "family": "AmanamuMinion1", "lord": "amanamu", "ilvl": 65, "weight": 1000, "weight_known": false, "str": "Minions deal (20—25)% increased Damage if you've Hit Recently", "name": "Amanamu's" }
    ],
    "desecrated_suffix": [],
    "bloodmark": [],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  },
  "Sceptre": {
    "prefix": [
      {
        "family": "MinionDamage",
        "tags": ["minion", "damage"],
        "tiers": [
          { "ilvl": 75, "weight": 1000, "weight_known": true, "str": "Allies in your Presence deal (60—75)% increased Damage", "name": "Commander's" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "MinionAttackSpeed",
        "tags": ["minion", "speed"],
        "tiers": [
          { "ilvl": 75, "weight": 1000, "weight_known": true, "str": "Allies in your Presence have (20—25)% increased Attack Speed", "name": "of Command" }
        ]
      }
    ],
    "desecrated_prefix": [
      { "side": "prefix", "family": "UlamanSceptre", "lord": "ulaman", "ilvl": 65, "weight": 1000, "weight_known": false, "str": "Allies in your Presence gain (10—15)% of Damage as Extra Chaos Damage", "name": "Ulaman's" }
    ],
    "desecrated_suffix": [
      { "side": "suffix", "family": "AmanamuSceptre", "lord": "amanamu", "ilvl": 65, "weight": 1000, "weight_known": false, "str": "Minions have (20—30)% increased Critical Hit Chance", "name": "of Amanamu" }
    ],
    "bloodmark": [],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  },
  "Emerald Jewel": {
    "prefix": [
      {
        "family": "JewelBowDamage",
        "tags": ["damage", "attack"],
        "tiers": [
          { "ilvl": 1, "weight": 1000, "weight_known": true, "str": "(8—12)% increased Damage with Bows", "name": "Fletched" }
        ]
      }
    ],
    "suffix": [
      {
        "family": "JewelPoisonMag",
        "tags": ["chaos", "ailment"],
        "tiers": [
          { "ilvl": 1, "weight": 1000, "weight_known": true, "str": "(8—12)% increased Magnitude of Poison you inflict", "name": "of Venom" }
        ]
      }
    ],
    "desecrated_prefix": [],
    "desecrated_suffix": [],
    "bloodmark": [
      { "side": "prefix", "family": "SeviraJewel", "ilvl": 1, "weight": 1000, "weight_known": false, "str": "10% increased Damage while Leeching", "name": "Sevira's" }
    ],
    "essence": [],
    "perfect_essence": [],
    "breach": []
  }
}"#;
        fs::write(self.league_dir.join("poe2db_1_0.json"), db_json).expect("write poe2db");
    }

    fn seed_price_book(&self) {
        // Seed real NinjaClient disk cache (`ninja/Conquerors_of_Wraeclast/Currency.json`) so
        // `NinjaClient::load_cached_book` loads live-like currency prices 100% offline in 0ms!
        let ninja_dir = self
            .state_dir
            .join("ninja")
            .join("Conquerors_of_Wraeclast");
        fs::create_dir_all(&ninja_dir).expect("create ninja league dir");

        let currencies: &[(&str, &str, f64)] = &[
            ("divine", "Divine Orb", 1.0),
            ("chaos", "Chaos Orb", 0.04),
            ("exalted", "Exalted Orb", 0.004),
            ("greater-exalted-orb", "Greater Exalted Orb", 0.02),
            ("perfect-exalted-orb", "Perfect Exalted Orb", 0.20),
            ("greater-chaos-orb", "Greater Chaos Orb", 0.16),
            ("alchemy", "Orb of Alchemy", 0.01),
            ("annulment", "Orb of Annulment", 0.20),
            ("augmentation", "Orb of Augmentation", 0.002),
            ("regal", "Regal Orb", 0.01),
            ("armourers-scrap", "Armourer's Scrap", 0.003),
            ("artificers-orb", "Artificer's Orb", 0.02),
            ("greater-iron-rune", "Greater Iron Rune", 0.02),
            ("necrotic-catalyst", "Necrotic Catalyst", 0.03),
            ("incurable-hide", "Incurable Hide", 0.36),
            ("undying-hide", "Undying Hide", 0.80),
            ("bloodvial-of-eldra", "Bloodvial of Eldra", 1.20),
            ("bloodstone-of-sevira", "Bloodstone of Sevira", 1.50),
            ("omen-of-whittling", "Omen of Whittling", 2.40),
            ("omen-of-abyssal-echoes", "Omen of Abyssal Echoes", 2.80),
            ("omen-of-the-sovereign", "Omen of the Sovereign", 1.50),
            ("omen-of-the-liege", "Omen of the Liege", 1.50),
            ("omen-of-the-blackblooded", "Omen of the Blackblooded", 1.50),
            ("omen-of-dextral-exaltation", "Omen of Dextral Exaltation", 0.50),
            ("omen-of-sinistral-exaltation", "Omen of Sinistral Exaltation", 0.50),
            ("omen-of-dextral-necromancy", "Omen of Dextral Necromancy", 0.40),
            ("omen-of-sinistral-necromancy", "Omen of Sinistral Necromancy", 0.40),
            ("preserved-jawbone", "Preserved Jawbone", 0.08),
            ("preserved-rib", "Preserved Rib", 0.08),
            ("preserved-collarbone", "Preserved Collarbone", 0.08),
            ("void-flux", "Void Flux", 0.80),
        ];

        let items_json: Vec<serde_json::Value> = currencies
            .iter()
            .map(|(id, name, _)| serde_json::json!({ "id": id, "name": name }))
            .collect();
        let lines_json: Vec<serde_json::Value> = currencies
            .iter()
            .map(|(id, _, div)| serde_json::json!({ "id": id, "primaryValue": div }))
            .collect();
        let body_val = serde_json::json!({
            "core": {
                "primary": "divine",
                "rates": { "exalted": 250.0, "chaos": 25.0 }
            },
            "items": items_json,
            "lines": lines_json
        });
        let seed = |path: PathBuf, body: &serde_json::Value| {
            let cached = serde_json::json!({
                "fetched_at": chrono::Utc::now().to_rfc3339(),
                "etag": null,
                "body": body.to_string()
            });
            fs::write(path, cached.to_string()).expect("write ninja cache file");
        };
        // `pcb prices` downloads every category without a fresh file, so give each one an empty one.
        let empty = serde_json::json!({ "core": body_val["core"], "items": [], "lines": [] });
        for cat in poe2_core::market::EXCHANGE_TYPES
            .iter()
            .chain(poe2_core::market::UNIQUE_TYPES)
        {
            seed(ninja_dir.join(format!("{cat}.json")), &empty);
        }
        seed(ninja_dir.join("Currency.json"), &body_val);
        seed(
            self.state_dir.join("ninja").join("leagues.json"),
            &serde_json::json!([{ "name": "Conquerors of Wraeclast" }]),
        );
    }

    fn seed_poe2price_entries(&self, items: &[(&str, f64)]) {
        use poe2_craft_solver::{Poe2Db, parse_poe2_item};
        use poe2_merchant::local_model::{
            LocalFactorModel, extract_model_features, load_local_factor_model,
            save_local_factor_model_atomic,
        };
        use poe2_merchant::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let league = "Conquerors of Wraeclast";
        let pdb = Poe2Db::default();
        let mut model: LocalFactorModel = load_local_factor_model(&self.league_dir, league);
        for &(txt, div) in items {
            let Ok(parsed) = parse_poe2_item(txt, &pdb) else {
                continue;
            };
            if parsed.rarity.eq_ignore_ascii_case("Unique") {
                continue;
            }
            let feats = extract_model_features(txt, &parsed);
            let mod_factors: Vec<Poe2PriceModFactor> = feats
                .iter()
                .map(|(k, r)| {
                    let f = if k.contains("Energy Shield") || k.contains("Minion") || k.contains("Spirit") {
                        2.0
                    } else if k.contains("Intelligence") || k.contains("Stun") {
                        0.9
                    } else {
                        1.15
                    };
                    Poe2PriceModFactor {
                        factor: f,
                        text: k.replacen('#', &format!("{r}"), 1),
                    }
                })
                .collect();
            let est = Poe2PriceEstimate {
                price_ex: div * 250.0,
                price_div: div,
                confidence: 80,
                mod_factors,
                ..Default::default()
            };
            for i in 0..4u64 {
                model.observe_poe2price(
                    &parsed.slot_key,
                    &parsed.base_type,
                    &est,
                    now_s.saturating_sub(120) + i * 10,
                );
            }
        }
        save_local_factor_model_atomic(&self.league_dir, &model)
            .expect("seed native local factor model");
    }

    fn write_item(&self, name: &str, text: &str) -> PathBuf {
        let p = self.state_dir.join(name);
        fs::write(&p, text).expect("write item fixture");
        p
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pcb"));
        c.arg("--data-dir")
            .arg(&self.data_dir)
            .arg("--state-dir")
            .arg(&self.state_dir)
            // A proxy nobody listens on: a command that still tries the internet cannot reach it.
            .env("ALL_PROXY", "http://127.0.0.1:9");
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().expect("spawn pcb")
    }

    fn run_with_stdin(&self, args: &[&str], stdin_bytes: &[u8]) -> Output {
        let mut child = self
            .cmd()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn pcb with stdin");
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(stdin_bytes).expect("write stdin");
        }
        child.wait_with_output().expect("wait pcb")
    }
}

impl Drop for E2eEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.state_dir);
    }
}

const FOCUS_CTRL_ALT_C: &str = "\
Item Class: Foci
Rarity: Rare
Rapture Emblem
Sacred Focus
--------
Energy Shield: 212 (augmented)
--------
Requires: Level 75, 103 (augmented) Int
--------
Item Level: 82
--------
{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }
+76(74-80) to maximum Energy Shield
{ Prefix Modifier \"Blue\" (Tier: 1) — Mana }
+164(150-164) to maximum Mana
{ Prefix Modifier \"Heavenly\" (Tier: 2) — Mana, Energy Shield }
35(33-38)% increased Energy Shield
+31(27-32) to maximum Mana
{ Suffix Modifier \"of the Philosopher\" (Tier: 4) — Attribute }
+23(21-24) to Intelligence
{ Suffix Modifier \"of Bameth\" (Tier: 1) — Chaos, Resistance }
+27(24-27)% to Chaos Resistance
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+35(31-35)% to Fire Resistance";

const VEILED_BREACH_RING: &str = "\
Item Class: Rings
Rarity: Rare
Bramble Knot
Breach Ring
--------
Quality (Minion Modifiers): +40% (augmented)
--------
Item Level: 82
--------
Maximum Quality is 50% (implicit)
--------
{ Prefix Modifier \"Vigorous\" (Tier: 1) — Life }
+84(80-89) to maximum Life
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
{ Suffix Modifier \"of the Walrus\" (Tier: 2) — Cold, Resistance }
+39(36-40)% to Cold Resistance";

const UNCORRUPTED_UNIQUE_BELT: &str = "\
Item Class: Belts
Rarity: Unique
Molten Tenet
Plate Belt
--------
Requires: Level 24
--------
Item Level: 80
--------
{ Implicit Modifier — Armour }
+175(140-180) to Armour
--------
{ Unique Modifier — Attribute }
+20(10-20) to Strength
{ Unique Modifier — Fire, Resistance }
+47(25-50)% to Fire Resistance";

const MAGIC_HELM: &str = "\
Item Class: Helmets
Rarity: Magic
Ancestral Tiara of the Lightning
--------
Energy Shield: 109
--------
Item Level: 80
--------
{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Lightning, Resistance }
+38(36-40)% to Lightning Resistance";

const NORMAL_EXCEPTIONAL_MACE: &str = "\
Item Class: One Hand Maces
Rarity: Normal
Exceptional Crown Mace
--------
Quality: +23% (augmented)
Physical Damage: 50-103 (augmented)
--------
Item Level: 82";

const STR_GLOVES_JEWEL_SOCKET: &str = "\
Item Class: Gloves
Rarity: Rare
Vengeance Touch
Ornate Mitts
--------
Quality: +20% (augmented)
Armour: 591 (augmented)
--------
Sockets: S J
--------
Item Level: 79
--------
Destroys all Augment Sockets on the item to create a Jewel Socket (rune)
--------
{ Prefix Modifier \"Crocodile's\" (Tier: 1) — Life, Armour }
42(39-42)% increased Armour
+44(42-49) to maximum Life
{ Prefix Modifier \"Encased\" (Tier: 1) — Armour }
+176(160-190) to Armour
{ Prefix Modifier \"Shocking\" (Tier: 3) — Lightning, Attack }
Adds 2(1-2) to 42(41-47) Lightning damage to Attacks
{ Suffix Modifier \"of Exile\" (Tier: 2) — Chaos, Resistance }
+23(20-23)% to Chaos Resistance
{ Suffix Modifier \"of the Titan\" (Tier: 1) — Attribute }
+31(31-33) to Strength
{ Suffix Modifier \"of Archaeology\" (Tier: 1) }
16(15-18)% increased Rarity of Items found";

const SCEPTRE_I82: &str = "\
Item Class: Sceptres
Rarity: Rare
Hypnotic Bane
Omen Sceptre
--------
Spirit: 100
--------
Item Level: 82
--------
Allies in your Presence deal 68% increased Damage
Allies in your Presence have 22% increased Attack Speed";

const EMERALD_JEWEL_I80: &str = "\
Item Class: Jewels
Rarity: Rare
Rapture Glisten
Emerald
--------
Item Level: 80
--------
10% increased Damage with Bows
10% increased Magnitude of Poison you inflict";

const CURRENCY_DIVINE: &str = "\
Item Class: Stackable Currency
Rarity: Currency
Divine Orb
--------
Stack Size: 10/20";

#[test]
fn e2e_advise_determinism_veiled_unique_magic_normal_and_stdin() {
    let env = E2eEnv::new("advise_core");
    env.seed_poe2price_entries(&[
        (FOCUS_CTRL_ALT_C, 0.70),
        (VEILED_BREACH_RING, 12.0),
        (UNCORRUPTED_UNIQUE_BELT, 3.2),
        (MAGIC_HELM, 0.02),
    ]);

    // 1. Focus determinism across 3 separate OS processes + dropped-move warning when offline
    let f_focus = env.write_item("focus.txt", FOCUS_CTRL_ALT_C);
    let mut jsons = Vec::new();
    for _ in 0..3 {
        let out = env.run(&[
            "advise",
            "--file",
            f_focus.to_str().unwrap(),
            "--no-live",
            "--no-log",
            "--json",
        ]);
        assert!(
            out.status.success(),
            "advise focus failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid advise JSON");
        jsons.push(v);
    }
    assert_eq!(jsons[0]["verdict"]["move_id"], jsons[1]["verdict"]["move_id"]);
    assert_eq!(jsons[1]["verdict"]["move_id"], jsons[2]["verdict"]["move_id"]);
    // Native LocalFactorModel scores both Stage A and Stage C deterministically offline
    assert!(
        jsons[0]["pricing"]["fair_div"].as_f64().unwrap_or(0.0) > 0.0,
        "expected positive native Stage A valuation on trained Focus slot"
    );
    assert_eq!(
        jsons[0]["alternatives"].as_array().map(|a| a.len()),
        jsons[1]["alternatives"].as_array().map(|a| a.len()),
        "Stage C native move evaluation must be deterministic across processes"
    );

    // 2. Stdin piping matches --file identically
    let out_stdin = env.run_with_stdin(
        &["advise", "--stdin", "--no-live", "--no-log", "--json"],
        FOCUS_CTRL_ALT_C.as_bytes(),
    );
    assert!(out_stdin.status.success());
    let v_stdin: serde_json::Value = serde_json::from_slice(&out_stdin.stdout).unwrap();
    assert_eq!(v_stdin["verdict"]["move_id"], jsons[0]["verdict"]["move_id"]);

    // 3. Veiled Breach Ring -> UNVEIL + is_desecrated == true + is_corrupted == false
    let f_ring = env.write_item("ring.txt", VEILED_BREACH_RING);
    let out_ring = env.run(&[
        "advise",
        "--file",
        f_ring.to_str().unwrap(),
        "--no-live",
        "--no-log",
        "--json",
    ]);
    assert!(out_ring.status.success());
    let v_ring: serde_json::Value = serde_json::from_slice(&out_ring.stdout).unwrap();
    assert_eq!(v_ring["verdict"]["badge"], "UNVEIL");
    assert_eq!(v_ring["is_desecrated"], true, "veiled item must set is_desecrated=true");
    assert_eq!(v_ring["is_corrupted"], false);

    // 4. Uncorrupted Unique Belt -> is_corrupted == false (never falsely marked Corrupted!)
    let f_uniq = env.write_item("uniq.txt", UNCORRUPTED_UNIQUE_BELT);
    let out_uniq = env.run(&[
        "advise",
        "--file",
        f_uniq.to_str().unwrap(),
        "--no-live",
        "--no-log",
        "--json",
    ]);
    assert!(out_uniq.status.success());
    let v_uniq: serde_json::Value = serde_json::from_slice(&out_uniq.stdout).unwrap();
    assert_eq!(v_uniq["is_corrupted"], false, "uncorrupted Unique must NOT be flagged corrupted");

    // 5. Magic Helmet -> max_prefixes == 1, max_suffixes == 1 (never 3/3!)
    let f_magic = env.write_item("magic.txt", MAGIC_HELM);
    let out_magic = env.run(&[
        "advise",
        "--file",
        f_magic.to_str().unwrap(),
        "--no-live",
        "--no-log",
        "--json",
    ]);
    assert!(out_magic.status.success());
    let v_magic: serde_json::Value = serde_json::from_slice(&out_magic.stdout).unwrap();
    assert_eq!(v_magic["max_prefixes"], 1);
    assert_eq!(v_magic["max_suffixes"], 1);

    // 6. Normal Exceptional Mace -> CHECK (Normal base unsupported, never VENDOR or rate-limited lie)
    let f_norm = env.write_item("norm.txt", NORMAL_EXCEPTIONAL_MACE);
    let out_norm = env.run(&[
        "advise",
        "--file",
        f_norm.to_str().unwrap(),
        "--no-live",
        "--no-log",
        "--json",
    ]);
    assert!(out_norm.status.success());
    let v_norm: serde_json::Value = serde_json::from_slice(&out_norm.stdout).unwrap();
    assert_eq!(v_norm["verdict"]["badge"], "CHECK");
    assert!(
        v_norm["verdict"]["transparent_summary"]
            .as_str()
            .unwrap_or("")
            .contains("Normal"),
        "expected Normal-base message, got: {}",
        v_norm["verdict"]["transparent_summary"]
    );
}

#[test]
fn e2e_advise_and_price_item_garbage_and_currency_rejection() {
    let env = E2eEnv::new("garbage_and_price");
    let f_empty = env.write_item("empty.txt", "");
    let f_chat = env.write_item("chat.txt", "wtb 5 div fast");
    let f_curr = env.write_item("divine.txt", CURRENCY_DIVINE);

    for bad_file in [&f_empty, &f_chat, &f_curr] {
        let out_adv = env.run(&["advise", "--file", bad_file.to_str().unwrap(), "--no-live", "--no-log"]);
        assert!(
            !out_adv.status.success(),
            "advise must fail on {}",
            bad_file.display()
        );
    }

    // price-item MUST also reject Rarity: Currency (Divine Orb) with non-zero exit!
    let out_pi = env.run(&["price-item", "--file", f_curr.to_str().unwrap(), "--no-live"]);
    assert!(
        !out_pi.status.success(),
        "price-item must reject Currency item, stdout={}",
        String::from_utf8_lossy(&out_pi.stdout)
    );

    // price-item vs advise finish-cost parity on unfinished Sacred Focus
    env.seed_poe2price_entries(&[(FOCUS_CTRL_ALT_C, 0.70)]);
    let f_focus = env.write_item("focus.txt", FOCUS_CTRL_ALT_C);
    let pi_out = env.run(&[
        "price-item",
        "--file",
        f_focus.to_str().unwrap(),
        "--no-live",
        "--json",
    ]);
    let adv_out = env.run(&[
        "advise",
        "--file",
        f_focus.to_str().unwrap(),
        "--no-live",
        "--no-log",
        "--json",
    ]);
    assert!(pi_out.status.success());
    assert!(adv_out.status.success());
    let pi_json: serde_json::Value = serde_json::from_slice(&pi_out.stdout).unwrap();
    let adv_json: serde_json::Value = serde_json::from_slice(&adv_out.stdout).unwrap();
    let pi_fair = pi_json["fair_div"].as_f64().unwrap();
    let adv_fair = adv_json["pricing"]["fair_div"].as_f64().unwrap();
    assert!(
        (pi_fair - adv_fair).abs() < 1e-4,
        "price-item ({pi_fair}) and advise ({adv_fair}) must match exactly"
    );
}

#[test]
fn e2e_legal_moves_poe2_1_0_mechanics_invariants() {
    let env = E2eEnv::new("legal_moves");

    // 1. Magic Helm MUST list Patch 0.5/1.0 Orb of Alchemy (Normal or Magic -> 4-mod Rare)
    let f_magic = env.write_item("magic.txt", MAGIC_HELM);
    let out_m = env.run(&["legal-moves", "--file", f_magic.to_str().unwrap(), "--json"]);
    assert!(out_m.status.success());
    let vm: serde_json::Value = serde_json::from_slice(&out_m.stdout).unwrap();
    let magic_moves = vm["legal_moves"].as_array().unwrap();
    assert!(
        magic_moves.iter().any(|m| {
            m["kind"].as_str() == Some("ALCHEMY")
                && m["name"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .contains("alchemy")
        }),
        "PoE2 1.0 Orb of Alchemy MUST appear as legal on a Magic item!"
    );

    // 2. Uncorrupted Unique Belt -> corrupted == false
    let f_uniq = env.write_item("uniq.txt", UNCORRUPTED_UNIQUE_BELT);
    let out_u = env.run(&["legal-moves", "--file", f_uniq.to_str().unwrap(), "--json"]);
    assert!(out_u.status.success());
    let vu: serde_json::Value = serde_json::from_slice(&out_u.stdout).unwrap();
    assert_eq!(vu["corrupted"], false, "uncorrupted Unique must not report corrupted=true");

    // 3. STR Gloves with Jewel Socket (`S J`) -> Eldra + Whittling legal, 0 finish cost, no "+31 Int" lie
    let f_gloves = env.write_item("gloves.txt", STR_GLOVES_JEWEL_SOCKET);
    let out_g = env.run(&["legal-moves", "--file", f_gloves.to_str().unwrap()]);
    assert!(out_g.status.success());
    let txt_g = String::from_utf8_lossy(&out_g.stdout);
    assert!(
        !txt_g.contains("+31 Int"),
        "STR gloves must not mislabel +31 Strength as +31 Int:\n{txt_g}"
    );
    assert!(
        txt_g.contains("Eldra"),
        "unfractured i79 Gloves must include Bloodvial of Eldra:\n{txt_g}"
    );
    assert!(
        txt_g.contains("Whittling"),
        "unfractured i79 Gloves must include Omen of Whittling:\n{txt_g}"
    );

    // 4. i82 Sceptre -> includes Abyssal Lord Omens (Jawbone!)
    let f_scep = env.write_item("sceptre.txt", SCEPTRE_I82);
    let out_s = env.run(&["legal-moves", "--file", f_scep.to_str().unwrap()]);
    assert!(out_s.status.success());
    let txt_s = String::from_utf8_lossy(&out_s.stdout);
    assert!(
        txt_s.contains("Sovereign") || txt_s.contains("Liege") || txt_s.contains("Blackblooded"),
        "i82 Sceptre must surface Abyssal Lord Omens:\n{txt_s}"
    );

    // 5. i80 Emerald Jewel -> includes Bloodstone of Sevira
    let f_jewel = env.write_item("jewel.txt", EMERALD_JEWEL_I80);
    let out_j = env.run(&["legal-moves", "--file", f_jewel.to_str().unwrap()]);
    assert!(out_j.status.success());
    let txt_j = String::from_utf8_lossy(&out_j.stdout);
    assert!(
        txt_j.contains("Sevira"),
        "i80 Emerald Jewel must include Bloodstone of Sevira:\n{txt_j}"
    );
}

#[test]
fn e2e_odds_sweetspot_amulet_minion_t1_and_missing_price_warnings() {
    let env = E2eEnv::new("odds_sweetspot");

    // 1. Amulet +3 Minion Skills MUST be T1 (even though Spell/Trap/Melee/Proj share IncreaseSocketedGemLevel)
    let out_odds = env.run(&[
        "odds",
        "--slot",
        "Amulet",
        "--target",
        "Minion",
        "--side",
        "suffix",
        "--ilvl",
        "82",
        "--max-tier",
        "1",
        "--json",
    ]);
    assert!(
        out_odds.status.success(),
        "odds failed: {}",
        String::from_utf8_lossy(&out_odds.stderr)
    );
    let vo: serde_json::Value = serde_json::from_slice(&out_odds.stdout).unwrap();
    assert!(
        vo["hit_prob"].as_f64().unwrap_or(0.0) > 0.0,
        "Amulet +3 Minion must match --max-tier 1: {vo}"
    );
    assert_eq!(vo["matched_mods"][0]["tier"], 1);

    let out_sw = env.run(&[
        "sweetspot",
        "--slot",
        "Amulet",
        "--target",
        "Minion",
        "--side",
        "suffix",
        "--max-tier",
        "1",
    ]);
    assert!(out_sw.status.success());
    let sw_txt = String::from_utf8_lossy(&out_sw.stdout);
    assert!(
        !sw_txt.contains("No matching target modifiers"),
        "sweetspot Amulet Minion T1 must find matches:\n{sw_txt}"
    );

    // 2. Missing currency prices -> human stdout prints Unavailable + WARN (never silent 0.00d!)
    let _ = fs::remove_dir_all(env.state_dir.join("ninja"));
    fs::create_dir_all(env.state_dir.join("ninja")).unwrap();
    let out_miss = env.run(&[
        "odds",
        "--slot",
        "Amulet",
        "--target",
        "Minion",
        "--side",
        "suffix",
        "--ilvl",
        "82",
        "--grade",
        "perfect",
    ]);
    assert!(out_miss.status.success());
    let miss_txt = String::from_utf8_lossy(&out_miss.stdout);
    assert!(
        miss_txt.contains("Unavailable") && miss_txt.contains("WARN:"),
        "missing prices must show Unavailable + WARN in human output:\n{miss_txt}"
    );
}

#[test]
fn e2e_regex_recipes_model_unveil_mcp_and_daily_cockpit() {
    let env = E2eEnv::new("power_workflows");

    // 1. Regex 50-char budget: bounded to PoE2 tier <= 16, disjoint matched/dropped
    let out_rx = env.run(&[
        "regex",
        "--min-tier",
        "15",
        "--min-rarity",
        "80",
        "--avoid",
        "temporal,burning,elemental weakness",
        "--json",
    ]);
    assert!(out_rx.status.success());
    let vrx: serde_json::Value = serde_json::from_slice(&out_rx.stdout).unwrap();
    let rx_str = vrx["regex"].as_str().unwrap_or("");
    assert!(
        !rx_str.contains("[2-9]\\d") && !rx_str.contains("[1-9]\\d\\d"),
        "Waystone tier regex must be bounded to PoE2 max tier 16: {rx_str}"
    );
    let matched: Vec<&str> = vrx["matched_avoid"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x.as_str())
        .collect();
    let dropped: Vec<&str> = vrx["dropped_avoid"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x.as_str())
        .collect();
    for d in &dropped {
        assert!(
            !matched.contains(d),
            "dropped avoid '{d}' must not also appear in matched_avoid"
        );
    }

    // 2. Recipes validate + offline JSON zero ROI + concise table without inline raw URLs
    assert!(env.run(&["recipes", "--validate"]).status.success());
    let out_rec_j = env.run(&["recipes", "--slot", "Ring", "--json"]);
    assert!(out_rec_j.status.success());
    let vrec: serde_json::Value = serde_json::from_slice(&out_rec_j.stdout).unwrap();
    let rec_list = vrec["results"]
        .as_array()
        .expect("results array in RecipeEvalSheet JSON");
    assert!(!rec_list.is_empty());
    for r in rec_list {
        assert_eq!(r["expected_profit_div"].as_f64().unwrap(), 0.0);
        assert_eq!(r["roi_pct"].as_f64().unwrap(), 0.0);
    }
    let out_rec_txt = env.run(&["recipes", "--slot", "Ring"]);
    assert!(out_rec_txt.status.success());
    assert!(
        !String::from_utf8_lossy(&out_rec_txt.stdout).contains("https://www.pathofexile.com"),
        "default recipes table should omit 1000-char inline URLs unless --urls passed"
    );

    // 3. Model override --clear-synergy + corrupt JSON refusal
    assert!(
        env.run(&[
            "model",
            "override",
            "--slot",
            "Ring",
            "--synergy",
            "--require",
            "+# to maximum Life",
            "--mult",
            "1.5",
        ])
        .status
        .success()
    );
    assert!(
        env.run(&["model", "override", "--clear-synergy", "1"])
            .status
            .success()
    );
    let ov_path = env.league_dir.join("model_overrides.json");
    fs::write(&ov_path, "{ broken json !!!").unwrap();
    let out_bad_ov = env.run(&[
        "model",
        "override",
        "--slot",
        "Ring",
        "--mod-key",
        "+# to maximum Life",
        "--mult",
        "2.0",
    ]);
    assert!(!out_bad_ov.status.success(), "corrupt model_overrides.json must fail");
    assert_eq!(
        fs::read_to_string(&ov_path).unwrap(),
        "{ broken json !!!",
        "corrupt model_overrides.json must remain intact on disk"
    );

    // 4. MCP stdio handles Windows UTF-8 BOM + catches Recombinator, Prismatic, Alteration spam
    let mcp_payload = "\u{FEFF}{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"e2e\",\"version\":\"1\"}}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"pcb_check_crafting_claim\",\"arguments\":{\"claim\":\"Use a Recombinator and Prismatic Catalyst then Alteration spam\"}}}\n";
    let out_mcp = env.run_with_stdin(&["mcp"], mcp_payload.as_bytes());
    assert!(out_mcp.status.success());
    let mcp_stdout = String::from_utf8_lossy(&out_mcp.stdout);
    let mcp_lines: Vec<serde_json::Value> = mcp_stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid JSON-RPC response"))
        .collect();
    assert_eq!(mcp_lines.len(), 2);
    assert!(mcp_lines[0].get("error").is_none(), "UTF-8 BOM must not cause -32700 parse error");
    let claim_body = mcp_lines[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(claim_body.contains("poe1_recombinator"));
    assert!(claim_body.contains("poe1_prismatic_catalyst"));
    assert!(
        claim_body.contains("poe1_orb_of_alteration"),
        "Alteration spam must be caught by MCP claim guard: {claim_body}"
    );

    // 5. Daily cockpit JSON & zero `-0.00 div`
    let out_state = env.run(&["state", "--json"]);
    assert!(out_state.status.success());
    let _: serde_json::Value = serde_json::from_slice(&out_state.stdout).unwrap();
    let out_state_txt = env.run(&["state"]);
    assert!(!String::from_utf8_lossy(&out_state_txt.stdout).contains("-0.00"));
    assert!(env.run(&["runs", "--limit", "5", "--json"]).status.success());
    let t0 = Instant::now();
    let out_prices = env.run(&["prices", "--search", "Divine", "--json"]);
    assert!(out_prices.status.success());
    assert!(String::from_utf8_lossy(&out_prices.stdout).contains("Divine Orb"));
    assert!(
        t0.elapsed().as_secs() < 5,
        "prices must come from the seeded cache, not poe.ninja (one request per second)"
    );
    assert!(env.run(&["last", "--json"]).status.success());
    assert!(env.run(&["session", "--json"]).status.success());
    assert!(env.run(&["test-filter"]).status.success());
    assert!(env.run(&["--skill", "traps"]).status.success());

    // 6. Unveil accepts --file alias (consistent with advise / price-item)
    let f_veiled = env.write_item("veiled.txt", VEILED_BREACH_RING);
    let out_uv = env.run(&[
        "unveil",
        "--file",
        f_veiled.to_str().unwrap(),
        "--choice",
        "+80 to maximum Life",
    ]);
    // 1 choice -> cleanly exits non-zero (must not panic)
    assert!(!out_uv.status.success());
}

#[test]
fn e2e_cached_merchant_and_craft_stash_run_fast_offline_and_preserve_good_sheets() {
    let env = E2eEnv::new("cached_preservation");

    // Seed config + merchant_item_cache + existing good reprice_sheet (1 CUT item)
    fs::write(
        env.league_dir.join("craft_stash_config.json"),
        r#"{"account":"TestAcct#1234","tabs":["999"],"merchant_tabs":["5d"]}"#,
    )
    .unwrap();
    fs::write(
        env.league_dir.join("merchant_item_cache.json"),
        r#"{
  "m1": {
    "id": "m1",
    "tab": "5d",
    "x": 0, "y": 0, "w": 2, "h": 2,
    "price_amount": 5.0,
    "price_currency": "divine",
    "price_tag": "5 divine",
    "indexed_utc": "2026-12-24T00:00:00Z",
    "name": "Rapture Emblem",
    "base_type": "Sacred Focus",
    "rarity": "Rare",
    "ilvl": 82,
    "item_text": "Item Class: Foci\nRarity: Rare\nRapture Emblem\nSacred Focus\n--------\nItem Level: 82\n--------\n+76 to maximum Energy Shield"
  }
}"#,
    )
    .unwrap();
    let mut tabs_map = std::collections::HashMap::new();
    tabs_map.insert(
        "5d".to_string(),
        poe2_merchant::RepriceTabMeta {
            name: "5d".into(),
            grid: 12,
            total: 1,
            cut: 1,
            raise: 0,
            craft: 0,
            hold: 0,
        },
    );
    let prior_sheet = poe2_merchant::RepriceSheet {
        schema_version: Some(1),
        at_utc: "2026-12-26T21:00:00Z".into(),
        account: Some("TestAcct#1234".into()),
        tabs: tabs_map,
        items: vec![poe2_merchant::RepriceItem {
            id: "m1".into(),
            tab: "5d".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            name: "Rapture Emblem".into(),
            base: "Sacred Focus".into(),
            current_price: "5d".into(),
            new_price: "3d".into(),
            action: "CUT".into(),
            reason: "Previously priced fair 3.2d".into(),
            age_hours: 48.0,
            inflation_bleed_pct: None,
        }],
        done_ids: Vec::new(),
        grid_rect: None,
    };
    fs::write(
        env.league_dir.join("reprice_sheet.json"),
        serde_json::to_string_pretty(&prior_sheet).unwrap(),
    )
    .unwrap();

    // Run `pcb merchant --cached --json` with NO poe2price binary / NO cache -> MUST run fast (<5s)
    // and PRESERVE the prior priced CUT verdict instead of wiping the sheet to HOLD!
    let t0 = Instant::now();
    let out_m = env.run(&["merchant", "--cached", "--json"]);
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(
        out_m.status.success(),
        "merchant --cached failed: {}",
        String::from_utf8_lossy(&out_m.stderr)
    );
    assert!(
        elapsed_ms < 5_000,
        "merchant --cached took {elapsed_ms}ms (must be offline/fast, not 10s+ poe2price storm)"
    );
    let vm: serde_json::Value = serde_json::from_slice(&out_m.stdout).unwrap();
    let cut_count = vm["tabs"][0]["cut"]
        .as_u64()
        .or_else(|| vm["tabs"][0]["summary"]["cut"].as_u64())
        .unwrap_or(0);
    assert_eq!(
        cut_count, 1,
        "merchant --cached must preserve prior priced CUT sheet when offline pricer unavailable: {vm}"
    );
}
