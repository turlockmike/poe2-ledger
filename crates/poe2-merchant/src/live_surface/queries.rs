//! Verified PoE2 1.0 Trade2 stat IDs, declarative query specs per slot (`<= 4` unauth stat
//! filters), active spec tag enumeration, and obsolete tag pruning.

#![forbid(unsafe_code)]

use crate::live_surface::types::{SLOT_TWO_HAND_SWORD, SurfaceListing, SurfaceQueryMeta};
use poe2_craft_solver::state::{
    SLOT_AMULET, SLOT_BELT, SLOT_BODY, SLOT_BOOTS, SLOT_BOW, SLOT_CROSSBOW, SLOT_FOCUS,
    SLOT_GLOVES, SLOT_HELMET, SLOT_JEWEL, SLOT_QUARTERSTAFF, SLOT_QUIVER, SLOT_RING, SLOT_SCEPTRE,
    SLOT_SHIELD, SLOT_WAND,
};
use std::collections::HashSet;

/// All 23 canonical PoE2 1.0 high-value slots with configured Live Trade2 Slot Surfaces.
pub const SUPPORTED_SURFACE_SLOTS: &[&str] = &[
    "Boots (INT)",
    "Boots (DEX/INT)",
    "Gloves (INT)",
    "Gloves (STR)",
    "Gloves (STR/DEX)",
    "Gloves (STR/INT)",
    "Gloves (DEX/INT)",
    "Helmet (INT)",
    "Focus",
    "Tower Shield",
    "Crest Shield",
    "Body Armour (INT)",
    "Amulet",
    "Two-Hand Sword",
    "Crossbow",
    "Sceptre",
    "Ring",
    "Belt",
    "Wand",
    "Quarterstaff",
    "Bow",
    "Quiver",
    "Sapphire Jewel",
    "Ruby Jewel",
    "Emerald Jewel",
];

// Verified PoE2 1.0 Trade2 stat IDs (sourced from local trade2_stats.json)
pub(crate) const STAT_MOVEMENT_SPEED: &str = "pseudo.pseudo_increased_movement_speed";
pub(crate) const STAT_HORROR_CRAFT: &str = "crafted.stat_2081918629";
pub(crate) const STAT_MINION_LVL_EXP: &str = "explicit.stat_2162097452";
pub(crate) const STAT_MINION_LVL_DES: &str = "desecrated.stat_2162097452";
pub(crate) const STAT_MINION_LVL_FRAC: &str = "fractured.stat_2162097452";
pub(crate) const STAT_SPELL_LVL_EXP: &str = "explicit.stat_124131830";
pub(crate) const STAT_SPELL_LVL_FRAC: &str = "fractured.stat_124131830";
pub(crate) const STAT_MELEE_LVL_EXP: &str = "explicit.stat_9187492";
pub(crate) const STAT_MELEE_LVL_FRAC: &str = "fractured.stat_9187492";
pub(crate) const STAT_ATTACK_LVL_EXP: &str = "explicit.stat_3035140377";
pub(crate) const STAT_ATTACK_LVL_CRAFT: &str = "crafted.stat_3035140377";
pub(crate) const STAT_PROJ_LVL_EXP: &str = "explicit.stat_1202301673";
pub(crate) const STAT_PROJ_LVL_FRAC: &str = "fractured.stat_1202301673";
pub(crate) const STAT_PROJ_SPEED_EXP: &str = "explicit.stat_3759663284";
pub(crate) const STAT_BOW_SKILL_DMG_EXP: &str = "explicit.stat_1241625305";
pub(crate) const STAT_ULAMAN_PROJ_BOW_DES: &str = "desecrated.stat_414821772";
pub(crate) const STAT_ULAMAN_PROJ_BOW_EXP: &str = "explicit.stat_414821772";
pub(crate) const STAT_ATK_CRIT_DMG_EXP: &str = "explicit.stat_3714003708";
pub(crate) const STAT_GRENADE_DOUBLE_DES: &str = "desecrated.stat_538981065";
pub(crate) const STAT_GRENADE_CD_DES: &str = "desecrated.stat_2250681686";
pub(crate) const STAT_SPIRIT_EXP: &str = "explicit.stat_3981240776";
pub(crate) const STAT_SPIRIT_DES: &str = "desecrated.stat_3981240776";
pub(crate) const STAT_SPIRIT_FRAC: &str = "fractured.stat_3981240776";
pub(crate) const STAT_LIGHTNING_SPELL_LVL_EXP: &str = "explicit.stat_1545858329";
pub(crate) const STAT_LIGHTNING_SPELL_LVL_FRAC: &str = "fractured.stat_1545858329";
pub(crate) const STAT_FIRE_SPELL_LVL_EXP: &str = "explicit.stat_591105508";
pub(crate) const STAT_FIRE_SPELL_LVL_FRAC: &str = "fractured.stat_591105508";
pub(crate) const STAT_COLD_SPELL_LVL_EXP: &str = "explicit.stat_2254480358";
pub(crate) const STAT_PHYS_SPELL_LVL_EXP: &str = "explicit.stat_1600707273";
pub(crate) const STAT_CAST_SPEED_EXP: &str = "explicit.stat_2891184298";
pub(crate) const STAT_ATK_SPEED_EXP: &str = "explicit.stat_681332047";
pub(crate) const STAT_SPELL_CRIT_CHANCE_EXP: &str = "explicit.stat_737908626";
pub(crate) const STAT_SPELL_CRIT_DMG_EXP: &str = "explicit.stat_274716455";
pub(crate) const STAT_CRIT_CHANCE_EXP: &str = "explicit.stat_587431675";
pub(crate) const STAT_CRIT_DMG_EXP: &str = "explicit.stat_3556824919";
pub(crate) const STAT_PCT_MAX_ES_EXP: &str = "explicit.stat_2482852589";
pub(crate) const STAT_MELEE_DMG_EXP: &str = "explicit.stat_1002362373";
pub(crate) const STAT_BOW_DMG_EXP: &str = "explicit.stat_4188894176";
pub(crate) const STAT_CHARM_SLOTS_IMP: &str = "implicit.stat_1416292992";
pub(crate) const STAT_CHARM_SLOTS_EXP: &str = "explicit.stat_554899692";
pub(crate) const STAT_CHARM_SLOTS_FRAC: &str = "fractured.stat_554899692";
pub(crate) const STAT_FLAT_PHYS_ATK_EXP: &str = "explicit.stat_3032590688";
pub(crate) const STAT_FLAT_LIGHT_ATK_EXP: &str = "explicit.stat_1754445556";
pub(crate) const STAT_FLAT_FIRE_ATK_EXP: &str = "explicit.stat_1573130764";
pub(crate) const STAT_FLAT_COLD_ATK_EXP: &str = "explicit.stat_4067062424";
pub(crate) const STAT_FIRE_DMG_INC_EXP: &str = "explicit.stat_3962278098";
pub(crate) const STAT_COLD_DMG_INC_EXP: &str = "explicit.stat_3291658075";
pub(crate) const STAT_LIGHT_DMG_INC_EXP: &str = "explicit.stat_2231156303";
pub(crate) const STAT_MINION_SPEED_EXP: &str = "explicit.stat_3091578504";
pub(crate) const STAT_PCT_SPIRIT_EXP: &str = "explicit.stat_3984865854";
pub(crate) const STAT_ALLY_ATK_SPEED_EXP: &str = "explicit.stat_1998951374";
pub(crate) const STAT_MINION_CRIT_CHANCE_EXP: &str = "explicit.stat_491450213";
pub(crate) const STAT_MINION_CRIT_DMG_EXP: &str = "explicit.stat_1854213750";
pub(crate) const STAT_MINION_ALL_RES_EXP: &str = "explicit.stat_1423639565";
pub(crate) const STAT_MINION_LIFE_EXP: &str = "explicit.stat_770672621";
pub(crate) const STAT_MINION_AOE_EXP: &str = "explicit.stat_3811191316";
pub(crate) const STAT_MINION_DMG_EXP: &str = "explicit.stat_1589917703";
pub(crate) const STAT_OFFERING_DUR_EXP: &str = "explicit.stat_2957407601";
pub(crate) const STAT_MELEE_SPLASH_CRAFT: &str = "crafted.stat_3249412463";
pub(crate) const STAT_MELEE_SPLASH_EXP: &str = "explicit.stat_3249412463";
pub(crate) const STAT_MELEE_SPLASH_FRAC: &str = "fractured.stat_3249412463";
pub(crate) const STAT_MAX_QUALITY_CRAFT: &str = "crafted.stat_2039822488";
pub(crate) const STAT_SKILL_RES_EFF_FRAC: &str = "fractured.stat_2587176568";
pub(crate) const STAT_SKILL_RES_EFF_EXP: &str = "explicit.stat_2587176568";
pub(crate) const STAT_RING_BONUS_LEFT_FRAC: &str = "fractured.stat_513747733";
pub(crate) const STAT_RING_BONUS_RIGHT_FRAC: &str = "fractured.stat_3885501357";
pub(crate) const STAT_CDR_FRAC: &str = "fractured.stat_1004011302";
pub(crate) const STAT_CRIT_DMG_RED_FRAC: &str = "fractured.stat_3855016469";
pub(crate) const STAT_RARITY_EXP: &str = "explicit.stat_3917489142";
pub(crate) const STAT_ELE_RES: &str = "pseudo.pseudo_total_elemental_resistance";
pub(crate) const STAT_CHAOS_RES: &str = "pseudo.pseudo_total_chaos_resistance";
pub(crate) const STAT_LIFE: &str = "pseudo.pseudo_total_life";

