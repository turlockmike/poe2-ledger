//! Per-slot zero-allocation live surface evaluators for Weapons, Quivers, and Jewels:
//! Sceptre, Wand, Quarterstaff, Bow, Quiver, Jewel, Two-Hand Sword, and Crossbow.

#![forbid(unsafe_code)]

use super::{
    ExtractedStateStats, LiveSurfaceValuator, StratumKey, SurfaceSlot, bucket_sword_skill,
    bucket_xbow_proj, extract_state_mf, is_upper_ood_stats, jewel_base_tier_from_meta,
    round_surface_div,
};
use poe2_craft_solver::state::{ItemMeta, SCEPTRE_TIER_META, SCEPTRE_TIER_RATTLING};

impl LiveSurfaceValuator {
    pub(super) fn eval_sceptre_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Sceptre);
        let eval_k = |k: StratumKey, sp: f64| self.eval_in_stratum_mf(k, sp, s.eff_res, Some(&q_mf));
        let bt = meta.sceptre_base_tier;
        let mk = |t: u8, m: u8| StratumKey {
            minion_skills: m,
            base_tier: t,
            ..Default::default()
        };
        let m = s.minion_skills.min(4);

        // Sceptre `< +3 Minion` Grounding (`Plague Crusher`, `Omen Sceptre`):
        // A `+0/+1/+2 Minion` Sceptre without genuine high-Spirit (`>= 165`) Ally/Aura chase
        // MUST NOT escape OOD to a `2.6d–6d` GBDT hallucination! Keep it grounded in `m == 0`
        // surface comps (or strictly below `m == 3/4` floor) and capped.
        if m == 0 && (s.eff_res < 65.0 || s.proj_es < 145.0) {
            let m0_key = [mk(bt, 0), mk(SCEPTRE_TIER_META, 0), mk(0, 0), mk(SCEPTRE_TIER_RATTLING, 0)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()));
            let max_cap = if s.proj_es < 145.0 { 0.35 } else { 1.0 };
            if let Some(k0) = m0_key {
                let max_sp = self.strata[&k0]
                    .last()
                    .map(|p| p.proj_es)
                    .unwrap_or(s.proj_es);
                let clamped_sp = s.proj_es.min(max_sp);
                if let Some((f, v)) = eval_k(k0, clamped_sp) {
                    let cap_fair = v.min(max_cap);
                    let cap_fast = f.min(cap_fair * 0.85).min(max_cap * 0.85);
                    return Some((round_surface_div(cap_fast), round_surface_div(cap_fair)));
                }
            }
            // Surface is populated (e.g. only +3/+4 Minion strata fetched) — keep +0 Minion grounded!
            return Some((0.02, 0.05_f64.min(max_cap)));
        }
        if (m == 1 || m == 2) && s.proj_es < 145.0 {
            let m3_or_4 = eval_k(mk(bt, 3), s.proj_es)
                .or_else(|| eval_k(mk(bt, 4), s.proj_es))
                .or_else(|| eval_k(mk(SCEPTRE_TIER_META, 4), s.proj_es));
            if let Some((f, v)) = m3_or_4 {
                let cap_fair = (v * 0.35).min(0.40);
                let cap_fast = (f * 0.35).min(cap_fair);
                return Some((round_surface_div(cap_fast), round_surface_div(cap_fair)));
            }
            return Some((0.02, 0.05));
        }

        // High-Spirit OOD guard for genuine `+3/+4` Minion or Ally/Aura chase Sceptres
        if s.proj_es >= 145.0
            && let Some(pts) = self.strata.get(&mk(bt, m))
        {
            let max_sp = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            if s.proj_es > max_sp + 30.0 {
                return None;
            }
        }
        eval_k(mk(bt, m), s.proj_es)
            .or_else(|| {
                if m >= 4 {
                    let ratio = self.empirical_stratum_ratio(mk(bt, 4), mk(bt, 3))?;
                    eval_k(mk(bt, 3), s.proj_es).map(|(f, v)| (f * ratio, v * ratio))
                } else if m == 3 {
                    let ratio = self.empirical_stratum_ratio(mk(bt, 3), mk(bt, 4))?;
                    eval_k(mk(bt, 4), s.proj_es).map(|(f, v)| (f * ratio, v * ratio))
                } else {
                    eval_k(mk(bt, 0), s.proj_es)
                }
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    pub(super) fn eval_wand_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Wand);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let sp = s.spell_skills.min(5);
        let mk = |l: u8| StratumKey {
            spell_skills: l,
            ..Default::default()
        };
        if let Some(&st) = self.stratum_stats.get(&mk(sp))
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0)
        {
            return None;
        }
        eval_k(mk(sp))
            .or_else(|| {
                if sp >= 5 {
                    let &st = self.stratum_stats.get(&mk(4))?;
                    if is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0) {
                        return None;
                    }
                    let ratio = self.empirical_stratum_ratio(mk(5), mk(4))?;
                    eval_k(mk(4)).map(|(f, v)| (f * ratio, v * ratio))
                } else if sp == 4 {
                    let &st = self.stratum_stats.get(&mk(3))?;
                    if is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0) {
                        return None;
                    }
                    let ratio = self.empirical_stratum_ratio(mk(4), mk(3))?;
                    eval_k(mk(3)).map(|(f, v)| (f * ratio, v * ratio))
                } else {
                    if let Some(&st) = self.stratum_stats.get(&mk(0)) {
                        if is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0) {
                            return None;
                        }
                        return eval_k(mk(0));
                    }
                    // Sub-`+4` Wand (`+0..+3` Spell Skills, e.g. `+2 Phys Spell`) when surface only
                    // fetched `wd_spell4` / `wd_spell5`: strictly dominated by `+4` Spell Wands —
                    // ground below `mk(4)` instead of escaping to inflated GBDT!
                    if let Some((f4, v4)) = eval_k(mk(4)) {
                        let scale = if sp >= 3 { 0.45 } else { 0.20 };
                        let v = if v4 <= 0.15 {
                            (v4 * scale).min(0.02)
                        } else {
                            v4 * scale
                        };
                        let f = (f4 * scale).min(v);
                        return Some((f, v));
                    }
                    None
                }
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    pub(super) fn eval_quarterstaff_state_opt(
        &self,
        s: ExtractedStateStats,
        _meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Quarterstaff);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let sk = s.eff_sockets.clamp(1, 3);
        let sb = bucket_sword_skill(s.melee_skills);
        let mk = |k: u8, m: u8| StratumKey {
            sockets: k,
            melee_skills: m,
            ..Default::default()
        };
        let target_k = if sb >= 4 {
            [mk(sk, 4), mk(2, 4), mk(sk, 3), mk(2, 3), mk(sk, 0), mk(2, 0)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
        } else if sb == 3 {
            [mk(sk, 3), mk(2, 3), mk(sk, 0), mk(2, 0)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
        } else {
            [mk(sk, 0), mk(2, 0)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?
        };
        if let Some(&st) = self.stratum_stats.get(&target_k)
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 100.0, 50.0)
        {
            return None;
        }
        let (mut q_fast, mut q_fair) = eval_k(target_k)?;
        if sb >= 3
            && target_k.melee_skills >= 3
            && self.strata.get(&mk(sk.max(2), 0)).is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = eval_k(mk(sk.max(2), 0))
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }
        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_bow_state_opt(&self, s: ExtractedStateStats, _meta: &ItemMeta) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Bow);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let sk = s.eff_sockets.clamp(1, 3);
        let pb = if s.proj_skills >= 4 { 4 } else { 0 };
        let mk = |k: u8, p: u8| StratumKey {
            sockets: k,
            proj_skills: p,
            ..Default::default()
        };
        let target_k = [mk(sk, pb), mk(2, pb), mk(sk, 0), mk(2, 0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_k)
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 90.0, 50.0)
        {
            return None;
        }
        eval_k(target_k).map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    pub(super) fn eval_quiver_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Quiver);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let p = s.proj_skills.min(1);
        let mk = |pr: u8, ulaman: bool| StratumKey {
            proj_skills: pr,
            has_grenade: ulaman,
            ..Default::default()
        };
        let target_k = if s.has_ulaman_proj_to_bow {
            // Ulaman (`Projectile Speed also applies to Damage with Bows`) MUST match Ulaman
            // comps; never collapse onto non-Ulaman junk Quivers!
            [mk(p, true), mk(0, true)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
        } else {
            [mk(p, false), mk(0, false)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
        };
        let pts = self.strata.get(&target_k)?;
        let &st = self.stratum_stats.get(&target_k)?;
        if is_upper_ood_stats(st, s.proj_es, s.eff_res, 15.0, 15.0) {
            return None;
        }
        // High-DPS endgame Deadeye Quiver guard: require >= 3 closely comparable high-DPS listings
        // so a 5xT1 Quiver (e.g. T1 Phys + T1 Light + T1 Proj Speed + T1 AS + T1 Crit Multi) NEVER
        // collapses onto 1ex-5ex mid-tier Quivers — cleanly delegating to Quiver GBDT instead.
        if s.proj_es >= 165.0 {
            let local_hi = pts
                .iter()
                .filter(|pt| pt.proj_es >= s.proj_es - 25.0 && pt.eff_res >= s.eff_res - 25.0)
                .count();
            if local_hi < 3 {
                return None;
            }
        }
        eval_k(target_k).map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    pub(super) fn eval_jewel_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let slot = self.surface_slot.unwrap_or(SurfaceSlot::SapphireJewel);
        let q_mf = extract_state_mf(&s, slot);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let bt = jewel_base_tier_from_meta(meta);
        let mk = |t: u8| StratumKey {
            base_tier: t,
            ..Default::default()
        };
        let target_k = [mk(bt), mk(0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_k)
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 40.0, 35.0)
        {
            return None;
        }
        eval_k(target_k).map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    pub(super) fn eval_two_hand_sword_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::TwoHandSword);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let socks = s.eff_sockets.clamp(1, 3);
        let sock_key = socks.clamp(2, 3);
        let skill_b = bucket_sword_skill(s.melee_skills);
        let mk = |sk: u8, sk_b: u8| StratumKey {
            sockets: sk,
            melee_skills: sk_b,
            ..Default::default()
        };
        let eval_at_sock = |sk: u8, sb: u8| -> Option<(f64, f64)> {
            let direct = mk(sk, sb);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return eval_k(direct);
            }
            let ref_candidates: &[u8] = if sb >= 4 {
                &[3, 0]
            } else if sb == 3 {
                &[4, 0]
            } else {
                &[3, 4]
            };
            for &ref_sb in ref_candidates {
                if let Some(ratio) = self.empirical_stratum_ratio(direct, mk(sk, ref_sb))
                    && let Some((f, m)) = eval_k(mk(sk, ref_sb))
                {
                    return Some((f * ratio, m * ratio));
                }
            }
            None
        };

        let (mut q_fast, mut q_fair) = if let Some(v) = eval_at_sock(socks, skill_b) {
            v
        } else {
            let alt_sk = if socks >= 3 { 2 } else if socks == 2 { 3 } else { 2 };
            let ratio = self
                .empirical_stratum_ratio(mk(socks, skill_b), mk(alt_sk, skill_b))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 3), mk(alt_sk, 3)))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 0), mk(alt_sk, 0)))?;
            eval_at_sock(alt_sk, skill_b).map(|(f, m)| (f * ratio, m * ratio))?
        };

        if skill_b >= 3
            && self.strata.get(&mk(sock_key, 0)).is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = eval_k(mk(sock_key, 0))
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        if !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 82
            && socks >= 2
            && s.proj_es >= 680.0
            && self.clean_base_floor_div > 0.0
        {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_crossbow_state_opt(
        &self,
        s: ExtractedStateStats,
        _meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Crossbow);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let socks = s.eff_sockets.clamp(1, 3);
        let proj_b = bucket_xbow_proj(s.proj_skills);
        let mk = |sk: u8, pb: u8, gr: bool| StratumKey {
            sockets: sk,
            proj_skills: pb,
            has_grenade: gr,
            ..Default::default()
        };

        let eval_proj = |sk: u8, pb: u8, gr: bool| -> Option<(f64, f64)> {
            let direct = mk(sk, pb, gr);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return eval_k(direct);
            }
            if gr {
                let base_k = mk(sk, pb, false);
                if self.strata.get(&base_k).is_some_and(|v| v.len() >= 3) {
                    let ratio = self.empirical_stratum_ratio(direct, base_k).unwrap_or(1.0);
                    return eval_k(base_k).map(|(f, m)| (f * ratio, m * ratio));
                }
                None
            } else {
                let gr_k = mk(sk, pb, true);
                let ratio = self.empirical_stratum_ratio(direct, gr_k)?;
                eval_k(gr_k).map(|(f, m)| (f * ratio, m * ratio))
            }
        };

        let eval_at_sock = |sk: u8| -> Option<(f64, f64)> {
            eval_proj(sk, proj_b, s.has_grenade).or_else(|| {
                let ref_pb = if proj_b >= 5 {
                    0
                } else if proj_b == 0 {
                    5
                } else {
                    0
                };
                let ratio = self.empirical_stratum_ratio(
                    mk(sk, proj_b, s.has_grenade),
                    mk(sk, ref_pb, s.has_grenade),
                )?;
                eval_proj(sk, ref_pb, s.has_grenade).map(|(f, m)| (f * ratio, m * ratio))
            })
        };

        let (mut q_fast, mut q_fair) = if let Some(v) = eval_at_sock(socks) {
            v
        } else {
            let alt_sk = if socks >= 3 {
                2
            } else if socks == 2 {
                1
            } else {
                2
            };
            let ratio = self
                .empirical_stratum_ratio(mk(socks, proj_b, false), mk(alt_sk, proj_b, false))
                .or_else(|| {
                    self.empirical_stratum_ratio(mk(socks, 0, false), mk(alt_sk, 0, false))
                })?;
            eval_at_sock(alt_sk).map(|(f, m)| (f * ratio, m * ratio))?
        };

        if proj_b >= 5
            && self
                .strata
                .get(&mk(socks.clamp(2, 3), 0, false))
                .is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = eval_proj(socks.clamp(2, 3), 0, false)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        if s.has_grenade
            && self
                .strata
                .get(&mk(socks.clamp(2, 3), proj_b, false))
                .is_some_and(|v| v.len() >= 3)
            && let Some((fn_g, mn_g)) = eval_k(mk(socks.clamp(2, 3), proj_b, false))
            && q_fair < mn_g
        {
            q_fair = mn_g;
            q_fast = q_fast.max(fn_g);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }
}
