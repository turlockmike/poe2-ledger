//! Diagnostic comp matching (`matching_comps`) and stratum summary reporting
//! (`strata_summaries`) for [`LiveSurfaceValuator`].

#![forbid(unsafe_code)]

use super::build::listing_eff_score_for_slot;
use super::{
    LiveSurfaceValuator, StratumKey, SurfaceSlot, body_base_tier_from_meta, bucket_sword_skill,
    bucket_xbow_proj, jewel_base_tier_from_meta, ring_base_tier_from_meta,
    robust_weighted_quantiles,
};
use crate::live_surface::types::{StratumSummary, SurfaceCompMatch, SurfaceListing};
use poe2_craft_solver::state::{
    CraftState, ItemMeta, SCEPTRE_TIER_META, SCEPTRE_TIER_RATTLING, SLOT_AMULET, SLOT_BOOTS,
};

fn listing_to_comp_match(l: &SurfaceListing, slot_id: u8, slot_key: &str) -> SurfaceCompMatch {
    let proj_es = if slot_id == SLOT_AMULET {
        l.spirit.max(l.proj_es)
    } else {
        l.proj_es
    };
    SurfaceCompMatch {
        id: l.id.clone(),
        name: l.name.clone(),
        base_type: l.base_type.clone(),
        price_div: l.price_div,
        price_label: l.price_label.clone(),
        proj_es,
        listed_es: l.listed_es,
        ms: l.ms,
        has_horror: l.has_horror,
        sockets: l.sockets,
        minion_skills: l.minion_skills,
        spell_skills: l.spell_skills,
        eff_res_score: (listing_eff_score_for_slot(l, slot_id, slot_key) * 10.0).round() * 0.1,
        key_stats: l.key_stats.clone(),
    }
}