/// Canonicalize a supported Live Trade2 Slot Surface slot key, returning `(canonical_key, slot_id)`.
pub(crate) fn resolve_supported_surface_slot(slot_key: &str) -> Option<(&'static str, u8)> {
    match slot_key.trim().to_ascii_lowercase().as_str() {
        "boots (int)" | "boots_int" => Some(("Boots (INT)", SLOT_BOOTS)),
        "boots (dex/int)" | "boots_dex_int" => Some(("Boots (DEX/INT)", SLOT_BOOTS)),
        "gloves (int)" | "gloves_int" => Some(("Gloves (INT)", SLOT_GLOVES)),
        "gloves (str)" | "gloves_str" => Some(("Gloves (STR)", SLOT_GLOVES)),
        "gloves (str/dex)" | "gloves_str_dex" => Some(("Gloves (STR/DEX)", SLOT_GLOVES)),
        "gloves (str/int)" | "gloves_str_int" => Some(("Gloves (STR/INT)", SLOT_GLOVES)),
        "gloves (dex/int)" | "gloves_dex_int" => Some(("Gloves (DEX/INT)", SLOT_GLOVES)),
        "helmet (int)" | "helmet_int" => Some(("Helmet (INT)", SLOT_HELMET)),
        "focus" | "foci" => Some(("Focus", SLOT_FOCUS)),
        "tower shield" | "tower_shield" => Some(("Tower Shield", SLOT_SHIELD)),
        "crest shield" | "crest_shield" => Some(("Crest Shield", SLOT_SHIELD)),
        "body armour (int)" | "body_armour_int" | "body" => Some(("Body Armour (INT)", SLOT_BODY)),
        "amulet" | "amulets" => Some(("Amulet", SLOT_AMULET)),
        "two-hand sword" | "two_hand_sword" | "two hand sword" | "two-hand swords"
        | "twohand_sword" | "2h sword" => Some(("Two-Hand Sword", SLOT_TWO_HAND_SWORD)),
        "crossbow" | "crossbows" | "xbow" => Some(("Crossbow", SLOT_CROSSBOW)),
        "sceptre" | "sceptres" => Some(("Sceptre", SLOT_SCEPTRE)),
        "ring" | "rings" => Some(("Ring", SLOT_RING)),
        "belt" | "belts" => Some(("Belt", SLOT_BELT)),
        "wand" | "wands" => Some(("Wand", SLOT_WAND)),
        "quarterstaff" | "quarterstaves" | "warstaff" => Some(("Quarterstaff", SLOT_QUARTERSTAFF)),
        "bow" | "bows" => Some(("Bow", SLOT_BOW)),
        "quiver" | "quivers" => Some(("Quiver", SLOT_QUIVER)),
        "sapphire jewel" | "sapphire_jewel" | "jewel" | "jewels" => {
            Some(("Sapphire Jewel", SLOT_JEWEL))
        }
        "ruby jewel" | "ruby_jewel" => Some(("Ruby Jewel", SLOT_JEWEL)),
        "emerald jewel" | "emerald_jewel" => Some(("Emerald Jewel", SLOT_JEWEL)),
        _ => None,
    }
}

/// True if `slot_key` has a configured Live Trade2 Slot Surface profile (19 slots + Ruby/Emerald Jewels).
pub fn is_live_surface_supported(slot_key: &str) -> bool {
    resolve_supported_surface_slot(slot_key).is_some()
}

/// Specification for one Trade2 query inside a slot surface profile.
pub(crate) struct SurfaceQuerySpec {
    pub(crate) tag: &'static str,
    pub(crate) max_fetch: usize,
    pub(crate) body: serde_json::Value,
}

/// Declarative Trade2 query builder replacing per-slot JSON closures.
pub(crate) struct SurfaceQueryBuilder {
    category: &'static str,
    rarity_opt: &'static str,
    base_type: Option<&'static str>,
    min_ar: Option<u64>,
    min_ev: Option<u64>,
    max_ar_zero: bool,
    max_ev_zero: bool,
    max_es_zero: bool,
    min_es: Option<u64>,
    min_dps: Option<u64>,
    min_pdps: Option<u64>,
    min_sockets: Option<u64>,
    max_sockets: Option<u64>,
    min_ilvl: Option<u64>,
    min_quality: Option<u64>,
    fractured_false: bool,
    desecrated_opt: Option<&'static str>,
    and_filters: Vec<serde_json::Value>,
    extra_groups: Vec<serde_json::Value>,
}

impl SurfaceQueryBuilder {
    fn new(category: &'static str) -> Self {
        Self {
            category,
            rarity_opt: "nonunique",
            base_type: None,
            min_ar: None,
            min_ev: None,
            max_ar_zero: false,
            max_ev_zero: false,
            max_es_zero: false,
            min_es: None,
            min_dps: None,
            min_pdps: None,
            min_sockets: None,
            max_sockets: None,
            min_ilvl: None,
            min_quality: None,
            fractured_false: false,
            desecrated_opt: None,
            and_filters: Vec::new(),
            extra_groups: Vec::new(),
        }
    }

    fn rarity(mut self, r: &'static str) -> Self {
        self.rarity_opt = r;
        self
    }
    fn base_type(mut self, bt: &'static str) -> Self {
        self.base_type = Some(bt);
        self
    }
    fn pure_int(mut self) -> Self {
        self.max_ar_zero = true;
        self.max_ev_zero = true;
        self
    }
    fn pure_str(mut self) -> Self {
        self.min_ar = Some(1);
        self.max_ev_zero = true;
        self.max_es_zero = true;
        self
    }
    fn hybrid_str_int(mut self) -> Self {
        self.min_ar = Some(1);
        self.min_es = Some(1);
        self.max_ev_zero = true;
        self
    }
    fn hybrid_dex_int(mut self) -> Self {
        self.min_ev = Some(1);
        self.min_es = Some(1);
        self.max_ar_zero = true;
        self
    }
    fn hybrid_str_dex(mut self) -> Self {
        self.min_ar = Some(1);
        self.min_ev = Some(1);
        self.max_es_zero = true;
        self
    }
    fn min_ar(mut self, v: u64) -> Self {
        if v > 0 {
            self.min_ar = Some(v);
        }
        self
    }
    fn min_es(mut self, v: u64) -> Self {
        if v > 0 {
            self.min_es = Some(v);
        }
        self
    }
    fn min_dps(mut self, v: u64) -> Self {
        if v > 0 {
            self.min_dps = Some(v);
        }
        self
    }
    fn min_pdps(mut self, v: u64) -> Self {
        if v > 0 {
            self.min_pdps = Some(v);
        }
        self
    }
    fn sockets(mut self, mn: u64, mx: Option<u64>) -> Self {
        self.min_sockets = Some(mn);
        self.max_sockets = mx;
        self
    }
    fn min_ilvl(mut self, v: u64) -> Self {
        self.min_ilvl = Some(v);
        self
    }
    fn min_quality(mut self, v: u64) -> Self {
        self.min_quality = Some(v);
        self
    }
    fn unfractured(mut self) -> Self {
        self.fractured_false = true;
        self
    }
    fn desecrated(mut self, opt: &'static str) -> Self {
        self.desecrated_opt = Some(opt);
        self
    }

    fn horror(mut self, mode: Option<bool>) -> Self {
        match mode {
            Some(true) => self
                .and_filters
                .push(serde_json::json!({ "id": STAT_HORROR_CRAFT, "value": { "min": 55 } })),
            Some(false) => self.extra_groups.push(
                serde_json::json!({ "type": "not", "filters": [{ "id": STAT_HORROR_CRAFT }] }),
            ),
            None => {}
        }
        self
    }

