//! Per-slot zero-allocation live surface evaluators for Jewellery and Belt slots:
//! Ring (Minion / Breach / Rithva / Rarity), Belt (Sevira / Charm / Chaos), and Amulet.

#![forbid(unsafe_code)]

use super::{
    ExtractedStateStats, LiveSurfaceValuator, StratumKey, SurfaceSlot, TopK64,
    cap_single_outlier_weights, extract_state_mf, ring_base_tier_from_meta,
    robust_weighted_quantiles_cfg, round_surface_div, slot_fair_quantile,
};
use poe2_craft_solver::state::{ItemMeta, SLOT_BELT, SLOT_RING};

impl LiveSurfaceValuator {
    /// Multi-dimensional Ring kernel accounting distinctly for `max_life`, `flat_es`, `chaos_res`,
    /// `ele_res`, `rarity`, `minion_score`, `eff_quality` (`Essence of the Breach`), `rithva_reseff`,
    /// and open-affix craftability — strictly zero heap allocation using contiguous `RingPointFast`
    /// slices and stack-resident [`TopK64`].
    fn eval_ring_stratum(
        &self,
        key: StratumKey,
        s: ExtractedStateStats,
        target_is_unset: bool,
    ) -> Option<(f64, f64)> {
        let pts = self.ring_strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let target_is_minion = s.minion_score >= 25.0;
        let target_q = s.eff_quality as f64;
        let s_mcnt = s.minion_mod_count as f64;

        let mut top = TopK64::new();
        for p in pts {
            // On Minion Rings (`target_is_minion`), every individual minion axis (`crit_chance`,
            // `crit_damage`, `dmg`, `speed`, `life`, `mod_count`, `eff_minion_score`) AND every
            // non-minion axis (`life`, `es`, `chaos_res`, `ele_res`, `rarity`, `rithva`, `l_q`)
            // are already in `dist2` explicitly. Do NOT also add `d_proj` + `d_res` (which are
            // ~90% `minion_score` and previously triple-counted `minion_score`, allowing a cheap
            // `3c` Amanamu or Minion All Res roll to drown out exact `cc/cd` comps and jump a
            // 10d Q60 Breach Ring to 35-50d!).
            let (d_proj, w_proj, d_res, w_res) = if target_is_minion {
                (0.0, 0.0, 0.0, 0.0)
            } else {
                (
                    (p.proj_es - s.proj_es) / 36.0,
                    0.60,
                    (p.eff_res - s.eff_res) / 42.0,
                    0.75,
                )
            };
            let (d_life, w_life, d_es, w_es) = if target_is_minion {
                (
                    (p.max_life - s.max_life) / 90.0,
                    0.10,
                    (p.flat_es - s.flat_es) / 55.0,
                    0.10,
                )
            } else {
                (
                    (p.max_life - s.max_life) / 42.0,
                    0.85,
                    (p.flat_es - s.flat_es) / 26.0,
                    0.85,
                )
            };
            let d_chaos = (p.chaos_res - s.chaos_res) / 11.0;
            let d_ele = (p.ele_res - s.ele_res) / 38.0;
            let d_rar = (p.rarity - s.rarity) / 20.0;
            let d_rithva = (p.rithva_reseff - s.rithva_reseff) / 4.0;
            let (d_qual, w_qual) = if target_q >= 35.0 || p.l_q >= 35.0 {
                if target_is_minion {
                    ((p.l_q - target_q) / 8.0, 1.65)
                } else {
                    ((p.l_q - target_q) / 14.0, 0.90)
                }
            } else {
                (0.0, 0.0)
            };

            let mut dist2 = w_proj * d_proj * d_proj
                + w_res * d_res * d_res
                + w_life * d_life * d_life
                + w_es * d_es * d_es
                + 0.80 * d_chaos * d_chaos
                + 0.55 * d_ele * d_ele
                + 0.85 * d_rar * d_rar
                + 1.25 * d_rithva * d_rithva
                + w_qual * d_qual * d_qual;

            if target_is_minion {
                let d_min = (p.eff_minion_score - s.minion_score) / 44.0;
                let d_mcc = if s.minion_crit_chance > 0.0 || p.minion_crit_chance > 0.0 {
                    (p.minion_crit_chance - s.minion_crit_chance) / 7.5
                } else {
                    0.0
                };
                let d_mcd = if s.minion_crit_damage > 0.0 || p.minion_crit_damage > 0.0 {
                    (p.minion_crit_damage - s.minion_crit_damage) / 5.5
                } else {
                    0.0
                };
                let d_mdmg = if s.minion_dmg > 0.0 || p.minion_dmg > 0.0 {
                    (p.minion_dmg - s.minion_dmg) / 9.0
                } else {
                    0.0
                };
                let d_mspd = if s.minion_speed > 0.0 || p.minion_speed > 0.0 {
                    (p.minion_speed - s.minion_speed) / 2.5
                } else {
                    0.0
                };
                let d_mlife = if s.minion_life > 0.0 || p.minion_life > 0.0 {
                    (p.minion_life - s.minion_life) / 11.0
                } else {
                    0.0
                };
                let d_mcnt = if s_mcnt >= 2.0 || p.minion_mod_count >= 2.0 {
                    (p.minion_mod_count - s_mcnt) / 0.75
                } else {
                    0.0
                };
                let d_unset = if target_is_unset != p.is_unset {
                    1.0
                } else {
                    0.0
                };
                dist2 += 0.80 * d_min * d_min
                    + 1.35 * d_mcc * d_mcc
                    + 1.35 * d_mcd * d_mcd
                    + 1.10 * d_mdmg * d_mdmg
                    + 1.45 * d_mspd * d_mspd
                    + 0.65 * d_mlife * d_mlife
                    + 1.30 * d_mcnt * d_mcnt
                    + 0.85 * d_unset;
            }
            top.push(dist2, p.price_div, p.age_weight);
        }

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let wn = top.to_weighted(&mut weighted);
        if wn == 0 {
            return None;
        }
        cap_single_outlier_weights(&mut weighted[..wn]);

        let (mut q_fast, mut q_fair) =
            robust_weighted_quantiles_cfg(&weighted[..wn], true, slot_fair_quantile(SLOT_RING));

        // Craftability preservation for high-T1 open-affix Rings (e.g. 3-4 mod Amethyst Ring with
        // T1 Life + T1 ES + High Ele Res and open suffix/prefix for Desecrate/Exalt/Rithva).
        if !s.fractured && !s.crafted && s.open_affixes >= 1 && s.max_life >= 70.0 && s.flat_es >= 35.0
        {
            let craft_boost = 1.0 + 0.08 * (s.open_affixes.min(2) as f64);
            q_fast *= craft_boost;
            q_fair *= craft_boost;
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_ring_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = ring_base_tier_from_meta(meta);
        let is_minion = u8::from(s.minion_score >= 25.0);
        let is_rithva = u8::from(s.rithva_reseff > 0.0);
        let mk = |t: u8, m: u8, r: u8| StratumKey {
            base_tier: t,
            minion_skills: m,
            spirit_tier: r,
            ..Default::default()
        };

        // High-Quality / `Essence of the Breach` Q40-Q60% Rings (O(1) precomputed surface counts!):
        // - 60%-cap Breach Rings (`eff_quality >= 50` or `is_breach_ring && has_max_quality_20`):
        //   require >= 3 Q50+ or Breach+Essence-of-the-Breach comps (else clean OOD fallback!).
        // - 40%-cap Rings (`eff_quality >= 35`): require >= 3 Q35+ / Breach-Quality comps.
        let needs_q60 = meta.actual_quality >= 50
            || s.eff_quality >= 50
            || (meta.is_breach_ring && s.has_max_quality_20);
        if needs_q60 {
            let q60_comps = if is_minion == 1 {
                self.ring_q60_comps_minion
            } else {
                self.ring_q60_comps_all
            };
            if q60_comps < 3 {
                return None;
            }
        } else {
            let needs_q40 =
                meta.actual_quality >= 35 || s.eff_quality >= 35 || s.has_max_quality_20;
            if needs_q40 {
                let q40_comps = if is_minion == 1 {
                    self.ring_q40_comps_minion
                } else {
                    self.ring_q40_comps_all
                };
                if q40_comps < 3 {
                    return None;
                }
            }
        }

        // Rithva Bloodmark Rings (`Reservation Efficiency of Skills`) require >= 3 Rithva comps!
        if is_rithva == 1 {
            let r_key = [mk(bt, is_minion, 1), mk(0, is_minion, 1), mk(0, 0, 1)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?;
            return self.eval_ring_stratum(r_key, s, bt == 1);
        }

        // Minion Rings MUST ONLY price against populated Minion Ring strata (`n >= 3`)!
        if is_minion == 1 {
            let has_breach_speed_combo = s.minion_speed >= 6.0
                && s.minion_mod_count >= 3
                && (s.minion_dmg >= 18.0
                    || s.minion_crit_chance >= 30.0
                    || s.minion_crit_damage >= 20.0);
            // Dual-T1 Minion Crit (`>= 34%` Crit Chance AND `>= 24%` Crit Damage Bonus)
            // or Dual Minion Crit + Rarity/Minion Dmg rings MUST match a stratum with `>= 3`
            // real dual-T1 crit comps (falling back from sparse Breach/Unset strata into
            // `Standard Ring (Minion)` where `rg_minion_t1_crit` lives, and returning `None`
            // only if NO Minion Ring stratum has `>= 3` matching comps!).
            let has_dual_t1_crit =
                s.minion_crit_chance >= 34.0 && s.minion_crit_damage >= 24.0;
            let has_dual_t1_chase =
                has_dual_t1_crit && s.rarity >= 14.0 && s.minion_dmg >= 12.0;
            let has_dual_crit_chase = s.minion_crit_chance >= 30.0
                && s.minion_crit_damage >= 20.0
                && (s.rarity >= 14.0 || s.minion_dmg >= 14.0);
            let candidates = [mk(0, 1, 0), mk(bt, 1, 0), mk(2, 1, 0)];
            let m_key = candidates.into_iter().find(|k| {
                if !self.strata.get(k).is_some_and(|v| v.len() >= 3) {
                    return false;
                }
                let Some(&st) = self.stratum_stats.get(k) else {
                    return false;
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
            })?;
            if let Some(&st) = self.stratum_stats.get(&m_key)
                && (s.proj_es > st.max_proj + 70.0 || s.eff_res > st.max_res + 65.0)
            {
                return None;
            }
            return self.eval_ring_stratum(m_key, s, bt == 1);
        }

        let target_key = [mk(bt, 0, 0), mk(0, 0, 0), mk(2, 0, 0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_key) {
            if s.proj_es > st.max_proj + 35.0 || s.eff_res > st.max_res + 25.0 {
                return None;
            }
            // High-Rarity + Chaos Res Gold/Rarity Rings cannot price off 0-rarity resist-only strata.
            if ((s.rarity >= 28.0 && s.chaos_res >= 12.0) || s.rarity >= 34.0)
                && st.hi_rarity_comps < 3
            {
                return None;
            }
            // High-T1 Amethyst / Life + ES + High Res Rings (`05_ring`) MUST NOT collapse onto
            // 4ex Gold Rings (which have high Rarity and ~0 Life/ES)! Require >= 3 Life/ES comps.
            if s.max_life >= 70.0
                && s.flat_es >= 35.0
                && s.rarity < 15.0
                && st.life_es_comps < 3
            {
                return None;
            }
        }
        self.eval_ring_stratum(target_key, s, bt == 1)
    }

    /// Multi-dimensional Belt evaluation separating `chaos_res` cleanly from `ele_res` (so
    /// `Void Flux` converting Ele Res -> T1 Chaos Res gets true positive EV on Belt!), plus
    /// `charm_slots`, `Sevira` Bloodmark, and `Minion` Belt coverage — strictly zero heap alloc.
    pub(super) fn eval_belt_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let is_minion = u8::from(s.has_melee_splash || s.minion_score >= 25.0);
        let is_sevira = u8::from(s.has_sevira);
        let key = StratumKey {
            minion_skills: is_minion,
            spirit_tier: is_sevira,
            ..Default::default()
        };
        let eff_key = if self.belt_strata.contains_key(&key) {
            key
        } else if is_sevira == 1 {
            return None;
        } else {
            StratumKey {
                minion_skills: is_minion,
                spirit_tier: 0,
                ..Default::default()
            }
        };
        let pts = self.belt_strata.get(&eff_key)?;
        let st = self.stratum_stats.get(&eff_key).copied().unwrap_or_default();

        if (is_minion == 1 || is_sevira == 1) && pts.len() < 3 {
            return None;
        }
        // Only treat non-Minion, non-junk high-stat Belts as upper-OOD. On Minion Belts
        // (`bl_minion_life_aoe` = 1ex floor), never escape to stale GBDT just because `eff_res`
        // nudged above `st.max_res + 35`!
        let (q_proj, q_ele) = if is_minion == 1 {
            (s.proj_es.min(st.max_proj + 45.0), s.ele_res)
        } else {
            if s.proj_es > st.max_proj + 45.0 || s.eff_res > st.max_res + 35.0 {
                return None;
            }
            (s.proj_es, s.ele_res)
        };

        // If item has high explicit Chaos Res (`>= 15%`) and the Belt surface has `< 3` Chaos Res
        // comps (`l.chaos_res >= 12%`), signal None (GBDT fallback) rather than pricing off 0-Chaos belts!
        if is_minion == 0 && is_sevira == 0 && s.chaos_res >= 15.0 && st.belt_chaos_comps < 3 {
            return None;
        }

        let s_charm = s.charm_slots as f64;
        let mut top = TopK64::new();
        for p in pts {
            let d_proj = (p.proj_es - q_proj) / 45.0;
            // Tighter Ele Res bandwidth (`22%`) prevents a low-Ele-Res (`30–40%`) Belt from
            // matching `70%+ Ele Res + 18%+ Chaos Res` (`bl_life_res_chaos`, 2–3d) at full price!
            let d_ele = (p.ele_res - q_ele) / 22.0;
            // Tight Chaos Res bandwidth (`6.5%`) separates `0%` Chaos Res (`bl_life_res`) from
            // `18-27%` Chaos Res (`bl_life_res_chaos`) instead of collapsing them into `eff_res`!
            let d_chaos = (p.chaos_res - s.chaos_res) / 6.5;
            let d_charm = (p.charm_slots - s_charm) / 0.8;
            let d_min = if is_minion == 1 {
                (p.eff_minion_score - s.minion_score) / 35.0
            } else {
                0.0
            };
            let dist2 = 0.70 * d_proj * d_proj
                + 0.90 * d_ele * d_ele
                + 1.40 * d_chaos * d_chaos
                + 0.45 * d_charm * d_charm
                + 1.00 * d_min * d_min;
            top.push(dist2, p.price_div, p.age_weight);
        }

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let wn = top.to_weighted(&mut weighted);
        if wn == 0 {
            return None;
        }
        cap_single_outlier_weights(&mut weighted[..wn]);
        let (mut q_fast, mut q_fair) =
            robust_weighted_quantiles_cfg(&weighted[..wn], true, slot_fair_quantile(SLOT_BELT));
        // If a non-Minion, non-Sevira Belt has < 60% Ele Res, smoothly discount away from
        // `bl_life_res_chaos` (`>= 70% Ele Res + >= 18% Chaos Res`, 2–3d) so 1-res + 15% Chaos
        // belts cannot spoof triple-res endgame belts.
        if is_minion == 0 && is_sevira == 0 && s.ele_res < 60.0 && q_fair > 0.50 {
            let res_scale = ((s.ele_res + 10.0) / 70.0).clamp(0.20, 1.0).powf(1.5);
            q_fast *= res_scale;
            q_fair *= res_scale;
        }
        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_amulet_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Amulet);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let mk = |m: u8, sp: u8, me: u8, pr: u8, all: u8| StratumKey {
            minion_skills: m.min(4),
            spell_skills: sp.min(4),
            melee_skills: me.min(4),
            proj_skills: pr.min(4),
            all_skills: all.min(4),
            ..Default::default()
        };
        let mk0_rarity = StratumKey {
            base_tier: 1,
            ..Default::default()
        };
        let direct = mk(
            s.minion_skills,
            s.spell_skills,
            s.melee_skills,
            s.proj_skills,
            s.all_skills,
        );
        let max_skill = s
            .minion_skills
            .max(s.spell_skills)
            .max(s.melee_skills)
            .max(s.proj_skills)
            .max(s.all_skills);

        let eval_matching_plus3 = || -> Option<(f64, f64)> {
            let mut best: Option<(f64, f64)> = None;
            let candidates = [
                (s.all_skills >= 3, mk(0, 0, 0, 0, 3)),
                (s.minion_skills >= 3 || s.all_skills >= 3, mk(3, 0, 0, 0, 0)),
                (s.spell_skills >= 3 || s.all_skills >= 3, mk(0, 3, 0, 0, 0)),
                (s.melee_skills >= 3 || s.all_skills >= 3, mk(0, 0, 3, 0, 0)),
                (s.proj_skills >= 3 || s.all_skills >= 3, mk(0, 0, 0, 3, 0)),
            ];
            for (active, k3) in candidates {
                if active
                    && self.strata.get(&k3).is_some_and(|v| v.len() >= 3)
                    && let Some(v) = eval_k(k3)
                {
                    best = Some(match best {
                        Some((bf, bm)) if bm >= v.1 => (bf, bm),
                        _ => v,
                    });
                }
            }
            best
        };

        let (mut q_fast, mut q_fair) = if max_skill == 0 && s.rarity >= 30.0 {
            let k_use = if self.strata.get(&mk0_rarity).is_some_and(|v| v.len() >= 3) {
                mk0_rarity
            } else if s.chaos_res >= 12.0 || s.rarity >= 45.0 {
                // Genuine MF + Chaos Res chase Gold Amulet (e.g. Phoenix Medallion: 42% Rarity +
                // 42 Spirit + 20% Chaos Res) when rarity queries weren't fetched yet -> clean OOD.
                return None;
            } else if self.strata.get(&mk(0, 0, 0, 0, 0)).is_some_and(|v| v.len() >= 3) {
                // Non-Chaos-Res Rarity+Spirit Gold Amulet (e.g. Rift Beads, 1ex on live Trade2)
                // stays grounded in `mk(0)` instead of escaping to 7.6d GBDT!
                mk(0, 0, 0, 0, 0)
            } else {
                return None;
            };
            let max_res = self
                .stratum_stats
                .get(&k_use)
                .map(|st| st.max_res)
                .unwrap_or(s.eff_res);
            let clamped_res = s.eff_res.min(max_res + 35.0);
            self.eval_in_stratum_mf(k_use, s.proj_es, clamped_res, Some(&q_mf))?
        } else if max_skill == 0 {
            let k0 = mk(0, 0, 0, 0, 0);
            if !self.strata.get(&k0).is_some_and(|v| v.len() >= 3) {
                return None;
            }
            // A `+0 Skill` Amulet (e.g. Magic Solar Amulet + Greater Essence of the Mind) MUST
            // stay grounded in `mk(0,0,0,0,0)` rather than escaping to `3.67d` GBDT on `eff_res`!
            let max_res = self
                .stratum_stats
                .get(&k0)
                .map(|st| st.max_res)
                .unwrap_or(s.eff_res);
            let clamped_res = s.eff_res.min(max_res + 35.0);
            self.eval_in_stratum_mf(k0, s.proj_es, clamped_res, Some(&q_mf))?
        } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            let (mut df, mut dm) = eval_k(direct)?;
            // Monotonicity floor: a `+4` Skill Amulet never dips below its matching `+3` stratum
            // at identical Spirit and secondary stats.
            if max_skill >= 4
                && let Some((f3, m3)) = eval_matching_plus3()
                && dm < m3
            {
                dm = m3;
                df = df.max(f3);
            }
            (df, dm)
        } else if max_skill >= 3 {
            eval_matching_plus3()?
        } else {
            let ratio = self.empirical_stratum_ratio(direct, mk(0, 0, 0, 0, 0))?;
            eval_k(mk(0, 0, 0, 0, 0)).map(|(f, m)| (f * ratio, m * ratio))?
        };

        if max_skill >= 1
            && self
                .strata
                .get(&mk(0, 0, 0, 0, 0))
                .is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = eval_k(mk(0, 0, 0, 0, 0))
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }
}
