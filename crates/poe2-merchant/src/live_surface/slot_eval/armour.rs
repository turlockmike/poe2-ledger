//! Per-slot zero-allocation live surface evaluators for Armour and Offhand slots:
//! Boots, Gloves (INT / STR / Hybrid), Helmet, Focus, and Body Armour.

#![forbid(unsafe_code)]

use super::{
    ExtractedStateStats, LiveSurfaceValuator, MF_DIM, StratumKey, SurfaceSlot, TopK64,
    body_base_tier_from_meta, cap_single_outlier_weights, extract_state_mf, is_upper_ood_stats,
    robust_weighted_quantiles_cfg, round_surface_div, slot_fair_quantile,
};
use poe2_craft_solver::state::{CraftState, ItemMeta, SLOT_FOCUS};

impl LiveSurfaceValuator {
    pub(super) fn eval_boots_state(
        &self,
        s: ExtractedStateStats,
        st: &CraftState,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let slot = self.surface_slot.unwrap_or(SurfaceSlot::BootsInt);
        let is_hybrid_boots = slot == SurfaceSlot::BootsDexInt;
        let q_mf = extract_state_mf(&s, slot);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let socks = s.eff_sockets.clamp(1, 2);
        let is_clean_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 82
            && socks >= 2;

        if s.ms_tier == 0 {
            if socks < 2 {
                return Some((0.01, 0.02));
            }
            if is_clean_base && self.clean_base_floor_div > 0.0 {
                let base_v = self.clean_base_floor_div;
                return Some((round_surface_div(base_v * 0.85), round_surface_div(base_v)));
            }
            let salvage = if s.fractured {
                self.clean_base_floor_div * 0.20
            } else {
                self.clean_base_floor_div * 0.35
            };
            return Some((round_surface_div(salvage * 0.80), round_surface_div(salvage)));
        }

        let direct_key = StratumKey {
            sockets: socks,
            ms_tier: s.ms_tier,
            has_horror: s.has_horror,
            ..Default::default()
        };
        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            eval_k(direct_key)?
        } else if socks < 2 {
            let s1_key = [s.ms_tier, 30u8, 35, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: 1,
                    ms_tier: mt,
                    has_horror: false,
                    ..Default::default()
                })
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 2));
            if let Some(fk) = s1_key {
                let (bf, bm) = eval_k(fk)?;
                let ms_scale = match (s.ms_tier, fk.ms_tier) {
                    (a, b) if a == b => 1.0,
                    (35, 30) => 1.60,
                    (30, 35) => 0.60,
                    (25, _) => 0.45,
                    _ => 1.0,
                };
                let hor_scale = if s.has_horror { 1.05 } else { 1.0 };
                (bf * ms_scale * hor_scale, bm * ms_scale * hor_scale)
            } else {
                let k2_nh = StratumKey {
                    sockets: 2,
                    ms_tier: s.ms_tier,
                    has_horror: false,
                    ..Default::default()
                };
                let k2_h = StratumKey {
                    sockets: 2,
                    ms_tier: s.ms_tier,
                    has_horror: true,
                    ..Default::default()
                };
                let (bf, bm) = eval_k(k2_nh).or_else(|| {
                    eval_k(k2_h).map(|(f, m)| {
                        (
                            f * self.horror_discount_ratio,
                            m * self.horror_discount_ratio,
                        )
                    })
                })?;
                (bf * 0.06, bm * 0.06)
            }
        } else if !s.has_horror {
            let horror_key = StratumKey {
                has_horror: true,
                ..direct_key
            };
            let (hf, hm) = eval_k(horror_key)?;
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else {
            let fallback_key = [35u8, 30, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: socks,
                    ms_tier: mt,
                    has_horror: true,
                    ..Default::default()
                })
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
            eval_k(fallback_key)?
        };

        if !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        if !s.has_horror {
            let horror_key = StratumKey {
                has_horror: true,
                ..direct_key
            };
            if let Some((_, hm)) = eval_k(horror_key) {
                let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.75);
                if q_fair > max_no_horror {
                    let scale = max_no_horror / q_fair.max(1e-6);
                    q_fair = max_no_horror;
                    q_fast *= scale;
                }
            }
        }

        if s.ms_tier < 35 {
            let top_key = StratumKey {
                ms_tier: 35,
                ..direct_key
            };
            let ref_35 = eval_k(top_key).or_else(|| {
                if !s.has_horror {
                    eval_k(StratumKey {
                        has_horror: true,
                        ..top_key
                    })
                    .map(|(f, m)| {
                        (
                            f * self.horror_discount_ratio,
                            m * self.horror_discount_ratio,
                        )
                    })
                } else {
                    None
                }
            });
            if let Some((_, m35)) = ref_35 {
                let cap_frac = if s.ms_tier >= 30 { 0.62 } else { 0.40 };
                let max_lower_ms = m35 * cap_frac;
                if q_fair > max_lower_ms {
                    let scale = max_lower_ms / q_fair.max(1e-6);
                    q_fair = max_lower_ms;
                    q_fast *= scale;
                }
            }
        }

        if s.has_horror {
            if is_hybrid_boots {
                // `eval_in_stratum_mf` already scales low-ES hybrid EV/ES boots smoothly; only
                // attenuate degenerate `< 35` ES rolls so valid Evasion/Life `35% MS` `2S` Horror
                // `Boots (DEX/INT)` are NEVER double-crushed!
                if s.proj_es < 35.0 {
                    let t = (s.proj_es / 35.0).clamp(0.35, 1.0);
                    q_fast *= t;
                    q_fair *= t;
                }
            } else if s.proj_es < 150.0 {
                let t = ((s.proj_es - 95.0) / 55.0).clamp(0.15, 1.0);
                let atten = t * t;
                q_fast *= atten;
                q_fair *= atten;
            }
            if socks < 2 {
                let nh_key = StratumKey {
                    has_horror: false,
                    ..direct_key
                };
                if let Some((_, nh_fair)) = eval_k(nh_key) {
                    let cap = nh_fair * 1.05;
                    if q_fair > cap {
                        let scale = cap / q_fair.max(1e-6);
                        q_fair = cap;
                        q_fast *= scale;
                    }
                }
            }
        }

        if is_clean_base && self.clean_base_floor_div > 0.0 {
            let _ = st.is_magic();
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        if q_fair <= 0.0 {
            return None;
        }
        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    /// STR / STR+DEX Gloves local kernel evaluation combining empirical multi-feature modeling
    /// (`StratumEmpiricalModel` over `max_life`, `flat_atk_dmg`, `atk_speed`, `ele_res`,
    /// `chaos_res`, `crit`, `rarity`) with explicit `atk_speed` handling on thin strata (`n < 8`).
    /// On `+2 Melee` attack gloves, AR/EV prefixes compete directly against Life and Flat Attack
    /// Damage, so the entire stratum (up to 64 nearest-in-AR comps) is kept visible with a soft
    /// AR bandwidth instead of slicing narrowly by `±18%` projected AR.
    fn eval_in_str_gloves_stratum(
        &self,
        key: StratumKey,
        proj_ar: f64,
        eff_res: f64,
        atk_speed: f64,
        query_mf: Option<&[f32; MF_DIM]>,
    ) -> Option<(f64, f64)> {
        let pts = self.strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let is_melee2 = key.melee_skills >= 2;
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&150.0);
        if !is_melee2 && min_es_anchor > 100.0 && proj_ar < min_es_anchor * 0.72 {
            return None;
        }
        let query_ar = if is_melee2 {
            proj_ar
        } else {
            proj_ar.max(min_es_anchor)
        };
        let pos = pts.partition_point(|p| p.proj_es < query_ar);

        let (lo, hi) = if is_melee2 {
            // On `+2 Melee` STR / STR+DEX gloves, top-end Life + Double/Triple-Flat gloves carry
            // lower AR/EV than budget gloves with an AR/EV prefix; keep the whole stratum in play.
            (0usize, pts.len())
        } else {
            let half_band = (query_ar * 0.18).max(65.0);
            let wide_band = (query_ar * 0.35).max(130.0);
            let mut lo = pos;
            while lo > 0 && query_ar - pts[lo - 1].proj_es <= half_band {
                lo -= 1;
            }
            let mut hi = pos;
            while hi < pts.len() && pts[hi].proj_es - query_ar <= half_band {
                hi += 1;
            }
            if hi - lo < 4 {
                while lo > 0 && query_ar - pts[lo - 1].proj_es <= wide_band {
                    lo -= 1;
                }
                while hi < pts.len() && pts[hi].proj_es - query_ar <= wide_band {
                    hi += 1;
                }
            }
            if hi - lo < 4 {
                lo = pos.saturating_sub(4);
                hi = (lo + 8).min(pts.len());
                if hi - lo < 8 {
                    lo = hi.saturating_sub(8);
                }
            }
            (lo, hi)
        };

        let (win_lo, win_hi) = if hi - lo > 64 {
            let rel_pos = pos.clamp(lo, hi);
            let mut w_lo = rel_pos.saturating_sub(32).max(lo);
            let w_hi = (w_lo + 64).min(hi);
            if w_hi - w_lo < 64 {
                w_lo = w_hi.saturating_sub(64).max(lo);
            }
            (w_lo, w_hi)
        } else {
            (lo, hi)
        };
        let slice = &pts[win_lo..win_hi];
        let slice_min_ar = slice.first().map(|p| p.proj_es).unwrap_or(query_ar);
        let slice_max_ar = slice.last().map(|p| p.proj_es).unwrap_or(query_ar);

        let mf_ctx = if let (Some(q), Some(model), Some(mf_all)) = (
            query_mf,
            self.stratum_mf_model.get(&key),
            self.stratum_mf.get(&key),
        ) {
            if model.n_samples >= 8
                && (model.active_mask & !1u16) != 0
                && mf_all.len() == pts.len()
                && (model.weight_sum_orth > 0.12 || model.beta_sum_orth > 0.03)
            {
                Some((q, model, &mf_all[win_lo..win_hi]))
            } else {
                None
            }
        } else {
            None
        };

        let (ar_bw, ar_w) = if is_melee2 {
            (160.0, 0.25)
        } else {
            (65.0, 1.0)
        };

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let mut pts_ar = [0.0f64; 64];
        let mut pts_res = [0.0f64; 64];
        let mut pts_as = [0.0f64; 64];
        let mut wn = 0usize;

        if let Some((q, model, mf_slice)) = mf_ctx {
            let orth_mask = model.active_mask & !1u16;
            let eff_res_w = if model.weight_sum_orth > 0.25 {
                1.05 * 0.35
            } else {
                1.05
            };
            let mf_covers_as = (orth_mask & (1u16 << 8)) != 0 && model.weights[8] > 0.25;
            let extra_as_w = if mf_covers_as { 0.0 } else { 0.90 };
            for (idx, p) in slice.iter().take(64).enumerate() {
                let l_as = self.surface.listings[p.listing_idx].atk_speed;
                let d_ar = (p.proj_es - query_ar) / ar_bw;
                let d_res = (p.eff_res - eff_res) / 34.0;
                let d_as = (l_as - atk_speed) / 6.0;
                let mp = &mf_slice[idx];
                let mut mf_dist2 = 0.0f64;
                let mut m = orth_mask;
                while m != 0 {
                    let j = m.trailing_zeros() as usize;
                    m &= m - 1;
                    let wj = model.weights[j] as f64;
                    if wj > 0.0 {
                        let dz = ((mp.feats[j] - q[j]) / model.scales[j]) as f64;
                        let dz_c = dz.clamp(-3.5, 3.5);
                        mf_dist2 += wj * dz_c * dz_c;
                    }
                }
                let dist2 = ar_w * d_ar * d_ar
                    + eff_res_w * d_res * d_res
                    + extra_as_w * d_as * d_as
                    + mf_dist2;
                let kernel_w = (-0.5 * dist2).exp().max(1e-4);
                let w = kernel_w * p.age_weight;
                weighted[wn] = (p.price_div, w);
                pts_ar[wn] = p.proj_es;
                pts_res[wn] = p.eff_res;
                pts_as[wn] = l_as;
                wn += 1;
            }
        } else {
            for p in slice.iter().take(64) {
                let l_as = self.surface.listings[p.listing_idx].atk_speed;
                let d_ar = (p.proj_es - query_ar) / ar_bw;
                let d_res = (p.eff_res - eff_res) / 34.0;
                let d_as = (l_as - atk_speed) / 6.0;
                let kernel_w =
                    (-0.5 * (ar_w * d_ar * d_ar + 1.05 * d_res * d_res + 0.90 * d_as * d_as))
                        .exp()
                        .max(1e-4);
                let w = kernel_w * p.age_weight;
                weighted[wn] = (p.price_div, w);
                pts_ar[wn] = p.proj_es;
                pts_res[wn] = p.eff_res;
                pts_as[wn] = l_as;
                wn += 1;
            }
        }

        // Prevent a single isolated overpriced comp in a sparse stratum from claiming >80% weight
        // and pushing real market comps below `w_floor`.
        cap_single_outlier_weights(&mut weighted[..wn]);
        let mut max_w = 0.0f64;
        for &(_, w) in &weighted[..wn] {
            if w > max_w {
                max_w = w;
            }
        }

        let w_floor = max_w * 0.05;
        let mut sum_w = 0.0f64;
        let mut mean_ar = 0.0f64;
        let mut mean_res = 0.0f64;
        let mut mean_as = 0.0f64;
        let mut mean_mf = [0.0f64; MF_DIM];
        let mut active = [(0.0f64, 0.0f64); 64];
        let mut an = 0usize;
        for i in 0..wn {
            let w = weighted[i].1;
            if w >= w_floor {
                sum_w += w;
                mean_ar += w * pts_ar[i];
                mean_res += w * pts_res[i];
                mean_as += w * pts_as[i];
                if let Some((_, model, mf_slice)) = mf_ctx {
                    let mp = &mf_slice[i];
                    let mut m = model.active_mask & !1u16;
                    while m != 0 {
                        let j = m.trailing_zeros() as usize;
                        m &= m - 1;
                        if model.betas[j] > 0.0 {
                            mean_mf[j] += w * (mp.feats[j] as f64);
                        }
                    }
                }
                if an < active.len() {
                    active[an] = weighted[i];
                    an += 1;
                }
            }
        }
        if sum_w > 0.0 {
            mean_ar /= sum_w;
            mean_res /= sum_w;
            mean_as /= sum_w;
            if let Some((_, model, _)) = mf_ctx {
                let mut m = model.active_mask & !1u16;
                while m != 0 {
                    let j = m.trailing_zeros() as usize;
                    m &= m - 1;
                    if model.betas[j] > 0.0 {
                        mean_mf[j] /= sum_w;
                    }
                }
            }
        }

        let fair_q = slot_fair_quantile(self.slot_id);
        let (mut q_fast, mut q_fair) = if an >= 2 {
            robust_weighted_quantiles_cfg(&active[..an], false, fair_q)
        } else {
            robust_weighted_quantiles_cfg(&weighted[..wn], true, fair_q)
        };

        let slope = *self.stratum_es_slope.get(&key).unwrap_or(&0.006);
        let d_ar = (query_ar - mean_ar).clamp(-80.0, 90.0);
        let inside_slice = query_ar >= slice_min_ar && query_ar <= slice_max_ar;
        let eff_slope = if inside_slice && d_ar < 0.0 {
            slope * 0.35
        } else {
            slope
        };
        let ar_mult = if is_melee2 {
            (eff_slope.min(0.0012) * d_ar).exp().clamp(0.90, 1.08)
        } else {
            (eff_slope.min(0.0030) * d_ar).exp().clamp(0.80, 1.15)
        };

        let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.0045)).min(0.0045);
        let res_delta = (eff_res - mean_res).clamp(-65.0, 65.0);
        let raw_res_mult = (r_slope * res_delta).exp().clamp(0.75, 1.18);

        let (res_mult, mf_mult, mf_covers_as_beta) = if let Some((q, model, _)) = mf_ctx
            && sum_w > 0.0
            && model.beta_sum_orth > 0.03
        {
            let mut mf_log_delta = 0.0f64;
            let mut m = model.active_mask & !1u16;
            while m != 0 {
                let j = m.trailing_zeros() as usize;
                m &= m - 1;
                let bj = model.betas[j] as f64;
                if bj > 0.0 {
                    let z_diff =
                        ((q[j] as f64 - mean_mf[j]) / (model.scales[j] as f64)).clamp(-2.5, 2.5);
                    mf_log_delta += bj * z_diff;
                }
            }
            let mf_m = mf_log_delta.clamp(-0.45, 0.45).exp();
            let damp_res = raw_res_mult.powf(0.45);
            (damp_res, mf_m, model.betas[8] > 0.02)
        } else {
            (raw_res_mult, 1.0, false)
        };

        // Explicit monotonic Attack Speed premium on STR / STR+DEX Gloves when not already
        // captured by empirical `model.betas[8]` (e.g. thin/synthetic strata `n < 8`), so
        // keeping T1 AS (15%) alongside +2 Melee + Horror strictly beats losing AS.
        let as_mult = if mf_covers_as_beta {
            1.0
        } else {
            let as_slope = if is_melee2 { 0.014 } else { 0.006 };
            let as_delta = (atk_speed - mean_as).clamp(-16.0, 20.0);
            (as_slope * as_delta).exp().clamp(0.80, 1.25)
        };

        let low_ar_mult = if !is_melee2 && proj_ar < min_es_anchor && min_es_anchor > 1.0 {
            let pow_decay = (proj_ar / min_es_anchor).clamp(0.20, 1.0).powf(2.0);
            let slope_decay = (slope.max(0.006) * (proj_ar - min_es_anchor))
                .exp()
                .clamp(0.15, 1.0);
            pow_decay.min(slope_decay)
        } else {
            1.0
        };

        let mult = ar_mult * res_mult * mf_mult * as_mult * low_ar_mult;
        q_fast *= mult;
        q_fair *= mult;

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_str_gloves_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let slot = self.surface_slot.unwrap_or(SurfaceSlot::GlovesStr);
        let q_mf = extract_state_mf(&s, slot);
        let eval_k = |k: StratumKey| {
            self.eval_in_str_gloves_stratum(k, s.proj_es, s.eff_res, s.atk_speed, Some(&q_mf))
        };
        let socks = s.eff_sockets.clamp(1, 2);
        let m = s.melee_skills.min(2);
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && socks >= 2;
        let mk = |sk: u8, ml: u8, hor: bool| StratumKey {
            sockets: sk,
            melee_skills: ml,
            has_horror: hor,
            ..Default::default()
        };

        let direct = mk(socks, m, s.has_horror);
        let direct_pair = if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            if let Some(&st) = self.stratum_stats.get(&direct)
                && is_upper_ood_stats(st, s.proj_es, s.eff_res, 350.0, 90.0)
            {
                return None;
            }
            eval_k(direct)
        } else {
            None
        };
        let pair = if direct_pair.is_some() {
            direct_pair
        } else if s.has_horror {
            // Check 2S Horror w/o melee split, or 2S +2 Melee w/o Horror using empirical ratio
            let alt_hor = mk(socks, 0, true);
            let alt_m = mk(socks, m, false);
            if self.strata.get(&alt_hor).is_some_and(|v| v.len() >= 3) {
                let mut base = eval_k(alt_hor)?;
                if m >= 2
                    && let Some(r) = self.empirical_stratum_ratio(mk(socks, 2, false), mk(socks, 0, false))
                {
                    base.0 *= r;
                    base.1 *= r;
                } else if m >= 2
                    && let Some(m2_val) = eval_k(alt_m)
                {
                    base.0 = base.0.max(m2_val.0);
                    base.1 = base.1.max(m2_val.1);
                }
                if let Some(&st) = self.stratum_stats.get(&alt_hor)
                    && is_upper_ood_stats(st, s.proj_es, s.eff_res, 350.0, 90.0)
                {
                    return None;
                }
                Some(base)
            } else if let Some(r) = self.empirical_stratum_ratio(direct, alt_m) {
                eval_k(alt_m).map(|(f, v)| (f * r, v * r))
            } else {
                None
            }
        } else {
            let alt_sk = if socks >= 2 { 1 } else { 2 };
            let alt = mk(alt_sk, m, false);
            if let Some(r) = self
                .empirical_stratum_ratio(direct, alt)
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 0, false), mk(alt_sk, 0, false)))
            {
                eval_k(alt).map(|(f, v)| (f * r, v * r))
            } else if m == 0 && self.strata.get(&mk(1, 0, false)).is_some_and(|v| v.len() >= 3) {
                eval_k(mk(1, 0, false))
            } else {
                None
            }
        };

        let (mut q_fast, mut q_fair) = match pair {
            Some(p) => p,
            None if is_clean_2s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        // Monotonicity floor: +2 Melee never drops below +0 Melee at same sockets & AR/suffixes.
        if m >= 2
            && let Some((f0, m0)) = eval_k(mk(socks, 0, s.has_horror))
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_gloves_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        if self.is_str_gloves() {
            return self.eval_str_gloves_state_opt(s, meta);
        }
        let slot = self.surface_slot.unwrap_or(SurfaceSlot::GlovesInt);
        let q_mf = extract_state_mf(&s, slot);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let socks = s.eff_sockets.clamp(1, 2);
        let m_lvl = if matches!(slot, SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt) {
            s.melee_skills.min(2)
        } else {
            0
        };
        let min_direct_pts = if m_lvl >= 2 { 3usize } else { 4usize };
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && socks >= 2;

        let direct_key = StratumKey {
            sockets: socks,
            melee_skills: m_lvl,
            has_horror: s.has_horror,
            ..Default::default()
        };
        let k1_nh = StratumKey {
            sockets: 1,
            has_horror: false,
            ..Default::default()
        };
        let k2_h = StratumKey {
            sockets: 2,
            melee_skills: m_lvl,
            has_horror: true,
            ..Default::default()
        };
        let k2_nh = StratumKey {
            sockets: 2,
            melee_skills: m_lvl,
            ..Default::default()
        };
        let k2_h_m0 = StratumKey {
            sockets: 2,
            has_horror: true,
            ..Default::default()
        };
        let k2_nh_m0 = StratumKey {
            sockets: 2,
            ..Default::default()
        };

        if socks == 1 {
            let eval_1s_nh = || -> Option<(f64, f64)> {
                if self.strata.get(&k1_nh).is_some_and(|v| v.len() >= 4) {
                    let st1 = self.stratum_stats.get(&k1_nh).copied().unwrap_or_default();
                    let ood_1s = s.proj_es > st1.max_proj + 20.0
                        || (s.proj_es >= 200.0 && s.eff_res > st1.max_res + 45.0);
                    if !ood_1s {
                        return eval_k(k1_nh);
                    }
                    if self.strata.get(&k2_nh).is_some_and(|v| v.len() >= 4) {
                        let max_es_2s = self
                            .stratum_stats
                            .get(&k2_nh)
                            .map(|st| st.max_proj)
                            .unwrap_or(0.0);
                        if s.proj_es <= max_es_2s + 25.0
                            && let Some((f2, m2)) = eval_k(k2_nh)
                        {
                            return Some((f2 * self.one_socket_ratio, m2 * self.one_socket_ratio));
                        }
                    }
                    return None;
                }
                if let Some((f2, m2)) = eval_k(k2_nh) {
                    Some((f2 * self.one_socket_ratio, m2 * self.one_socket_ratio))
                } else {
                    None
                }
            };

            let (mut q_fast, mut q_fair) = if s.has_horror
                && self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
            {
                let (mut hf, mut hm) = eval_k(direct_key)?;
                if let Some((_, nh_fair)) = eval_1s_nh() {
                    let cap = nh_fair * 1.05;
                    if hm > cap {
                        let scale = cap / hm.max(1e-6);
                        hm = cap;
                        hf *= scale;
                    }
                }
                (hf, hm)
            } else {
                eval_1s_nh()?
            };

            if s.has_horror {
                if self.is_hybrid_gloves() {
                    if s.proj_es < 100.0 {
                        let t = ((s.proj_es - 50.0) / 50.0).clamp(0.15, 1.0);
                        let atten = t * t;
                        q_fast *= atten;
                        q_fair *= atten;
                    }
                } else if s.proj_es < 220.0 {
                    let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
                    let atten = t * t;
                    q_fast *= atten;
                    q_fair *= atten;
                }
            }
            return Some((round_surface_div(q_fast), round_surface_div(q_fair)));
        }

        let (mut q_fast, mut q_fair) = if self
            .strata
            .get(&direct_key)
            .is_some_and(|v| v.len() >= min_direct_pts)
        {
            let (mut f, mut m) = eval_k(direct_key).unwrap_or((0.0, 0.0));
            // ES monotonicity guard on 2S Horror INT Gloves: a 326 ES glove with identical
            // suffixes must NEVER dip below a 280-295 ES glove due to 1-2 cheap dead-suffix
            // listings clustered near 325-331 ES (which otherwise made annulling T1 Hybrid ES
            // appear +EV!).
            if slot == SurfaceSlot::GlovesInt && s.has_horror && socks >= 2 && s.proj_es >= 260.0 {
                let mut q_mf_lo = q_mf;
                let lower_es = (s.proj_es - 35.0).max(240.0);
                q_mf_lo[0] = lower_es as f32;
                if let Some((f_lo, m_lo)) =
                    self.eval_in_stratum_mf(direct_key, lower_es, s.eff_res, Some(&q_mf_lo))
                    && m_lo > m
                {
                    m = m_lo;
                    f = f.max(f_lo);
                }
            }
            (f, m)
        } else if !s.has_horror {
            if self.strata.get(&k2_h).is_some_and(|v| v.len() >= min_direct_pts) {
                let (hf, hm) = eval_k(k2_h).unwrap_or((0.0, 0.0));
                (
                    hf * self.horror_discount_ratio,
                    hm * self.horror_discount_ratio,
                )
            } else if m_lvl >= 2 {
                eval_k(k2_nh_m0).unwrap_or((0.0, 0.0))
            } else {
                let (hf, hm) = eval_k(k2_h_m0).unwrap_or((0.0, 0.0));
                (
                    hf * self.horror_discount_ratio,
                    hm * self.horror_discount_ratio,
                )
            }
        } else if m_lvl >= 2 && self.strata.get(&k2_h_m0).is_some_and(|v| v.len() >= 3) {
            eval_k(k2_h_m0).unwrap_or((0.0, 0.0))
        } else {
            eval_k(k2_nh)
                .or_else(|| eval_k(k2_nh_m0))
                .unwrap_or((0.0, 0.0))
        };

        // Monotonicity floor for +2 Melee on hybrid EV/ES gloves: never drop below +0 Melee.
        if m_lvl >= 2 {
            let m0_key = StratumKey {
                sockets: socks,
                has_horror: s.has_horror,
                ..Default::default()
            };
            if let Some((f0, m0)) = eval_k(m0_key)
                && q_fair < m0
            {
                q_fair = m0;
                q_fast = q_fast.max(f0);
            }
        }

        if s.has_horror && m_lvl == 0 {
            if self.is_hybrid_gloves() {
                if s.proj_es < 100.0 {
                    let t = ((s.proj_es - 50.0) / 50.0).clamp(0.15, 1.0);
                    let atten = t * t;
                    q_fast *= atten;
                    q_fair *= atten;
                }
            } else if s.proj_es < 220.0 {
                let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
                let atten = t * t;
                q_fast *= atten;
                q_fair *= atten;
            }
        }

        if !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        if !s.has_horror
            && self.strata.get(&k2_h).is_some_and(|v| v.len() >= min_direct_pts)
            && let Some((_, hm)) = eval_k(k2_h)
        {
            let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.70);
            if q_fair > max_no_horror {
                let scale = max_no_horror / q_fair.max(1e-6);
                q_fair = max_no_horror;
                q_fast *= scale;
            }
        }

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_helmet_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::HelmetInt);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && s.eff_sockets >= 2;
        let socks = s.eff_sockets.clamp(1, 2);
        let alt_sk = if socks >= 2 { 1 } else { 2 };
        let m = s.minion_skills.min(2);
        let mk = |sk: u8, min_lvl: u8| StratumKey {
            sockets: sk,
            minion_skills: min_lvl,
            ..Default::default()
        };
        let eval_for_m = |min_lvl: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, min_lvl);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return eval_k(direct);
            }
            let alt = mk(alt_sk, min_lvl);
            if self.strata.get(&alt).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(mk(socks, 0), mk(alt_sk, 0))
                    .or_else(|| self.empirical_stratum_ratio(mk(socks, 2), mk(alt_sk, 2)))
                && let Some((f, v)) = eval_k(alt)
            {
                return Some((f * ratio, v * ratio));
            }
            None
        };

        let direct_m_populated = self.strata.get(&mk(socks, m)).is_some_and(|v| v.len() >= 3);
        let pair_opt = if m == 0 {
            eval_for_m(0)
        } else if direct_m_populated {
            eval_for_m(m)
        } else if m == 1 {
            // `+1 Minion Skills` on Helmet (`Essence of Hysteria` / T2) commands near-zero premium
            // over `+0 Minion` because endgame Summoner Helmets demand `+2 Minion Skills`. Ground
            // `m == 1` strictly near `m == 0` (`<= 1.20 * m0`, capped at `m0 + 0.15d` and strictly
            // `< m2`) so it NEVER blends with `+2 Minion` AND NEVER escapes to `3.09d` GBDT!
            let base0 = eval_for_m(0);
            let top2 = eval_for_m(2);
            match (base0, top2) {
                (Some((f0, v0)), Some((_, v2))) => {
                    let v1 = (v0 * 1.20).min(v0 + 0.15).min(v2 * 0.50).max(v0);
                    let f1 = (f0 * 1.20).min(v1).max(f0);
                    Some((f1, v1))
                }
                (Some((f0, v0)), None) => {
                    let v1 = (v0 * 1.20).min(v0 + 0.15);
                    Some(((f0 * 1.20).min(v1), v1))
                }
                (None, Some((f2, v2))) => Some(((f2 * 0.10).min(0.15), (v2 * 0.15).min(0.20))),
                (None, None) => None,
            }
        } else {
            eval_for_m(m).or_else(|| {
                let ratio = self
                    .empirical_stratum_ratio(mk(socks, m), mk(socks, 0))
                    .or_else(|| self.empirical_stratum_ratio(mk(alt_sk, m), mk(alt_sk, 0)))?;
                eval_for_m(0).map(|(f, v)| (f * ratio, v * ratio))
            })
        };

        let (mut q_fast, mut q_fair) = match pair_opt {
            Some(pair) => pair,
            None if m == 0 && is_clean_2s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_focus_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::Focus);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let mk_e = |m: u8, sp: u8, eldra: bool| StratumKey {
            minion_skills: m.min(2),
            spell_skills: sp.min(2),
            has_eldra: eldra,
            ..Default::default()
        };
        let mk = |m: u8, sp: u8| mk_e(m, sp, false);
        let direct = mk(s.minion_skills, s.spell_skills);
        let direct_eldra = mk_e(s.minion_skills, s.spell_skills, true);
        let is_caster_focus = s.minion_skills == 0
            && (s.cast_speed >= 16.0
                || s.spell_crit_chance >= 50.0
                || s.spell_crit_damage >= 25.0
                || s.crit_score >= 55.0);

        if s.has_eldra_focus {
            // Check exact Eldra stratum first (e.g. `f_eldra_es300` -> `mk_e(0, 0, true)`),
            // and floor against the non-Eldra skill stratum so `+1 Minion + Eldra` never
            // undervalues relative to `+1 Minion`!
            let eldra_k = if self.strata.get(&direct_eldra).is_some_and(|v| v.len() >= 3) {
                Some(direct_eldra)
            } else if self.strata.get(&mk_e(0, 0, true)).is_some_and(|v| v.len() >= 3) {
                Some(mk_e(0, 0, true))
            } else {
                None
            };
            if let Some(ek) = eldra_k
                && let Some((ef, em)) = eval_k(ek)
            {
                let base_opt = if s.minion_skills > 0 || s.spell_skills > 0 {
                    eval_k(direct)
                } else {
                    None
                };
                let (qf, qm) = match base_opt {
                    Some((bf, bm)) => (ef.max(bf), em.max(bm)),
                    None => (ef, em),
                };
                return Some((round_surface_div(qf), round_surface_div(qm)));
            }
        }

        if s.minion_skills == 0
            && s.spell_skills == 0
            && let Some(pts) = self.strata.get(&direct)
        {
            let max_es = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            if s.proj_es > max_es + 30.0 {
                return None;
            }
        }

        // Guard high-caster-suffix Focuses (e.g. 455 ES + T1 Cast Speed + T1 Spell Crit) from
        // collapsing onto dead-suffix 1c `f_es400_noskill` comps when the surface lacks real
        // Cast Speed / Spell Crit comps! Only delegate to OOD when ES is genuinely endgame (>= 380).
        if is_caster_focus
            && let Some(pts) = self.strata.get(&direct)
        {
            let st_dir = self.stratum_stats.get(&direct).copied().unwrap_or_default();
            let caster_comps = st_dir.focus_caster_comps;
            if caster_comps < 3 && s.proj_es >= 380.0 && s.eff_res > st_dir.max_res + 25.0 {
                return None;
            }
            if caster_comps >= 3 {
                // Evaluate strictly against caster comps (`cast_speed` / `spell_crit_*`) across
                // the ENTIRE stratum using `TopK64` (never truncating at the first 64 lowest-ES
                // comps!) and cap single-outlier weights before computing quantiles.
                let mut top = TopK64::new();
                for p in pts {
                    let l = &self.surface.listings[p.listing_idx];
                    let is_caster_listing = l.cast_speed >= 12.0
                        || l.spell_crit_chance >= 35.0
                        || l.spell_crit_damage >= 18.0
                        || l.crit_score >= 40.0;
                    if !is_caster_listing {
                        continue;
                    }
                    let d_es = (p.proj_es - s.proj_es) / 34.0;
                    let d_res = (p.eff_res - s.eff_res) / 22.0;
                    let d_cast = (l.cast_speed - s.cast_speed) / 8.0;
                    let l_crit = l.spell_crit_chance.max(l.crit_score);
                    let s_crit = s.spell_crit_chance.max(s.crit_score);
                    let d_crit = (l_crit - s_crit) / 30.0;
                    let dist2 = d_es * d_es
                        + 1.1 * d_res * d_res
                        + 0.9 * d_cast * d_cast
                        + 0.7 * d_crit * d_crit;
                    top.push(dist2, p.price_div, p.age_weight);
                }
                let mut weighted = [(0.0f64, 0.0f64); 64];
                let wn = top.to_weighted(&mut weighted);
                if wn >= 3 {
                    cap_single_outlier_weights(&mut weighted[..wn]);
                    let (q_fast, q_fair) = robust_weighted_quantiles_cfg(
                        &weighted[..wn],
                        true,
                        slot_fair_quantile(SLOT_FOCUS),
                    );
                    if q_fair > 0.0 {
                        return Some((round_surface_div(q_fast), round_surface_div(q_fair)));
                    }
                }
            }
        }

        let res = if self.strata.get(&direct).is_some_and(|v| v.len() >= 4) {
            eval_k(direct)
        } else if s.minion_skills >= 2 {
            let ref_k = if self
                .strata
                .get(&mk(1, s.spell_skills))
                .is_some_and(|v| v.len() >= 3)
            {
                mk(1, s.spell_skills)
            } else {
                mk(1, 0)
            };
            let ratio = self.empirical_stratum_ratio(direct, ref_k)?;
            eval_k(ref_k).map(|(f, m)| (f * ratio, m * ratio))
        } else if s.spell_skills >= 2 {
            let ref_k = if self
                .strata
                .get(&mk(s.minion_skills, 1))
                .is_some_and(|v| v.len() >= 3)
            {
                mk(s.minion_skills, 1)
            } else {
                mk(0, 1)
            };
            let ratio = self.empirical_stratum_ratio(direct, ref_k)?;
            eval_k(ref_k).map(|(f, m)| (f * ratio, m * ratio))
        } else if s.minion_skills >= 1 && s.spell_skills >= 1 {
            match (eval_k(mk(1, 0)), eval_k(mk(0, 1))) {
                (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.max(b.1))),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        } else if let Some(v) = eval_k(direct) {
            Some(v)
        } else {
            eval_k(mk(0, 0))
        };

        res.map(|(q_fast, q_fair)| (round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_shield_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let slot = self.surface_slot.unwrap_or(SurfaceSlot::TowerShield);
        let q_mf = extract_state_mf(&s, slot);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let socks = s.eff_sockets.clamp(1, 2);
        let alt_sk = if socks >= 2 { 1 } else { 2 };
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && socks >= 2;
        let mk = |sk: u8, eldra: bool| StratumKey {
            sockets: sk,
            has_eldra: eldra,
            ..Default::default()
        };

        let eval_non_eldra = || -> Option<(f64, f64)> {
            let direct = mk(socks, false);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return eval_k(direct);
            }
            let alt = mk(alt_sk, false);
            if self.strata.get(&alt).is_some_and(|v| v.len() >= 3) {
                let ratio = self
                    .empirical_stratum_ratio(direct, alt)
                    .unwrap_or(if socks >= 2 { 1.15 } else { 0.75 });
                return eval_k(alt).map(|(f, m)| (f * ratio, m * ratio));
            }
            eval_k(direct).or_else(|| eval_k(alt))
        };

        let pair_opt = if s.has_eldra_shield {
            let direct_e = mk(socks, true);
            let alt_e = mk(alt_sk, true);
            let eldra_opt = if self.strata.get(&direct_e).is_some_and(|v| v.len() >= 3) {
                eval_k(direct_e)
            } else if self.strata.get(&alt_e).is_some_and(|v| v.len() >= 3) {
                let ratio = self
                    .empirical_stratum_ratio(mk(socks, false), mk(alt_sk, false))
                    .unwrap_or(1.0);
                eval_k(alt_e).map(|(f, m)| (f * ratio, m * ratio))
            } else {
                eval_k(direct_e).or_else(|| eval_k(alt_e))
            };
            match (eldra_opt, eval_non_eldra()) {
                (Some((ef, em)), Some((bf, bm))) => Some((ef.max(bf), em.max(bm))),
                (Some(e), None) => Some(e),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        } else {
            eval_non_eldra()
        };

        let (mut q_fast, mut q_fair) = match pair_opt {
            Some(p) => p,
            None if is_clean_2s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    pub(super) fn eval_body_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let q_mf = extract_state_mf(&s, SurfaceSlot::BodyArmourInt);
        let eval_k = |k: StratumKey| self.eval_in_stratum_mf(k, s.proj_es, s.eff_res, Some(&q_mf));
        let socks = s.eff_sockets.clamp(2, 3);
        let b_tier = body_base_tier_from_meta(meta);
        let alt_bt = if b_tier >= 2 { 1 } else { 2 };
        let alt_sk = if socks >= 3 { 2 } else { 3 };
        let is_clean_3s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 79
            && s.eff_sockets >= 3
            && meta.actual_quality >= 25
            && b_tier >= 2;
        let mk = |sk: u8, bt: u8, st_tier: u8| StratumKey {
            sockets: sk,
            spirit_tier: st_tier,
            base_tier: bt,
            ..Default::default()
        };
        let eval_for_sp = |st_tier: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, b_tier, st_tier);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return eval_k(direct);
            }
            let alt_bt_k = mk(socks, alt_bt, st_tier);
            if self.strata.get(&alt_bt_k).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(
                        mk(alt_sk, b_tier, st_tier),
                        mk(alt_sk, alt_bt, st_tier),
                    )
                    .or_else(|| {
                        self.empirical_stratum_ratio(mk(alt_sk, b_tier, 0), mk(alt_sk, alt_bt, 0))
                    })
                && let Some((f, m)) = eval_k(alt_bt_k)
            {
                return Some((f * ratio, m * ratio));
            }
            let alt_sk_k = mk(alt_sk, b_tier, st_tier);
            if self.strata.get(&alt_sk_k).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(
                        mk(socks, alt_bt, st_tier),
                        mk(alt_sk, alt_bt, st_tier),
                    )
                    .or_else(|| {
                        self.empirical_stratum_ratio(mk(socks, b_tier, 0), mk(alt_sk, b_tier, 0))
                    })
                && let Some((f, m)) = eval_k(alt_sk_k)
            {
                return Some((f * ratio, m * ratio));
            }
            None
        };

        let direct_sp_populated = self
            .strata
            .get(&mk(socks, b_tier, s.spirit_tier))
            .is_some_and(|v| v.len() >= 3);
        let pair_opt = if direct_sp_populated {
            eval_for_sp(s.spirit_tier)
        } else if s.spirit_tier == 2 {
            eval_for_sp(2).or_else(|| {
                let ratio = self
                    .empirical_stratum_ratio(mk(socks, b_tier, 2), mk(socks, b_tier, 1))
                    .or_else(|| {
                        self.empirical_stratum_ratio(mk(socks, b_tier, 2), mk(socks, b_tier, 0))
                    })?;
                eval_for_sp(1)
                    .or_else(|| eval_for_sp(0))
                    .map(|(f, m)| (f * ratio, m * ratio))
            })
        } else if s.spirit_tier == 1 {
            eval_for_sp(1)
                .or_else(|| {
                    let ratio =
                        self.empirical_stratum_ratio(mk(socks, b_tier, 1), mk(socks, b_tier, 2))?;
                    eval_for_sp(2).map(|(f, m)| (f * ratio, m * ratio))
                })
                .or_else(|| eval_for_sp(0))
        } else {
            eval_for_sp(0)
        };

        let mut pair = match pair_opt {
            Some(p) => p,
            None if s.spirit_tier == 0 && is_clean_3s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_3s_base && self.clean_base_floor_div > 0.0 {
            pair.1 = pair.1.max(self.clean_base_floor_div);
            pair.0 = pair.0.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(pair.0), round_surface_div(pair.1)))
    }
}