    fn stat_range(mut self, id: &str, mn: Option<u64>, mx: Option<u64>) -> Self {
        if mn.is_some() || mx.is_some() {
            let mut val = serde_json::Map::new();
            if let Some(a) = mn {
                val.insert("min".into(), serde_json::json!(a));
            }
            if let Some(b) = mx {
                val.insert("max".into(), serde_json::json!(b));
            }
            self.and_filters
                .push(serde_json::json!({ "id": id, "value": serde_json::Value::Object(val) }));
        }
        self
    }

    fn group(mut self, g: serde_json::Value) -> Self {
        self.extra_groups.push(g);
        self
    }

    fn build(self, tag: &'static str, max_fetch: usize) -> SurfaceQuerySpec {
        let mut equip_f = serde_json::Map::new();
        if let Some(ar) = self.min_ar {
            equip_f.insert("ar".into(), serde_json::json!({ "min": ar }));
        } else if self.max_ar_zero {
            equip_f.insert("ar".into(), serde_json::json!({ "max": 0 }));
        }
        if let Some(ev) = self.min_ev {
            equip_f.insert("ev".into(), serde_json::json!({ "min": ev }));
        } else if self.max_ev_zero {
            equip_f.insert("ev".into(), serde_json::json!({ "max": 0 }));
        }
        if let Some(es) = self.min_es {
            equip_f.insert("es".into(), serde_json::json!({ "min": es }));
        } else if self.max_es_zero {
            equip_f.insert("es".into(), serde_json::json!({ "max": 0 }));
        }
        if let Some(dps) = self.min_dps {
            equip_f.insert("dps".into(), serde_json::json!({ "min": dps }));
        }
        if let Some(pdps) = self.min_pdps {
            equip_f.insert("pdps".into(), serde_json::json!({ "min": pdps }));
        }
        if let Some(mn) = self.min_sockets {
            let mut sock = serde_json::Map::new();
            sock.insert("min".into(), serde_json::json!(mn));
            if let Some(mx) = self.max_sockets {
                sock.insert("max".into(), serde_json::json!(mx));
            }
            equip_f.insert("rune_sockets".into(), serde_json::Value::Object(sock));
        }
        let mut misc_f = serde_json::Map::new();
        misc_f.insert("corrupted".into(), serde_json::json!({ "option": "false" }));
        if self.fractured_false {
            misc_f.insert(
                "fractured_item".into(),
                serde_json::json!({ "option": "false" }),
            );
        }
        if let Some(des) = self.desecrated_opt {
            misc_f.insert("desecrated".into(), serde_json::json!({ "option": des }));
        }
        if let Some(il) = self.min_ilvl {
            misc_f.insert("ilvl".into(), serde_json::json!({ "min": il }));
        }
        if let Some(q) = self.min_quality {
            misc_f.insert("quality".into(), serde_json::json!({ "min": q }));
        }
        let mut stat_groups: Vec<serde_json::Value> = Vec::new();
        if !self.and_filters.is_empty() || self.extra_groups.is_empty() {
            stat_groups.push(serde_json::json!({ "type": "and", "filters": self.and_filters }));
        }
        stat_groups.extend(self.extra_groups);

        let mut filters_obj = serde_json::Map::new();
        filters_obj.insert(
            "type_filters".into(),
            serde_json::json!({ "filters": { "category": { "option": self.category }, "rarity": { "option": self.rarity_opt } } }),
        );
        if !equip_f.is_empty() {
            filters_obj.insert(
                "equipment_filters".into(),
                serde_json::json!({ "filters": serde_json::Value::Object(equip_f) }),
            );
        }
        filters_obj.insert(
            "misc_filters".into(),
            serde_json::json!({ "filters": serde_json::Value::Object(misc_f) }),
        );

        let mut query_obj = serde_json::Map::new();
        query_obj.insert("status".into(), serde_json::json!({ "option": "securable" }));
        if let Some(bt) = self.base_type {
            query_obj.insert("type".into(), serde_json::json!(bt));
        }
        query_obj.insert("stats".into(), serde_json::Value::Array(stat_groups));
        query_obj.insert("filters".into(), serde_json::Value::Object(filters_obj));

        SurfaceQuerySpec {
            tag,
            max_fetch,
            body: serde_json::json!({
                "query": serde_json::Value::Object(query_obj),
                "sort": { "price": "asc" }
            }),
        }
    }
}

pub(crate) fn boots_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let b = || SurfaceQueryBuilder::new("armour.boots").pure_int().sockets(2, None);
    vec![
        b().min_es(175)
            .stat_range(STAT_MOVEMENT_SPEED, Some(35), None)
            .horror(Some(true))
            .build("s2_ms35_horror_es175", 30),
        b().min_es(275)
            .stat_range(STAT_MOVEMENT_SPEED, Some(35), None)
            .horror(Some(true))
            .build("s2_ms35_horror_es275", 30),
        b().min_es(190)
            .stat_range(STAT_MOVEMENT_SPEED, Some(35), None)
            .horror(Some(false))
            .build("s2_ms35_nohorror_es190", 20),
        b().min_es(170)
            .stat_range(STAT_MOVEMENT_SPEED, Some(30), Some(34))
            .horror(Some(true))
            .build("s2_ms30_horror_es170", 20),
        b().min_es(170)
            .stat_range(STAT_MOVEMENT_SPEED, Some(25), Some(29))
            .horror(Some(true))
            .build("s2_ms25_horror_es170", 20),
        b().min_es(55)
            .min_ilvl(82)
            .unfractured()
            .build("s2_i82_base_floor", 20),
        SurfaceQueryBuilder::new("armour.boots")
            .pure_int()
            .sockets(1, Some(1))
            .min_es(170)
            .stat_range(STAT_MOVEMENT_SPEED, Some(30), None)
            .build("s1_ms30_es170", 20),
    ]
}

pub(crate) fn boots_dex_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let b = || {
        SurfaceQueryBuilder::new("armour.boots")
            .hybrid_dex_int()
            .sockets(2, None)
    };
    vec![
        b().min_es(55)
            .stat_range(STAT_MOVEMENT_SPEED, Some(35), None)
            .horror(Some(true))
            .build("bdi_2s_ms35_horror_es55", 30),
        b().min_es(115)
            .stat_range(STAT_MOVEMENT_SPEED, Some(35), None)
            .horror(Some(true))
            .build("bdi_2s_ms35_horror_es115", 30),
        b().min_es(55)
            .stat_range(STAT_MOVEMENT_SPEED, Some(35), None)
            .horror(Some(false))
            .build("bdi_2s_ms35_nohorror_es55", 25),
        b().min_es(55)
            .stat_range(STAT_MOVEMENT_SPEED, Some(30), Some(34))
            .horror(Some(true))
            .build("bdi_2s_ms30_horror_es55", 20),
        b().min_es(25)
            .min_ilvl(82)
            .unfractured()
            .build("bdi_2s_i82_base", 20),
        SurfaceQueryBuilder::new("armour.boots")
            .hybrid_dex_int()
            .sockets(1, Some(1))
            .min_es(55)
            .stat_range(STAT_MOVEMENT_SPEED, Some(30), None)
            .build("bdi_1s_ms30_es55", 20),
    ]
}

pub(crate) fn gloves_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let g = || SurfaceQueryBuilder::new("armour.gloves").pure_int();
    vec![
        g().sockets(2, None)
            .min_es(140)
            .horror(Some(true))
            .build("g2_horror_es140", 30),
        g().sockets(2, None)
            .min_es(240)
            .horror(Some(true))
            .build("g2_horror_es240", 30),
        g().sockets(2, None)
            .min_es(300)
            .horror(Some(true))
            .build("g2_horror_es300", 30),
        g().sockets(2, None)
            .min_es(160)
            .horror(Some(false))
            .build("g2_nohorror_es160", 20),
        g().sockets(1, Some(1))
            .min_es(160)
            .horror(Some(false))
            .build("g1_nohorror_es160", 20),
        g().sockets(1, Some(1))
            .min_es(220)
            .horror(Some(false))
            .build("g1_nohorror_es220", 25),
        g().sockets(2, None)
            .min_es(40)
            .min_ilvl(80)
            .unfractured()
            .build("g2_i80_base_floor", 20),
    ]
}