impl LiveSurfaceValuator {
    /// Summarize all populated strata in this surface for terminal diagnostics.
    pub fn strata_summaries(&self) -> Vec<StratumSummary> {
        let mut keys: Vec<StratumKey> = self.strata.keys().copied().collect();
        keys.sort_by_key(|k| {
            (
                std::cmp::Reverse(k.base_tier),
                std::cmp::Reverse(k.all_skills),
                std::cmp::Reverse(k.minion_skills),
                std::cmp::Reverse(k.spell_skills),
                std::cmp::Reverse(k.melee_skills),
                std::cmp::Reverse(k.proj_skills),
                std::cmp::Reverse(k.spirit_tier),
                std::cmp::Reverse(k.sockets),
                std::cmp::Reverse(k.ms_tier),
                std::cmp::Reverse(k.has_horror),
                std::cmp::Reverse(k.has_grenade),
                std::cmp::Reverse(k.has_eldra),
            )
        });
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let pts = &self.strata[&k];
            if pts.is_empty() {
                continue;
            }
            let pw: Vec<(f64, f64)> = pts.iter().map(|p| (p.price_div, p.age_weight)).collect();
            let (q25, med) = robust_weighted_quantiles(&pw);
            let label = match self.surface_slot {
                Some(SurfaceSlot::BootsInt) => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S · {}% MS · {}", k.sockets, k.ms_tier, h_tag)
                }
                Some(SurfaceSlot::BootsDexInt) => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S EV/ES · {}% MS · {}", k.sockets, k.ms_tier, h_tag)
                }
                Some(SurfaceSlot::GlovesStr) => {
                    let h_tag = if k.has_horror { " · Horror" } else { "" };
                    let m_tag = if k.melee_skills > 0 {
                        format!(" · +{} Melee", k.melee_skills)
                    } else {
                        String::new()
                    };
                    format!("{}S STR{m_tag}{h_tag}", k.sockets)
                }
                Some(SurfaceSlot::GlovesStrDex) => {
                    let h_tag = if k.has_horror { " · Horror" } else { "" };
                    let m_tag = if k.melee_skills > 0 {
                        format!(" · +{} Melee", k.melee_skills)
                    } else {
                        String::new()
                    };
                    format!("{}S AR/EV{m_tag}{h_tag}", k.sockets)
                }
                Some(SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt) => {
                    let arch = if self.surface_slot == Some(SurfaceSlot::GlovesStrInt) {
                        "AR/ES"
                    } else {
                        "EV/ES"
                    };
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    let m_tag = if k.melee_skills > 0 {
                        format!(" · +{} Melee", k.melee_skills)
                    } else {
                        String::new()
                    };
                    format!("{}S {arch}{m_tag} · {}", k.sockets, h_tag)
                }
                Some(SurfaceSlot::GlovesInt) => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S · {}", k.sockets, h_tag)
                }
                Some(SurfaceSlot::HelmetInt) => match k.minion_skills {
                    m if m > 0 => format!("{}S · +{m} Minion", k.sockets),
                    _ => format!("{}S · Pure ES (0 Minion)", k.sockets),
                },
                Some(SurfaceSlot::Focus) => {
                    let base = match (k.minion_skills, k.spell_skills) {
                        (m, s) if m > 0 && s > 0 => format!("+{m} Minion · +{s} Spell"),
                        (m, 0) if m > 0 => format!("+{m} Minion"),
                        (0, s) if s > 0 => format!("+{s} Spell"),
                        _ => "Pure ES (0 Skill)".into(),
                    };
                    if k.has_eldra {
                        format!("{base} · Eldra")
                    } else {
                        base
                    }
                }
                Some(SurfaceSlot::TowerShield) => {
                    let e_tag = if k.has_eldra { " · Eldra" } else { "" };
                    format!("{}S Tower Shield{e_tag}", k.sockets.max(1))
                }
                Some(SurfaceSlot::CrestShield) => {
                    let e_tag = if k.has_eldra { " · Eldra" } else { "" };
                    format!("{}S Crest Shield{e_tag}", k.sockets.max(1))
                }
                Some(SurfaceSlot::BodyArmourInt) => {
                    let b_tag = if k.base_tier >= 2 {
                        "Top Base"
                    } else {
                        "Mid Base"
                    };
                    let sp_tag = match k.spirit_tier {
                        2 => "55+ Spirit",
                        1 => "45-54 Spirit",
                        _ => "No Spirit",
                    };
                    format!("{}S · {b_tag} · {sp_tag}", k.sockets.max(2))
                }
                Some(SurfaceSlot::Amulet) => {
                    let mut parts: Vec<String> = Vec::new();
                    if k.all_skills > 0 {
                        parts.push(format!("+{} All", k.all_skills));
                    }
                    if k.minion_skills > 0 {
                        parts.push(format!("+{} Minion", k.minion_skills));
                    }
                    if k.spell_skills > 0 {
                        parts.push(format!("+{} Spell", k.spell_skills));
                    }
                    if k.melee_skills > 0 {
                        parts.push(format!("+{} Melee", k.melee_skills));
                    }
                    if k.proj_skills > 0 {
                        parts.push(format!("+{} Proj", k.proj_skills));
                    }
                    if parts.is_empty() {
                        if k.base_tier >= 1 {
                            "0 Skill (High Rarity + Spirit)".into()
                        } else {
                            "0 Skill (Spirit)".into()
                        }
                    } else {
                        parts.join(" · ")
                    }
                }
                Some(SurfaceSlot::TwoHandSword) => match k.melee_skills {
                    4.. => format!("{}S · +4-5 Melee", k.sockets),
                    3 => format!("{}S · +3 Attack/Melee", k.sockets),
                    _ => format!("{}S · Pure pDPS", k.sockets),
                },
                Some(SurfaceSlot::Crossbow) => {
                    let g_tag = if k.has_grenade { " · Grenade" } else { "" };
                    match k.proj_skills {
                        5.. => format!("{}S · +5 Proj{g_tag}", k.sockets),
                        3..=4 => format!("{}S · +3-4 Proj{g_tag}", k.sockets),
                        _ => format!("{}S · Pure DPS{g_tag}", k.sockets),
                    }
                }
                Some(SurfaceSlot::Sceptre) => {
                    let b_tag = match k.base_tier {
                        SCEPTRE_TIER_RATTLING => "Rattling",
                        SCEPTRE_TIER_META => "Omen/Stoic/Clasped",
                        _ => "Off-Meta",
                    };
                    match k.minion_skills {
                        m if m > 0 => format!("{b_tag} · +{m} Minion · Spirit"),
                        _ => format!("{b_tag} · 0 Minion · Spirit"),
                    }
                }
                Some(SurfaceSlot::Ring) => {
                    let base = match k.base_tier {
                        2 => "Breach Ring",
                        1 => "Mnemonic/Unset Ring",
                        _ => "Standard Ring",
                    };
                    match (k.minion_skills > 0, k.spirit_tier > 0) {
                        (true, true) => format!("{base} (Minion + Rithva)"),
                        (true, false) => format!("{base} (Minion)"),
                        (false, true) => format!("{base} (Rithva)"),
                        (false, false) => base.into(),
                    }
                }
                Some(SurfaceSlot::Belt) => match (k.minion_skills > 0, k.spirit_tier > 0) {
                    (true, true) => "Belt (Minion + Sevira)".into(),
                    (true, false) => "Belt (Minion)".into(),
                    (false, true) => "Belt (Sevira)".into(),
                    (false, false) => "Belt (Life + Res)".into(),
                },
                Some(SurfaceSlot::Wand) => match k.spell_skills {
                    sp if sp > 0 => format!("+{sp} Spell Wand"),
                    _ => "0 Spell Wand".into(),
                },
                Some(SurfaceSlot::Quarterstaff) => match k.melee_skills {
                    4.. => format!("{}S Quarterstaff · +4-5 Melee", k.sockets.max(1)),
                    3 => format!("{}S Quarterstaff · +3 Attack/Melee", k.sockets.max(1)),
                    _ => format!("{}S Quarterstaff", k.sockets.max(1)),
                },
                Some(SurfaceSlot::Bow) => match k.proj_skills {
                    4.. => format!("{}S · +4+ Proj Bow", k.sockets.max(1)),
                    _ => format!("{}S · Pure DPS Bow", k.sockets.max(1)),
                },
                Some(SurfaceSlot::Quiver) => match (k.has_grenade, k.proj_skills) {
                    (true, p) if p > 0 => format!("Ulaman +{p} Proj Quiver"),
                    (true, _) => "Ulaman Quiver".into(),
                    (false, p) if p > 0 => format!("+{p} Proj Quiver"),
                    _ => "0 Proj Quiver".into(),
                },
                Some(
                    SurfaceSlot::SapphireJewel | SurfaceSlot::RubyJewel | SurfaceSlot::EmeraldJewel,
                ) => match k.base_tier {
                    1 => "Ruby Jewel".into(),
                    2 => "Emerald Jewel".into(),
                    _ => "Sapphire Jewel".into(),
                },
                None => format!("{}S", k.sockets),
            };
            out.push(StratumSummary {
                label,
                count: pts.len(),
                min_es: pts.first().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                max_es: pts.last().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                q25_div: (q25 * 100.0).round() * 0.01,
                median_div: (med * 100.0).round() * 0.01,
            });
        }
        out
    }

    /// Return the top `limit` closest live Trade2 listings matching `st`.
    pub fn matching_comps(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        limit: usize,
    ) -> Vec<SurfaceCompMatch> {
        if limit == 0 || !self.covers_item(meta) {
            return Vec::new();
        }
        let Some(slot) = self.surface_slot else {
            return Vec::new();
        };
        let s = Self::extract_state_stats(st, meta);

        let key = match slot {
            SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt => {
                let socks = s.eff_sockets.min(2);
                if s.ms_tier == 0 {
                    let mut bases: Vec<&SurfaceListing> = self
                        .surface
                        .listings
                        .iter()
                        .filter(|l| {
                            !l.corrupted
                                && !l.fractured
                                && l.sockets >= 2
                                && l.ilvl >= 82
                                && (l.source_query == "s2_i82_base_floor"
                                    || l.source_query == "bdi_2s_i82_base"
                                    || l.ms < 25)
                        })
                        .collect();
                    bases.sort_by(|a, b| a.price_div.total_cmp(&b.price_div));
                    return bases
                        .into_iter()
                        .take(limit)
                        .map(|l| listing_to_comp_match(l, SLOT_BOOTS, &self.surface.slot_key))
                        .collect();
                }
                let direct = StratumKey {
                    sockets: socks,
                    ms_tier: s.ms_tier,
                    has_horror: s.has_horror,
                    ..Default::default()
                };
                if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else {
                    StratumKey {
                        has_horror: true,
                        ..direct
                    }
                }
            }
            SurfaceSlot::GlovesStr | SurfaceSlot::GlovesStrDex => {
                let socks = s.eff_sockets.clamp(1, 2);
                let m = s.melee_skills.min(2);
                let mk = |sk: u8, ml: u8, hor: bool| StratumKey {
                    sockets: sk,
                    melee_skills: ml,
                    has_horror: hor,
                    ..Default::default()
                };
                [
                    mk(socks, m, s.has_horror),
                    mk(socks, m, false),
                    mk(socks, 0, s.has_horror),
                    mk(2, m, false),
                    mk(1, m, false),
                    mk(1, 0, false),
                ]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                .unwrap_or_default()
            }
            SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt => {
                let socks = s.eff_sockets.clamp(1, 2);
                let m = s.melee_skills.min(2);
                let mk = |sk: u8, ml: u8, hor: bool| StratumKey {
                    sockets: sk,
                    melee_skills: ml,
                    has_horror: hor,
                    ..Default::default()
                };
                [
                    mk(socks, m, s.has_horror),
                    mk(socks, m, false),
                    mk(socks, 0, s.has_horror),
                    mk(2, m, true),
                    mk(2, 0, true),
                    mk(1, 0, false),
                ]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                .unwrap_or_default()
            }
            SurfaceSlot::GlovesInt => {
                let socks = s.eff_sockets.clamp(1, 2);
                let direct = StratumKey {
                    sockets: socks,
                    has_horror: s.has_horror,
                    ..Default::default()
                };
                if socks == 1 {
                    let k1_nh = StratumKey {
                        sockets: 1,
                        has_horror: false,
                        ..Default::default()
                    };
                    let k2_nh = StratumKey {
                        sockets: 2,
                        has_horror: false,
                        ..Default::default()
                    };
                    [direct, k1_nh, k2_nh]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 2))
                        .unwrap_or(k1_nh)
                } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else {
                    StratumKey {
                        sockets: 2,
                        has_horror: true,
                        ..Default::default()
                    }
                }
            }
            SurfaceSlot::HelmetInt => {
                let socks = s.eff_sockets.clamp(1, 2);
                let alt_sk = if socks >= 2 { 1 } else { 2 };
                let mk = |sk: u8, m: u8| StratumKey {
                    sockets: sk,
                    minion_skills: m.min(2),
                    ..Default::default()
                };
                let direct = mk(socks, s.minion_skills);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self
                    .strata
                    .get(&mk(alt_sk, s.minion_skills))
                    .is_some_and(|v| !v.is_empty())
                {
                    mk(alt_sk, s.minion_skills)
                } else if s.minion_skills >= 2
                    && self.strata.get(&mk(socks, 2)).is_some_and(|v| !v.is_empty())
                {
                    mk(socks, 2)
                } else if self.strata.get(&mk(socks, 0)).is_some_and(|v| !v.is_empty()) {
                    mk(socks, 0)
                } else {
                    mk(alt_sk, 0)
                }
            }
            SurfaceSlot::Focus => {
                let mk_e = |m: u8, sp: u8, eldra: bool| StratumKey {
                    minion_skills: m.min(2),
                    spell_skills: sp.min(2),
                    has_eldra: eldra,
                    ..Default::default()
                };
                let mk = |m: u8, sp: u8| mk_e(m, sp, false);
                let direct = mk(s.minion_skills, s.spell_skills);
                let direct_eldra = mk_e(s.minion_skills, s.spell_skills, true);
                if s.has_eldra_focus && self.strata.get(&direct_eldra).is_some_and(|v| v.len() >= 2)
                {
                    direct_eldra
                } else if s.has_eldra_focus
                    && s.minion_skills == 0
                    && s.spell_skills == 0
                    && self.strata.get(&mk_e(0, 0, true)).is_some_and(|v| !v.is_empty())
                {
                    mk_e(0, 0, true)
                } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else if s.minion_skills >= 1
                    && self.strata.get(&mk(1, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(1, 0)
                } else if s.spell_skills >= 1
                    && self.strata.get(&mk(0, 1)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 1)
                } else {
                    mk(0, 0)
                }
            }
            SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
                let socks = s.eff_sockets.clamp(1, 2);
                let alt_sk = if socks >= 2 { 1 } else { 2 };
                let mk = |sk: u8, eldra: bool| StratumKey {
                    sockets: sk,
                    has_eldra: eldra,
                    ..Default::default()
                };
                if s.has_eldra_shield {
                    [mk(socks, true), mk(alt_sk, true), mk(socks, false), mk(alt_sk, false)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_else(|| mk(socks, false))
                } else {
                    [mk(socks, false), mk(alt_sk, false)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_else(|| mk(socks, false))
                }
            }
            SurfaceSlot::BodyArmourInt => {
                let socks = s.eff_sockets.clamp(2, 3);
                let bt = body_base_tier_from_meta(meta);
                let alt_bt = if bt >= 2 { 1 } else { 2 };
                let mk = |sk: u8, b: u8, sp: u8| StratumKey {
                    sockets: sk,
                    base_tier: b,
                    spirit_tier: sp,
                    ..Default::default()
                };
                [
                    mk(socks, bt, s.spirit_tier),
                    mk(socks, bt, 0),
                    mk(socks, alt_bt, s.spirit_tier),
                    mk(socks, alt_bt, 0),
                    mk(3, 2, 0),
                    mk(2, 2, 0),
                ]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                .unwrap_or_default()
            }
            SurfaceSlot::Amulet => {
                let mk = |m: u8, sp: u8, me: u8, pr: u8, all: u8, bt: u8| StratumKey {
                    minion_skills: m.min(4),
                    spell_skills: sp.min(4),
                    melee_skills: me.min(4),
                    proj_skills: pr.min(4),
                    all_skills: all.min(4),
                    base_tier: bt,
                    ..Default::default()
                };
                let max_sk = s
                    .minion_skills
                    .max(s.spell_skills)
                    .max(s.melee_skills)
                    .max(s.proj_skills)
                    .max(s.all_skills);
                let bt0 = if max_sk == 0 && s.rarity >= 30.0 { 1 } else { 0 };
                let direct = mk(
                    s.minion_skills,
                    s.spell_skills,
                    s.melee_skills,
                    s.proj_skills,
                    s.all_skills,
                    bt0,
                );
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if max_sk == 0 && bt0 == 1 {
                    return Vec::new();
                } else if s.all_skills >= 3
                    && self
                        .strata
                        .get(&mk(0, 0, 0, 0, 3, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 0, 0, 3, 0)
                } else if (s.minion_skills >= 3 || s.all_skills >= 3)
                    && self
                        .strata
                        .get(&mk(3, 0, 0, 0, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(3, 0, 0, 0, 0, 0)
                } else if (s.spell_skills >= 3 || s.all_skills >= 3)
                    && self
                        .strata
                        .get(&mk(0, 3, 0, 0, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 3, 0, 0, 0, 0)
                } else if (s.melee_skills >= 3 || s.all_skills >= 3)
                    && self
                        .strata
                        .get(&mk(0, 0, 3, 0, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 3, 0, 0, 0)
                } else if (s.proj_skills >= 3 || s.all_skills >= 3)
                    && self
                        .strata
                        .get(&mk(0, 0, 0, 3, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 0, 3, 0, 0)
                } else {
                    mk(0, 0, 0, 0, 0, 0)
                }
            }
            SurfaceSlot::TwoHandSword => {
                let socks = s.eff_sockets.clamp(2, 3);
                let sb = bucket_sword_skill(s.melee_skills);
                let mk = |sk: u8, b: u8| StratumKey {
                    sockets: sk,
                    melee_skills: b,
                    ..Default::default()
                };
                let direct = mk(socks, sb);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self.strata.get(&mk(2, sb)).is_some_and(|v| !v.is_empty()) {
                    mk(2, sb)
                } else if sb >= 3 && self.strata.get(&mk(2, 3)).is_some_and(|v| !v.is_empty()) {
                    mk(2, 3)
                } else if sb >= 3 && self.strata.get(&mk(2, 4)).is_some_and(|v| !v.is_empty()) {
                    mk(2, 4)
                } else {
                    mk(2, 0)
                }
            }
            SurfaceSlot::Crossbow => {
                let socks = s.eff_sockets.clamp(1, 3);
                let pb = bucket_xbow_proj(s.proj_skills);
                let mk = |sk: u8, b: u8, gr: bool| StratumKey {
                    sockets: sk,
                    proj_skills: b,
                    has_grenade: gr,
                    ..Default::default()
                };
                let direct = mk(socks, pb, s.has_grenade);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self
                    .strata
                    .get(&mk(socks, pb, false))
                    .is_some_and(|v| !v.is_empty())
                {
                    mk(socks, pb, false)
                } else if self
                    .strata
                    .get(&mk(2, pb, false))
                    .is_some_and(|v| !v.is_empty())
                {
                    mk(2, pb, false)
                } else {
                    mk(2, 0, false)
                }
            }
            SurfaceSlot::Sceptre => {
                let bt = meta.sceptre_base_tier;
                let mk = |t: u8, m: u8| StratumKey {
                    minion_skills: m,
                    base_tier: t,
                    ..Default::default()
                };
                let m = s.minion_skills.min(4);
                [mk(bt, m), mk(bt, 4), mk(bt, 3), mk(bt, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_else(|| mk(bt, m))
            }
            SurfaceSlot::Ring => {
                let bt = ring_base_tier_from_meta(meta);
                let is_m = u8::from(s.minion_score >= 25.0);
                let is_r = u8::from(s.rithva_reseff > 0.0);
                let mk = |t: u8, m: u8, r: u8| StratumKey {
                    base_tier: t,
                    minion_skills: m,
                    spirit_tier: r,
                    ..Default::default()
                };
                if is_r == 1 {
                    match [mk(bt, is_m, 1), mk(0, is_m, 1), mk(0, 0, 1)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else if is_m == 1 {
                    let has_breach_speed_combo = s.minion_speed >= 6.0
                        && s.minion_mod_count >= 3
                        && (s.minion_dmg >= 18.0
                            || s.minion_crit_chance >= 30.0
                            || s.minion_crit_damage >= 20.0);
                    let has_dual_t1_crit =
                        s.minion_crit_chance >= 34.0 && s.minion_crit_damage >= 24.0;
                    let has_dual_t1_chase =
                        has_dual_t1_crit && s.rarity >= 14.0 && s.minion_dmg >= 12.0;
                    let has_dual_crit_chase = s.minion_crit_chance >= 30.0
                        && s.minion_crit_damage >= 20.0
                        && (s.rarity >= 14.0 || s.minion_dmg >= 14.0);
                    let candidates = [mk(0, 1, 0), mk(bt, 1, 0), mk(2, 1, 0)];
                    let picked = candidates.into_iter().find(|k| {
                        if !self.strata.get(k).is_some_and(|v| !v.is_empty()) {
                            return false;
                        }
                        let Some(&st) = self.stratum_stats.get(k) else {
                            return true;
                        };
                        if has_breach_speed_combo && st.breach_speed_comps < 3 {
                            return false;
                        }
                        if has_dual_t1_chase {
                            st.dual_t1_chase_comps >= 3
                        } else if has_dual_t1_crit {
                            st.dual_t1_comps >= 3
                        } else if has_dual_crit_chase {
                            st.dual_chase_comps >= 3
                        } else {
                            true
                        }
                    });
                    match picked {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else {
                    [mk(bt, 0, 0), mk(0, 0, 0), mk(2, 0, 0)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_default()
                }
            }
            SurfaceSlot::Belt => {
                let is_m = u8::from(s.has_melee_splash || s.minion_score >= 25.0);
                let is_sev = u8::from(s.has_sevira);
                let k = StratumKey {
                    minion_skills: is_m,
                    spirit_tier: is_sev,
                    ..Default::default()
                };
                if (is_m == 1 || is_sev == 1)
                    && !self.strata.get(&k).is_some_and(|v| !v.is_empty())
                {
                    return Vec::new();
                }
                k
            }
            SurfaceSlot::Wand => {
                let mk = |sp: u8| StratumKey {
                    spell_skills: sp,
                    ..Default::default()
                };
                [mk(s.spell_skills.min(5)), mk(4), mk(3), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SurfaceSlot::Quarterstaff => {
                let sb = bucket_sword_skill(s.melee_skills);
                let mk = |sk: u8, m: u8| StratumKey {
                    sockets: sk,
                    melee_skills: m,
                    ..Default::default()
                };
                let sk = s.eff_sockets.clamp(1, 3);
                [mk(sk, sb), mk(2, sb), mk(sk, 3), mk(2, 3), mk(sk, 0), mk(2, 0), mk(1, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SurfaceSlot::Bow => {
                let sk = s.eff_sockets.clamp(1, 3);
                let pb = if s.proj_skills >= 4 { 4 } else { 0 };
                let mk = |k: u8, p: u8| StratumKey {
                    sockets: k,
                    proj_skills: p,
                    ..Default::default()
                };
                [mk(sk, pb), mk(2, pb), mk(sk, 0), mk(2, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SurfaceSlot::Quiver => {
                let p = s.proj_skills.min(1);
                let ul = s.has_ulaman_proj_to_bow;
                let mk = |pr: u8, u: bool| StratumKey {
                    proj_skills: pr,
                    has_grenade: u,
                    ..Default::default()
                };
                if ul {
                    match [mk(p, true), mk(0, true)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else {
                    [mk(p, false), mk(1, false), mk(0, false)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_default()
                }
            }
            SurfaceSlot::SapphireJewel | SurfaceSlot::RubyJewel | SurfaceSlot::EmeraldJewel => {
                let bt = jewel_base_tier_from_meta(meta);
                let mk = |t: u8| StratumKey {
                    base_tier: t,
                    ..Default::default()
                };
                [mk(bt), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
        };

        let Some(pts) = self.strata.get(&key) else {
            return Vec::new();
        };

        let (es_bw, res_bw, res_w) = slot.debug_comp_bw();

        let is_caster_focus_q = slot == SurfaceSlot::Focus
            && s.minion_skills == 0
            && (s.cast_speed >= 12.0
                || s.spell_crit_chance >= 35.0
                || s.spell_crit_damage >= 18.0
                || s.crit_score >= 40.0);
        let filter_caster_focus = is_caster_focus_q
            && pts
                .iter()
                .filter(|p| {
                    let l = &self.surface.listings[p.listing_idx];
                    l.cast_speed >= 12.0
                        || l.spell_crit_chance >= 35.0
                        || l.spell_crit_damage >= 18.0
                        || l.crit_score >= 40.0
                })
                .count()
                >= 2;

        let mut scored: Vec<(f64, &SurfaceListing)> = pts
            .iter()
            .filter_map(|p| {
                let l = &self.surface.listings[p.listing_idx];
                if filter_caster_focus
                    && !(l.cast_speed >= 12.0
                        || l.spell_crit_chance >= 35.0
                        || l.spell_crit_damage >= 18.0
                        || l.crit_score >= 40.0)
                {
                    return None;
                }
                let d_es = (p.proj_es - s.proj_es) / es_bw;
                let d_res = (p.eff_res - s.eff_res) / res_bw;
                let mut dist = d_es * d_es + res_w * d_res * d_res;
                if is_caster_focus_q {
                    let d_cast = (l.cast_speed - s.cast_speed) / 8.0;
                    let l_crit = l.spell_crit_chance.max(l.crit_score);
                    let s_crit = s.spell_crit_chance.max(s.crit_score);
                    let d_crit = (l_crit - s_crit) / 28.0;
                    dist += 0.95 * d_cast * d_cast + 0.75 * d_crit * d_crit;
                } else if slot == SurfaceSlot::Belt {
                    let d_ch = (l.chaos_res - s.chaos_res) / 7.5;
                    dist += 1.2 * d_ch * d_ch;
                } else if slot == SurfaceSlot::Ring {
                    let is_min_q = s.minion_score >= 25.0;
                    let is_breach_l = l.base_type.to_ascii_lowercase().contains("breach ring");
                    let has_breach_ess = if is_breach_l {
                        l.source_query == "rg_breach_q60"
                            || l.source_query == "rg_minion_dualcrit_q60"
                            || l.source_query == "rg_minion_breach_q60_dualcrit"
                            || (l.has_max_quality_20 && (l.crafted || l.fractured))
                    } else {
                        l.has_max_quality_20
                    };
                    let inferred_min_q = if l.quality > 0 {
                        0.0
                    } else if is_breach_l
                        && (l.source_query == "rg_minion_dualcrit_q60"
                            || l.minion_crit_chance >= 62.0
                            || l.minion_crit_damage >= 48.0)
                    {
                        60.0
                    } else if l.source_query == "rg_minion_dualcrit_q40"
                        || l.minion_crit_chance >= 53.0
                        || l.minion_crit_damage >= 41.0
                    {
                        40.0
                    } else {
                        0.0
                    };
                    let cap_q = if is_breach_l && has_breach_ess {
                        60.0
                    } else if is_breach_l || has_breach_ess {
                        40.0
                    } else {
                        20.0
                    };
                    let l_q = if l.corrupted {
                        if l.quality > 0 { l.quality as f64 } else { 20.0 }
                    } else if l.quality > 0 {
                        (l.quality as f64).max(cap_q)
                    } else {
                        cap_q.max(inferred_min_q)
                    };
                    let target_q = s.eff_quality as f64;
                    if target_q >= 35.0 || l_q >= 35.0 {
                        let (d_q, w_q) = if is_min_q {
                            ((l_q - target_q) / 8.0, 1.65)
                        } else {
                            ((l_q - target_q) / 14.0, 0.90)
                        };
                        dist += w_q * d_q * d_q;
                    }
                    let d_ch = (l.chaos_res - s.chaos_res) / 12.0;
                    let d_life = (l.max_life - s.max_life) / 45.0;
                    let d_flat_es = (l.flat_es - s.flat_es) / 28.0;
                    dist += 0.7 * (d_ch * d_ch + d_life * d_life + d_flat_es * d_flat_es);
                    if is_min_q {
                        let d_mcc = (l.minion_crit_chance - s.minion_crit_chance) / 7.5;
                        let d_mcd = (l.minion_crit_damage - s.minion_crit_damage) / 5.5;
                        let d_mdmg = (l.minion_dmg - s.minion_dmg) / 9.0;
                        let d_mspd = (l.minion_speed - s.minion_speed) / 2.5;
                        let d_mlife = (l.minion_life - s.minion_life) / 9.0;
                        let d_mcnt =
                            (l.minion_mod_count() as f64 - s.minion_mod_count as f64) / 0.75;
                        dist += 1.35 * d_mcc * d_mcc
                            + 1.35 * d_mcd * d_mcd
                            + 1.10 * d_mdmg * d_mdmg
                            + 1.45 * d_mspd * d_mspd
                            + 0.75 * d_mlife * d_mlife
                            + 1.30 * d_mcnt * d_mcnt;
                    }
                } else if matches!(slot, SurfaceSlot::GlovesStr | SurfaceSlot::GlovesStrDex) {
                    let d_as = (l.atk_speed - s.atk_speed) / 6.0;
                    let d_life = (l.max_life - s.max_life) / 55.0;
                    let d_flat = (l.flat_atk_dmg - s.flat_atk_dmg) / 20.0;
                    if s.melee_skills >= 2 {
                        let d_ar = (p.proj_es - s.proj_es) / 160.0;
                        dist = 0.25 * d_ar * d_ar
                            + 0.45 * d_res * d_res
                            + 0.90 * d_as * d_as
                            + 1.00 * d_life * d_life
                            + 0.90 * d_flat * d_flat;
                    } else {
                        dist += 0.90 * d_as * d_as + 0.50 * d_life * d_life + 0.40 * d_flat * d_flat;
                    }
                } else if slot == SurfaceSlot::Quiver {
                    let d_ps = (l.proj_speed - s.proj_speed) / 15.0;
                    let d_as = (l.atk_speed - s.atk_speed) / 5.0;
                    let d_cm = (l.crit_multi - s.crit_multi) / 12.0;
                    let d_bw = (l.bow_dmg - s.bow_dmg) / 18.0;
                    dist += 0.75 * (d_ps * d_ps + d_as * d_as + d_cm * d_cm + d_bw * d_bw);
                }
                Some((dist, l))
            })
            .collect();
        scored.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.price_div.total_cmp(&b.1.price_div))
        });

        let best_dist = scored.first().map(|(d, _)| *d).unwrap_or(0.0);
        let dist_cap = best_dist + 6.0;
        let close_cnt = scored.iter().take_while(|(d, _)| *d <= dist_cap).count();
        let take_n = if close_cnt >= limit {
            close_cnt.min(limit * 2)
        } else {
            limit
        };
        let mut picked: Vec<&SurfaceListing> = scored
            .into_iter()
            .take(take_n)
            .map(|(_, l)| l)
            .collect();
        picked.sort_by(|a, b| a.price_div.total_cmp(&b.price_div));
        picked
            .into_iter()
            .take(limit)
            .map(|l| listing_to_comp_match(l, self.slot_id, &self.surface.slot_key))
            .collect()
    }
}