pub(crate) fn gloves_str_query_specs() -> Vec<SurfaceQuerySpec> {
    let g = || SurfaceQueryBuilder::new("armour.gloves").pure_str();
    let melee2 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 2 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 2 } }
            ]
        })
    };
    vec![
        g().sockets(2, None)
            .group(melee2())
            .horror(Some(false))
            .build("gstr_melee2_2s", 30),
        g().sockets(2, None)
            .group(melee2())
            .horror(Some(true))
            .build("gstr_melee2_horror_2s", 30),
        g().sockets(2, None)
            .min_ilvl(75)
            .group(melee2())
            .stat_range(STAT_ATK_SPEED_EXP, Some(8), None)
            .build("gstr_melee2_as", 25),
        g().min_ar(250)
            .stat_range(STAT_LIFE, Some(70), None)
            .stat_range(STAT_ELE_RES, Some(45), None)
            .build("gstr_ar_life_res", 25),
        g().sockets(2, None)
            .horror(Some(true))
            .build("gstr_horror_2s", 25),
        g().sockets(2, None)
            .min_ar(100)
            .min_ilvl(80)
            .unfractured()
            .build("gstr_2s_i80_base", 20),
    ]
}

pub(crate) fn gloves_str_dex_query_specs() -> Vec<SurfaceQuerySpec> {
    let g = || SurfaceQueryBuilder::new("armour.gloves").hybrid_str_dex();
    let melee2 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 2 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 2 } }
            ]
        })
    };
    vec![
        g().sockets(2, None)
            .group(melee2())
            .horror(Some(false))
            .build("gstrdex_melee2_2s", 30),
        g().sockets(2, None)
            .group(melee2())
            .horror(Some(true))
            .build("gstrdex_melee2_horror_2s", 30),
        g().sockets(2, None)
            .min_ilvl(75)
            .group(melee2())
            .stat_range(STAT_ATK_SPEED_EXP, Some(8), None)
            .build("gstrdex_melee2_as", 25),
        g().min_ar(100)
            .stat_range(STAT_LIFE, Some(70), None)
            .stat_range(STAT_ELE_RES, Some(45), None)
            .build("gstrdex_ar_ev_life_res", 25),
        g().sockets(2, None)
            .horror(Some(true))
            .build("gstrdex_horror_2s", 25),
        g().sockets(2, None)
            .min_ilvl(80)
            .unfractured()
            .build("gstrdex_2s_i80_base", 20),
    ]
}

pub(crate) fn gloves_hybrid_query_specs(kind: &str) -> Vec<SurfaceQuerySpec> {
    let is_dex_int = kind.eq_ignore_ascii_case("dex_int");
    let g = || {
        let b = SurfaceQueryBuilder::new("armour.gloves");
        if is_dex_int {
            b.hybrid_dex_int()
        } else {
            b.hybrid_str_int()
        }
    };
    let mut specs = vec![
        g().sockets(2, None)
            .min_es(70)
            .horror(Some(true))
            .build("g2_hyb_horror_es70", 30),
        g().sockets(2, None)
            .min_es(115)
            .horror(Some(true))
            .build("g2_hyb_horror_es115", 30),
        g().sockets(2, None)
            .min_es(80)
            .horror(Some(false))
            .build("g2_hyb_nohorror_es80", 20),
        g().sockets(1, Some(1))
            .min_es(80)
            .horror(Some(false))
            .build("g1_hyb_nohorror_es80", 20),
        g().sockets(2, None)
            .min_es(25)
            .min_ilvl(80)
            .unfractured()
            .build("g2_hyb_i80_base_floor", 20),
    ];
    if is_dex_int {
        let melee2 = || {
            serde_json::json!({
                "type": "count", "value": { "min": 1 },
                "filters": [
                    { "id": STAT_MELEE_LVL_EXP, "value": { "min": 2 } },
                    { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 2 } }
                ]
            })
        };
        specs.push(
            g().sockets(2, None)
                .group(melee2())
                .horror(Some(true))
                .build("g2_hyb_melee2_horror", 30),
        );
        specs.push(
            g().sockets(2, None)
                .group(melee2())
                .horror(Some(false))
                .build("g2_hyb_melee2_nohorror", 30),
        );
        specs.push(
            g().sockets(2, None)
                .min_ilvl(75)
                .group(melee2())
                .stat_range(STAT_ATK_SPEED_EXP, Some(8), None)
                .build("g2_hyb_melee2_as", 25),
        );
    }
    specs
}

pub(crate) fn focus_query_specs() -> Vec<SurfaceQuerySpec> {
    let f = || SurfaceQueryBuilder::new("armour.focus");
    let minion = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_LVL_DES, "value": { "min": 1 } },
                { "id": STAT_MINION_LVL_EXP, "value": { "min": 1 } },
                { "id": STAT_MINION_LVL_FRAC, "value": { "min": 1 } }
            ]
        })
    };
    let spell1 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPELL_LVL_EXP, "value": { "min": 1, "max": 1 } },
                { "id": STAT_SPELL_LVL_FRAC, "value": { "min": 1, "max": 1 } }
            ]
        })
    };
    let noskill = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_MINION_LVL_DES },
                { "id": STAT_MINION_LVL_EXP },
                { "id": STAT_SPELL_LVL_EXP },
                { "id": STAT_SPELL_LVL_FRAC }
            ]
        })
    };
    let spell_crit_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPELL_CRIT_CHANCE_EXP, "value": { "min": 50 } },
                { "id": STAT_SPELL_CRIT_DMG_EXP, "value": { "min": 25 } }
            ]
        })
    };
    let cast_or_crit = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_CAST_SPEED_EXP, "value": { "min": 16 } },
                { "id": STAT_SPELL_CRIT_CHANCE_EXP, "value": { "min": 50 } },
                { "id": STAT_SPELL_CRIT_DMG_EXP, "value": { "min": 25 } }
            ]
        })
    };
    let eldra_focus = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_CDR_FRAC, "value": { "min": 20 } },
                { "id": STAT_CRIT_DMG_RED_FRAC, "value": { "min": 75 } }
            ]
        })
    };
    vec![
        f().min_es(200).group(minion()).build("f_m1_es200", 30),
        f().min_es(360).group(minion()).build("f_m1_es360", 30),
        f().min_es(200).group(spell1()).build("f_s1_es200", 20),
        f().min_es(340).group(spell1()).build("f_s1_es340", 20),
        f().min_es(280)
            .stat_range(STAT_SPELL_LVL_EXP, Some(1), Some(1))
            .group(cast_or_crit())
            .build("f_s1_cast_crit", 25),
        f().min_es(360)
            .stat_range(STAT_CAST_SPEED_EXP, Some(16), None)
            .group(spell_crit_any())
            .build("f_es360_cast_crit", 25),
        f().min_es(260).group(eldra_focus()).build("f_eldra_es300", 25),
        f().min_es(400).group(noskill()).build("f_es400_noskill", 20),
        f().min_es(490).group(noskill()).build("f_es490_noskill", 20),
    ]
}

pub(crate) fn tower_shield_query_specs() -> Vec<SurfaceQuerySpec> {
    let sh = || SurfaceQueryBuilder::new("armour.shield").pure_str().min_ilvl(75);
    vec![
        sh().sockets(1, None)
            .min_ar(800)
            .build("tsh_1s_ar800", 25),
        sh().sockets(1, None)
            .min_ar(1200)
            .build("tsh_1s_ar1200", 25),
        sh().sockets(2, None)
            .min_ar(700)
            .build("tsh_2s_ar700", 25),
        sh().sockets(2, None)
            .min_ar(400)
            .stat_range(STAT_LIFE, Some(140), None)
            .build("tsh_2s_life140", 25),
        sh().sockets(2, None)
            .min_ar(1300)
            .stat_range(STAT_LIFE, Some(140), None)
            .build("tsh_2s_ar1300_life", 25),
    ]
}

pub(crate) fn crest_shield_query_specs() -> Vec<SurfaceQuerySpec> {
    let sh = || {
        SurfaceQueryBuilder::new("armour.shield")
            .hybrid_str_int()
            .min_ilvl(75)
    };
    vec![
        sh().sockets(1, None)
            .min_es(120)
            .build("csh_1s_es120", 25),
        sh().sockets(1, None)
            .min_es(180)
            .build("csh_1s_es180", 25),
        sh().sockets(2, None)
            .min_es(100)
            .build("csh_2s_es100", 25),
        sh().sockets(2, None)
            .min_es(50)
            .stat_range(STAT_LIFE, Some(120), None)
            .build("csh_2s_life120", 25),
        sh().sockets(2, None)
            .min_es(200)
            .stat_range(STAT_LIFE, Some(120), None)
            .build("csh_2s_es200_life", 25),
    ]
}

pub(crate) fn helmet_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let h = || SurfaceQueryBuilder::new("armour.helmet").pure_int();
    let minion2 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_LVL_EXP, "value": { "min": 2 } },
                { "id": STAT_MINION_LVL_DES, "value": { "min": 2 } }
            ]
        })
    };
    let no_minion = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_MINION_LVL_EXP },
                { "id": STAT_MINION_LVL_DES }
            ]
        })
    };
    vec![
        h().sockets(2, None)
            .min_es(300)
            .group(minion2())
            .build("h_2s_m2_es300", 25),
        h().min_es(300).group(minion2()).build("h_m2_es300", 25),
        h().sockets(2, None)
            .min_es(240)
            .group(no_minion())
            .build("h_2s_es240_noskill", 25),
        h().sockets(2, None)
            .min_es(360)
            .group(no_minion())
            .build("h_2s_es360_noskill", 25),
        h().min_es(380)
            .group(no_minion())
            .build("h_es380_noskill", 20),
        h().min_es(80)
            .sockets(2, None)
            .min_ilvl(80)
            .unfractured()
            .build("h_2s_i80_base", 20),
    ]
}

pub(crate) fn body_armour_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let b = || SurfaceQueryBuilder::new("armour.chest").pure_int();
    let spirit = |min_sp: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPIRIT_EXP, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_DES, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_FRAC, "value": { "min": min_sp } }
            ]
        })
    };
    vec![
        b().min_es(920).build("b_es920", 20),
        b().min_es(1050).build("b_es1050", 30),
        b().min_es(1120).build("b_es1120", 20),
        b().rarity("rare")
            .sockets(3, None)
            .min_es(800)
            .build("b_3s_es800", 25),
        b().rarity("rare")
            .sockets(3, None)
            .min_es(650)
            .group(spirit(45))
            .build("b_3s_spirit45_es650", 25),
        b().min_es(800)
            .group(spirit(45))
            .build("b_spirit45_es800", 20),
        b().min_es(860)
            .group(spirit(45))
            .build("b_spirit45_es860", 20),
        b().base_type("Vile Robe")
            .min_es(185)
            .sockets(3, None)
            .min_quality(25)
            .min_ilvl(79)
            .unfractured()
            .build("b_3s_q25_base", 20),
    ]
}

pub(crate) fn amulet_query_specs() -> Vec<SurfaceQuerySpec> {
    let a = || SurfaceQueryBuilder::new("accessory.amulet");
    let skill_count = |exp_id: &str, frac_id: &str, min_lvl: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": exp_id, "value": { "min": min_lvl } },
                { "id": frac_id, "value": { "min": min_lvl } }
            ]
        })
    };
    let spirit_pair = |min_sp: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPIRIT_EXP, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_FRAC, "value": { "min": min_sp } }
            ]
        })
    };
    let spirit_all = |min_sp: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPIRIT_EXP, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_DES, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_FRAC, "value": { "min": min_sp } }
            ]
        })
    };
    vec![
        a().group(skill_count(STAT_MINION_LVL_EXP, STAT_MINION_LVL_FRAC, 4))
            .group(spirit_pair(35))
            .build("a_minion4_spirit", 25),
        a().group(skill_count(STAT_MINION_LVL_EXP, STAT_MINION_LVL_FRAC, 4))
            .build("a_minion4", 20),
        a().group(skill_count(STAT_SPELL_LVL_EXP, STAT_SPELL_LVL_FRAC, 4))
            .group(spirit_pair(35))
            .build("a_spell4_spirit", 25),
        a().group(skill_count(STAT_SPELL_LVL_EXP, STAT_SPELL_LVL_FRAC, 4))
            .build("a_spell4", 20),
        a().group(skill_count(STAT_SPELL_LVL_EXP, STAT_SPELL_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_spell3_spirit", 25),
        a().group(skill_count(STAT_SPELL_LVL_EXP, STAT_SPELL_LVL_FRAC, 3))
            .build("a_spell3", 20),
        a().group(skill_count(STAT_MELEE_LVL_EXP, STAT_MELEE_LVL_FRAC, 4))
            .group(spirit_pair(35))
            .build("a_melee4_spirit", 25),
        a().group(skill_count(STAT_MELEE_LVL_EXP, STAT_MELEE_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_melee3_spirit", 25),
        a().group(skill_count(STAT_MELEE_LVL_EXP, STAT_MELEE_LVL_FRAC, 3))
            .build("a_melee3", 20),
        a().group(skill_count(STAT_MINION_LVL_EXP, STAT_MINION_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_minion3_spirit", 25),
        a().stat_range(STAT_MINION_LVL_EXP, Some(2), Some(2))
            .group(spirit_pair(35))
            .build("a_minion2_spirit", 20),
        a().group(skill_count(STAT_MINION_LVL_EXP, STAT_MINION_LVL_FRAC, 3))
            .build("a_minion3", 20),
        a().group(skill_count(STAT_PROJ_LVL_EXP, STAT_PROJ_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_proj3_spirit", 25),
        a().group(skill_count(STAT_PROJ_LVL_EXP, STAT_PROJ_LVL_FRAC, 3))
            .build("a_proj3", 20),
        a().base_type("Gold Amulet")
            .stat_range(STAT_RARITY_EXP, Some(16), None)
            .group(spirit_pair(35))
            .build("a_gold_rarity_spirit", 25),
        a().stat_range(STAT_RARITY_EXP, Some(24), None)
            .stat_range(STAT_SPIRIT_EXP, Some(35), None)
            .stat_range(STAT_CHAOS_RES, Some(14), None)
            .build("a_rarity_spirit_chaos", 20),
        a().group(spirit_all(45)).build("a_spirit45", 20),
    ]
}

pub(crate) fn two_hand_sword_query_specs() -> Vec<SurfaceQuerySpec> {
    let sw = || SurfaceQueryBuilder::new("weapon.twosword");
    let melee4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    let atk3 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_ATTACK_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_CRAFT, "value": { "min": 3 } }
            ]
        })
    };
    let no_skill_2h = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_ATTACK_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_CRAFT, "value": { "min": 3 } },
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    vec![
        sw().sockets(2, Some(2))
            .min_pdps(650)
            .group(melee4())
            .build("tws_2s_pdps650_melee4", 25),
        sw().sockets(2, Some(2))
            .min_pdps(550)
            .group(atk3())
            .build("tws_2s_pdps550_atk3", 25),
        sw().sockets(2, Some(2))
            .min_pdps(700)
            .group(atk3())
            .build("tws_2s_pdps700_atk3", 25),
        sw().sockets(2, None)
            .min_pdps(850)
            .build("tws_2s_pdps850", 25),
        sw().sockets(3, None)
            .min_pdps(700)
            .build("tws_3s_pdps700", 25),
        sw().sockets(2, Some(2))
            .min_pdps(550)
            .group(no_skill_2h())
            .build("tws_2s_pdps550_noskill", 20),
        sw().sockets(2, None)
            .min_ilvl(82)
            .unfractured()
            .build("tws_2s_pdps700_base", 20),
    ]
}

pub(crate) fn crossbow_query_specs() -> Vec<SurfaceQuerySpec> {
    let xb = || SurfaceQueryBuilder::new("weapon.crossbow");
    let proj5 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 5 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 5 } }
            ]
        })
    };
    let no_proj5 = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 5 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 5 } }
            ]
        })
    };
    let grenade_desec = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_GRENADE_DOUBLE_DES, "value": { "min": 15 } },
                { "id": STAT_GRENADE_CD_DES, "value": { "min": 1 } }
            ]
        })
    };
    vec![
        xb().sockets(2, None)
            .min_dps(450)
            .group(proj5())
            .build("xb_2s_dps450_proj5", 25),
        xb().sockets(2, None)
            .min_dps(450)
            .group(proj5())
            .group(grenade_desec())
            .build("xb_2s_dps450_proj5_grenade", 25),
        xb().sockets(2, None)
            .min_dps(600)
            .group(proj5())
            .build("xb_2s_dps600_proj5", 25),
        xb().sockets(2, None)
            .min_dps(750)
            .group(proj5())
            .build("xb_2s_dps750_proj5", 25),
        xb().sockets(2, None)
            .min_dps(600)
            .desecrated("true")
            .group(proj5())
            .build("xb_2s_dps600_proj5_desec", 25),
        xb().sockets(2, None)
            .min_dps(600)
            .group(no_proj5())
            .build("xb_2s_dps600_noproj", 20),
        xb().sockets(2, None)
            .min_ilvl(81)
            .unfractured()
            .build("xb_2s_i81_base", 20),
    ]
}

pub(crate) fn sceptre_query_specs() -> Vec<SurfaceQuerySpec> {
    let sc = || SurfaceQueryBuilder::new("weapon.sceptre");
    let m4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MINION_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    vec![
        sc().base_type("Rattling Sceptre")
            .group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .stat_range(STAT_ALLY_ATK_SPEED_EXP, Some(15), None)
            .build("sc_rattling_m4_ally_spd", 25),
        sc().base_type("Rattling Sceptre")
            .group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .build("sc_rattling_m4_sp45", 25),
        sc().base_type("Rattling Sceptre")
            .group(m4())
            .build("sc_rattling_m4_all", 20),
        sc().base_type("Rattling Sceptre")
            .min_ilvl(78)
            .unfractured()
            .build("sc_rattling_i78_base", 15),
        sc().group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(55), None)
            .build("sc_m4_sp55", 25),
        sc().group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .stat_range(STAT_ALLY_ATK_SPEED_EXP, Some(15), None)
            .build("sc_m4_spirit_ally", 25),
        sc().group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .build("sc_m4_spirit", 25),
        sc().stat_range(STAT_MINION_LVL_EXP, Some(3), Some(3))
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .build("sc_m3_spirit", 20),
        sc().sockets(2, None)
            .group(m4())
            .build("sc_2s_m4", 25),
        sc().sockets(2, None)
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .stat_range(STAT_ALLY_ATK_SPEED_EXP, Some(10), None)
            .build("sc_2s_spirit_ally", 25),
    ]
}

pub(crate) fn ring_query_specs() -> Vec<SurfaceQuerySpec> {
    let rg = || SurfaceQueryBuilder::new("accessory.ring");
    let minion_crit_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_CRIT_CHANCE_EXP, "value": { "min": 20 } },
                { "id": STAT_MINION_CRIT_DMG_EXP, "value": { "min": 15 } }
            ]
        })
    };
    let minion_breach_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_CRIT_CHANCE_EXP, "value": { "min": 18 } },
                { "id": STAT_MINION_CRIT_DMG_EXP, "value": { "min": 15 } },
                { "id": STAT_MINION_DMG_EXP, "value": { "min": 18 } },
                { "id": STAT_MAX_QUALITY_CRAFT, "value": { "min": 20 } }
            ]
        })
    };
    let rithva_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SKILL_RES_EFF_FRAC, "value": { "min": 5 } },
                { "id": STAT_SKILL_RES_EFF_EXP, "value": { "min": 5 } }
            ]
        })
    };
    let flat_atk_primary = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_FLAT_PHYS_ATK_EXP, "value": { "min": 10 } },
                { "id": STAT_FLAT_LIGHT_ATK_EXP, "value": { "min": 25 } }
            ]
        })
    };
    let flat_atk_secondary = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_FLAT_FIRE_ATK_EXP, "value": { "min": 20 } },
                { "id": STAT_FLAT_COLD_ATK_EXP, "value": { "min": 20 } }
            ]
        })
    };
    let ele_dmg_1_0_1 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_FIRE_DMG_INC_EXP, "value": { "min": 19 } },
                { "id": STAT_COLD_DMG_INC_EXP, "value": { "min": 19 } },
                { "id": STAT_LIGHT_DMG_INC_EXP, "value": { "min": 19 } }
            ]
        })
    };
    vec![
        rg().base_type("Breach Ring")
            .stat_range(STAT_ELE_RES, Some(80), None)
            .build("rg_breach_res", 25),
        rg().base_type("Breach Ring")
            .stat_range(STAT_MAX_QUALITY_CRAFT, Some(20), None)
            .build("rg_breach_q60", 25),
        rg().base_type("Breach Ring")
            .min_ilvl(82)
            .unfractured()
            .build("rg_breach_base", 20),
        rg().base_type("Amethyst Ring")
            .stat_range(STAT_LIFE, Some(70), None)
            .stat_range(STAT_ELE_RES, Some(60), None)
            .build("rg_amethyst_life_es", 25),
        rg().stat_range(STAT_ELE_RES, Some(90), None)
            .stat_range(STAT_CHAOS_RES, Some(18), None)
            .build("rg_res_chaos", 25),
        rg().base_type("Gold Ring")
            .stat_range(STAT_RARITY_EXP, Some(16), None)
            .stat_range(STAT_CHAOS_RES, Some(14), None)
            .build("rg_gold_rarity_chaos", 20),
        rg().stat_range(STAT_RARITY_EXP, Some(18), None)
            .stat_range(STAT_ELE_RES, Some(60), None)
            .build("rg_rarity_res", 20),
        rg().stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(20), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(15), None)
            .build("rg_minion_crit", 25),
        rg().stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(37), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(26), None)
            .build("rg_minion_t1_crit", 25),
        rg().stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(44), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(32), None)
            .build("rg_minion_dualcrit_q40", 25),
        rg().base_type("Breach Ring")
            .min_quality(50)
            .stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(36), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(24), None)
            .build("rg_minion_dualcrit_q60", 25),
        rg().base_type("Breach Ring")
            .stat_range(STAT_MAX_QUALITY_CRAFT, Some(20), None)
            .stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(28), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(18), None)
            .build("rg_minion_breach_q60_dualcrit", 25),
        rg().min_quality(40)
            .stat_range(STAT_MINION_SPEED_EXP, Some(10), None)
            .stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(50), None)
            .build("rg_minion_spd_crit_q40", 25),
        rg().stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(45), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(33), None)
            .stat_range(STAT_MINION_DMG_EXP, Some(20), None)
            .build("rg_minion_dualcrit_dmg", 25),
        rg().stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(30), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(20), None)
            .stat_range(STAT_RARITY_EXP, Some(14), None)
            .build("rg_minion_crit_rarity", 25),
        rg().stat_range(STAT_MINION_DMG_EXP, Some(20), None)
            .stat_range(STAT_MINION_SPEED_EXP, Some(7), None)
            .stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(30), None)
            .build("rg_minion_dmg_spd_crit", 25),
        rg().stat_range(STAT_MINION_DMG_EXP, Some(25), None)
            .stat_range(STAT_MINION_SPEED_EXP, Some(10), None)
            .stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(28), None)
            .build("rg_minion_t1_dmg_spd_crit", 25),
        rg().stat_range(STAT_MINION_DMG_EXP, Some(20), None)
            .stat_range(STAT_MINION_SPEED_EXP, Some(7), None)
            .build("rg_minion_dmg_spd", 20),
        rg().stat_range(STAT_MINION_DMG_EXP, Some(20), None)
            .group(minion_crit_any())
            .build("rg_minion_dmg_crit", 20),
        rg().stat_range(STAT_MINION_SPEED_EXP, Some(7), None)
            .group(minion_crit_any())
            .build("rg_minion_spd_crit", 20),
        rg().min_quality(40)
            .group(minion_breach_any())
            .build("rg_minion_breach_q40", 25),
        rg().group(minion_crit_any())
            .stat_range(STAT_MINION_ALL_RES_EXP, Some(18), None)
            .build("rg_minion_crit_res", 20),
        rg().group(flat_atk_primary())
            .group(flat_atk_secondary())
            .build("rg_flat_atk_crit", 25),
        rg().group(ele_dmg_1_0_1())
            .stat_range(STAT_CAST_SPEED_EXP, Some(12), None)
            .build("rg_ele_dmg_cast", 25),
        rg().group(rithva_any()).build("rg_rithva_reseff", 25),
    ]
}

pub(crate) fn belt_query_specs() -> Vec<SurfaceQuerySpec> {
    let bl = || SurfaceQueryBuilder::new("accessory.belt");
    let melee_splash_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_SPLASH_CRAFT },
                { "id": STAT_MELEE_SPLASH_EXP },
                { "id": STAT_MELEE_SPLASH_FRAC }
            ]
        })
    };
    let minion_belt_sec = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_AOE_EXP, "value": { "min": 14 } },
                { "id": STAT_OFFERING_DUR_EXP, "value": { "min": 30 } },
                { "id": STAT_MELEE_SPLASH_CRAFT }
            ]
        })
    };
    let sevira_ring_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_RING_BONUS_LEFT_FRAC, "value": { "min": 10 } },
                { "id": STAT_RING_BONUS_RIGHT_FRAC, "value": { "min": 10 } }
            ]
        })
    };
    let charm_slots_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_CHARM_SLOTS_IMP, "value": { "min": 2 } },
                { "id": STAT_CHARM_SLOTS_EXP, "value": { "min": 1 } },
                { "id": STAT_CHARM_SLOTS_FRAC, "value": { "min": 1 } }
            ]
        })
    };
    vec![
        bl().stat_range(STAT_LIFE, Some(100), None)
            .stat_range(STAT_ELE_RES, Some(70), None)
            .stat_range(STAT_CHAOS_RES, Some(18), None)
            .build("bl_life_res_chaos", 25),
        bl().stat_range(STAT_LIFE, Some(110), None)
            .stat_range(STAT_ELE_RES, Some(80), None)
            .build("bl_life_res", 25),
        bl().stat_range(STAT_ELE_RES, Some(60), None)
            .stat_range(STAT_CHAOS_RES, Some(20), None)
            .build("bl_res_chaos", 20),
        bl().group(charm_slots_any())
            .stat_range(STAT_LIFE, Some(80), None)
            .build("bl_charm_slots", 25),
        bl().group(melee_splash_any()).build("bl_minion_splash", 25),
        bl().stat_range(STAT_MINION_LIFE_EXP, Some(18), None)
            .group(minion_belt_sec())
            .build("bl_minion_life_aoe", 25),
        bl().group(sevira_ring_any()).build("bl_sevira_ring", 20),
        bl().min_ilvl(82).unfractured().build("bl_i82_base", 20),
    ]
}

pub(crate) fn wand_query_specs() -> Vec<SurfaceQuerySpec> {
    let wd = || SurfaceQueryBuilder::new("weapon.wand");
    let spell_min = |mn: u64, mx: Option<u64>| {
        let mut val = serde_json::Map::new();
        val.insert("min".into(), serde_json::json!(mn));
        if let Some(m) = mx {
            val.insert("max".into(), serde_json::json!(m));
        }
        let v = serde_json::Value::Object(val);
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_LIGHTNING_SPELL_LVL_EXP, "value": v.clone() },
                { "id": STAT_FIRE_SPELL_LVL_EXP, "value": v.clone() },
                { "id": STAT_COLD_SPELL_LVL_EXP, "value": v.clone() },
                { "id": STAT_PHYS_SPELL_LVL_EXP, "value": v }
            ]
        })
    };
    let spell4_cast_grp = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPELL_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_LIGHTNING_SPELL_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_FIRE_SPELL_LVL_EXP, "value": { "min": 4 } }
            ]
        })
    };
    let allspell_and_frac4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPELL_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_SPELL_LVL_FRAC, "value": { "min": 4 } },
                { "id": STAT_LIGHTNING_SPELL_LVL_FRAC, "value": { "min": 4 } },
                { "id": STAT_FIRE_SPELL_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    let spell3_all_or_ele = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPELL_LVL_EXP, "value": { "min": 3, "max": 3 } },
                { "id": STAT_LIGHTNING_SPELL_LVL_EXP, "value": { "min": 3, "max": 3 } },
                { "id": STAT_FIRE_SPELL_LVL_EXP, "value": { "min": 3, "max": 3 } },
                { "id": STAT_COLD_SPELL_LVL_EXP, "value": { "min": 3, "max": 3 } }
            ]
        })
    };
    vec![
        wd().group(spell4_cast_grp())
            .stat_range(STAT_CAST_SPEED_EXP, Some(20), None)
            .build("wd_spell4_cast", 25),
        wd().group(spell_min(5, None)).build("wd_spell5", 25),
        wd().group(allspell_and_frac4()).build("wd_allspell4", 25),
        wd().group(spell_min(4, Some(4))).build("wd_spell4", 25),
        wd().group(spell3_all_or_ele()).build("wd_spell3", 20),
        wd().min_ilvl(81).unfractured().build("wd_i81_base", 20),
    ]
}

pub(crate) fn quarterstaff_query_specs() -> Vec<SurfaceQuerySpec> {
    let qs = || SurfaceQueryBuilder::new("weapon.warstaff");
    let melee_or_atk3 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_CRAFT, "value": { "min": 3 } }
            ]
        })
    };
    vec![
        qs().sockets(2, None)
            .min_pdps(600)
            .group(melee_or_atk3())
            .build("qs_2s_pdps600_melee3", 25),
        qs().sockets(2, None)
            .min_dps(650)
            .group(melee_or_atk3())
            .build("qs_2s_dps650_melee3", 25),
        qs().sockets(2, None)
            .min_pdps(500)
            .build("qs_2s_pdps500", 25),
        qs().sockets(2, None)
            .min_pdps(650)
            .build("qs_2s_pdps650", 25),
        qs().sockets(2, None)
            .min_pdps(800)
            .build("qs_2s_pdps800", 25),
        qs().sockets(2, None)
            .min_dps(650)
            .build("qs_2s_dps650", 20),
        qs().sockets(2, None)
            .min_ilvl(82)
            .unfractured()
            .build("qs_2s_i82_base", 20),
    ]
}

pub(crate) fn bow_query_specs() -> Vec<SurfaceQuerySpec> {
    let bw = || SurfaceQueryBuilder::new("weapon.bow");
    let proj4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    let no_proj4 = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    vec![
        bw().sockets(2, None)
            .min_pdps(400)
            .group(proj4())
            .build("bw_2s_pdps400_proj4", 25),
        bw().sockets(2, None)
            .min_dps(550)
            .group(proj4())
            .build("bw_2s_dps550_proj4", 25),
        bw().sockets(2, None)
            .min_dps(450)
            .group(no_proj4())
            .build("bw_2s_dps450_noproj", 20),
        bw().sockets(2, None)
            .min_ilvl(82)
            .unfractured()
            .build("bw_2s_i82_base", 20),
    ]
}

pub(crate) fn quiver_query_specs() -> Vec<SurfaceQuerySpec> {
    // PoE2 1.0 Quivers cap at +1 Projectile Skills (no +2 tier exists in 1.0);
    // endgame Deadeye Quivers scale via Ulaman (`Projectile Speed also applies to Damage with Bows`),
    // Projectile Speed + Attack Crit Multi, Bow Skill Damage + Attack Speed, +1 Proj, and i82 bases.
    let qv = || SurfaceQueryBuilder::new("armour.quiver");
    let ulaman_bow = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_ULAMAN_PROJ_BOW_DES },
                { "id": STAT_ULAMAN_PROJ_BOW_EXP }
            ]
        })
    };
    let as_or_proj_spd = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_ATK_SPEED_EXP, "value": { "min": 10 } },
                { "id": STAT_PROJ_SPEED_EXP, "value": { "min": 25 } }
            ]
        })
    };
    vec![
        qv().group(ulaman_bow()).build("qv_ulaman_bow", 25),
        qv().stat_range(STAT_BOW_SKILL_DMG_EXP, Some(25), None)
            .stat_range(STAT_ATK_CRIT_DMG_EXP, Some(20), None)
            .group(as_or_proj_spd())
            .build("qv_flat_bow_crit", 25),
        qv().stat_range(STAT_PROJ_SPEED_EXP, Some(30), None)
            .stat_range(STAT_ATK_CRIT_DMG_EXP, Some(25), None)
            .build("qv_proj_spd_crit", 25),
        qv().stat_range(STAT_BOW_SKILL_DMG_EXP, Some(35), None)
            .stat_range(STAT_ATK_SPEED_EXP, Some(11), None)
            .stat_range(STAT_ATK_CRIT_DMG_EXP, Some(25), None)
            .build("qv_high_dps", 25),
        qv().stat_range(STAT_PROJ_LVL_EXP, Some(1), Some(1))
            .build("qv_proj1", 20),
        qv().min_ilvl(82).unfractured().build("qv_i82_base", 20),
    ]
}

pub(crate) fn jewel_query_specs(canon_key: &str) -> Vec<SurfaceQuerySpec> {
    let jw = || SurfaceQueryBuilder::new("jewel");
    let minion_jw = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_SPEED_EXP, "value": { "min": 3 } },
                { "id": STAT_MINION_CRIT_DMG_EXP, "value": { "min": 16 } },
                { "id": STAT_MINION_CRIT_CHANCE_EXP, "value": { "min": 12 } }
            ]
        })
    };
    let sapphire_crit = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPELL_CRIT_CHANCE_EXP, "value": { "min": 10 } },
                { "id": STAT_SPELL_CRIT_DMG_EXP, "value": { "min": 10 } },
                { "id": STAT_CRIT_CHANCE_EXP, "value": { "min": 10 } },
                { "id": STAT_CRIT_DMG_EXP, "value": { "min": 10 } }
            ]
        })
    };
    let ruby_melee_crit = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_DMG_EXP, "value": { "min": 10 } },
                { "id": STAT_CRIT_DMG_EXP, "value": { "min": 10 } },
                { "id": STAT_CRIT_CHANCE_EXP, "value": { "min": 10 } }
            ]
        })
    };
    let emerald_bow_crit = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_BOW_DMG_EXP, "value": { "min": 10 } },
                { "id": STAT_ATK_CRIT_DMG_EXP, "value": { "min": 10 } },
                { "id": STAT_PROJ_SPEED_EXP, "value": { "min": 10 } },
                { "id": STAT_ATK_SPEED_EXP, "value": { "min": 3 } }
            ]
        })
    };
    match canon_key {
        "Ruby Jewel" => vec![
            jw().base_type("Ruby")
                .group(ruby_melee_crit())
                .build("jw_ruby_melee_crit", 25),
            jw().base_type("Ruby")
                .min_ilvl(75)
                .build("jw_ruby_all", 25),
            jw().base_type("Ruby")
                .min_ilvl(80)
                .unfractured()
                .build("jw_ruby_i80", 20),
        ],
        "Emerald Jewel" => vec![
            jw().base_type("Emerald")
                .group(emerald_bow_crit())
                .build("jw_emerald_bow_crit", 25),
            jw().base_type("Emerald")
                .min_ilvl(75)
                .build("jw_emerald_all", 25),
            jw().base_type("Emerald")
                .min_ilvl(80)
                .unfractured()
                .build("jw_emerald_i80", 20),
        ],
        _ => vec![
            jw().base_type("Sapphire")
                .stat_range(STAT_PCT_MAX_ES_EXP, Some(10), None)
                .build("jw_sapphire_es", 25),
            jw().base_type("Sapphire")
                .stat_range(STAT_CAST_SPEED_EXP, Some(3), None)
                .build("jw_sapphire_cast", 25),
            jw().base_type("Sapphire")
                .group(minion_jw())
                .build("jw_sapphire_minion", 25),
            jw().base_type("Sapphire")
                .group(sapphire_crit())
                .build("jw_sapphire_crit", 25),
            jw().base_type("Sapphire")
                .min_ilvl(75)
                .build("jw_sapphire_all", 25),
        ],
    }
}

/// Build the full list of active [`SurfaceQuerySpec`]s for `(canon_key, slot_id)`.
pub(crate) fn query_specs_for_slot(canon_key: &str, slot_id: u8) -> Vec<SurfaceQuerySpec> {
    match slot_id {
        SLOT_BOOTS => match canon_key {
            "Boots (DEX/INT)" => boots_dex_int_query_specs(),
            _ => boots_int_query_specs(),
        },
        SLOT_GLOVES => match canon_key {
            "Gloves (STR)" => gloves_str_query_specs(),
            "Gloves (STR/DEX)" => gloves_str_dex_query_specs(),
            "Gloves (STR/INT)" => gloves_hybrid_query_specs("str_int"),
            "Gloves (DEX/INT)" => gloves_hybrid_query_specs("dex_int"),
            _ => gloves_int_query_specs(),
        },
        SLOT_HELMET => helmet_int_query_specs(),
        SLOT_FOCUS => focus_query_specs(),
        SLOT_SHIELD => match canon_key {
            "Crest Shield" => crest_shield_query_specs(),
            _ => tower_shield_query_specs(),
        },
        SLOT_BODY => body_armour_int_query_specs(),
        SLOT_AMULET => amulet_query_specs(),
        SLOT_TWO_HAND_SWORD => two_hand_sword_query_specs(),
        SLOT_CROSSBOW => crossbow_query_specs(),
        SLOT_SCEPTRE => sceptre_query_specs(),
        SLOT_RING => ring_query_specs(),
        SLOT_BELT => belt_query_specs(),
        SLOT_WAND => wand_query_specs(),
        SLOT_QUARTERSTAFF => quarterstaff_query_specs(),
        SLOT_BOW => bow_query_specs(),
        SLOT_QUIVER => quiver_query_specs(),
        SLOT_JEWEL => jewel_query_specs(canon_key),
        _ => Vec::new(),
    }
}

/// Return all active query spec tags configured for `slot_key`, or `None` if unsupported.
pub fn active_spec_tags(slot_key: &str) -> Option<Vec<&'static str>> {
    let (canon_key, slot_id) = resolve_supported_surface_slot(slot_key)?;
    Some(
        query_specs_for_slot(canon_key, slot_id)
            .into_iter()
            .map(|s| s.tag)
            .collect(),
    )
}

/// Prune any `listings` and `queries` entries whose query tag is no longer present in `active_tags`.
/// Returns `(removed_listings, removed_queries)`.
pub fn prune_obsolete_surface_tags(
    listings: &mut Vec<SurfaceListing>,
    queries: &mut Vec<SurfaceQueryMeta>,
    active_tags: &[&str],
) -> (usize, usize) {
    let allowed: HashSet<&str> = active_tags.iter().copied().collect();
    let before_l = listings.len();
    let before_q = queries.len();
    listings.retain(|l| allowed.contains(l.source_query.as_str()));
    queries.retain(|q| allowed.contains(q.tag.as_str()));
    (before_l - listings.len(), before_q - queries.len())
}

#[cfg(test)]
mod query_unit_tests {
    use super::*;

    fn count_stat_filters(body: &serde_json::Value) -> usize {
        body["query"]["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                    .sum()
            })
            .unwrap_or(0)
    }

    #[test]
    fn all_slot_query_specs_obey_4_filter_cap_and_cover_1_0_1_strata() {
        for &slot in SUPPORTED_SURFACE_SLOTS {
            let (canon, sid) = resolve_supported_surface_slot(slot).unwrap();
            let specs = query_specs_for_slot(canon, sid);
            assert!(!specs.is_empty(), "slot {canon} must have specs");
            for s in &specs {
                let n = count_stat_filters(&s.body);
                assert!(
                    n <= 4,
                    "slot {canon} query '{}' exceeded 4 unauth stat filters (got {n})",
                    s.tag
                );
                assert_eq!(s.body["query"]["status"]["option"], "securable");
                let r = s.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"]
                    .as_str()
                    .unwrap_or("");
                assert!(
                    matches!(r, "nonunique" | "rare" | "magic" | "normal"),
                    "slot {canon} query '{}' missing nonunique rarity gate (got '{r}')",
                    s.tag
                );
                assert!(
                    s.body["query"]["filters"]["trade_filters"]["filters"]["price"]["min"].is_null(),
                    "slot {canon} query '{}' MUST NOT use trade_filters.price.min selection bias (poisons stratum floor!)",
                    s.tag
                );
            }
        }

        // 2H Sword base query has NO min_pdps
        let tws_base = two_hand_sword_query_specs()
            .into_iter()
            .find(|s| s.tag == "tws_2s_pdps700_base")
            .unwrap();
        assert!(tws_base.body["query"]["filters"]["equipment_filters"]["filters"]["pdps"].is_null());

        // Focus: fractured minion/spell IDs + Eldra min_es == 260
        let foc = focus_query_specs();
        let foc_dump: String = foc.iter().map(|s| s.body.to_string()).collect();
        assert!(foc_dump.contains(STAT_MINION_LVL_FRAC));
        assert!(foc_dump.contains(STAT_SPELL_LVL_FRAC));
        let eldra = foc.iter().find(|s| s.tag == "f_eldra_es300").unwrap();
        assert_eq!(eldra.body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"], 260);

        // Wand: explicit + fractured all Spell Skills
        let wd_dump: String = wand_query_specs().iter().map(|s| s.body.to_string()).collect();
        assert!(wd_dump.contains(STAT_SPELL_LVL_EXP));
        assert!(wd_dump.contains(STAT_SPELL_LVL_FRAC));

        // Quiver, Belt, Ring, Amulet new tags
        assert!(quiver_query_specs().iter().any(|s| s.tag == "qv_flat_bow_crit"));
        let bl_charm = belt_query_specs().into_iter().find(|s| s.tag == "bl_charm_slots").unwrap();
        assert!(bl_charm.body.to_string().contains(STAT_CHARM_SLOTS_IMP));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_flat_atk_crit"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_ele_dmg_cast"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_dualcrit_q40"));
        let rg_q60 = ring_query_specs()
            .into_iter()
            .find(|s| s.tag == "rg_minion_dualcrit_q60")
            .unwrap();
        assert_eq!(rg_q60.body["query"]["type"], "Breach Ring");
        assert_eq!(
            rg_q60.body["query"]["filters"]["misc_filters"]["filters"]["quality"]["min"],
            50
        );
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_dualcrit_dmg"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_breach_q60_dualcrit"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_spd_crit_q40"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_t1_dmg_spd_crit"));
        assert!(amulet_query_specs().iter().any(|s| s.tag == "a_melee4_spirit"));
        assert!(amulet_query_specs().iter().any(|s| s.tag == "a_proj3_spirit"));
        assert!(amulet_query_specs().iter().any(|s| s.tag == "a_minion2_spirit"));

        // Sapphire Jewel queries ONLY PoE2 base type "Sapphire" (NOT "Sapphire Jewel" -> HTTP 400!)
        let sap = jewel_query_specs("Sapphire Jewel");
        assert!(sap.iter().any(|s| s.tag == "jw_sapphire_es"));
        for s in &sap {
            assert_eq!(s.body["query"]["type"], "Sapphire");
        }
        for s in &jewel_query_specs("Ruby Jewel") {
            assert_eq!(s.body["query"]["type"], "Ruby");
        }
        for s in &jewel_query_specs("Emerald Jewel") {
            assert_eq!(s.body["query"]["type"], "Emerald");
        }
    }
}
