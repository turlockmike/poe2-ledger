//! Which held mods an orb can remove. The advisor and `describe_orb_move` both ask this.

use super::*;

/// Select the indices of all candidate modifiers targeted for removal by `sel` (uniformly chosen).
/// Also returns the minimum `ilvl` when `sel` is `LowestIlvl` (else `0`).
pub fn select_remove_indices(st: &CraftState, sel: RemoveSelector) -> ([usize; 6], usize, u8) {
    let mut idxs = [0usize; 6];
    let mut cnt = 0usize;
    match sel {
        RemoveSelector::AnyUnfrac(side_f) => {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0 && side_f.matches(mod_side(m)) {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, 0)
        }
        RemoveSelector::LowestIlvl(side_f) => {
            // Unrevealed Forgemark/Bloodmark veils (`FLG_FM_VEILED`) are NOT fractured yet and do NOT
            // shield or shift `Omen of Whittling` targeting.
            // If an unfractured candidate has `mod_ilvl == 0`:
            // - With `FLG_CRAFTED`, treat its effective ilvl as `1` (Essence/Crafted Whittle-magnet).
            // - Without `FLG_CRAFTED`, its true ilvl is unknown — bail conservatively (`cnt = 0, lo_i = 0`)
            //   so Whittling never claims deterministic targeting by silently skipping an unmapped mod.
            let skip_mask = FLG_FRAC | FLG_VEILED;
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & skip_mask) != 0 || !side_f.matches(mod_side(m)) {
                    continue;
                }
                let raw_il = mod_ilvl(m);
                let eff_il = if raw_il == 0 {
                    if (mod_flags(m) & FLG_CRAFTED) != 0 {
                        1u8
                    } else {
                        return (idxs, 0, 0);
                    }
                } else {
                    raw_il
                };
                if eff_il < lo_i {
                    lo_i = eff_il;
                }
            }
            if lo_i == 255 {
                return (idxs, 0, 255);
            }
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & skip_mask) != 0 || !side_f.matches(mod_side(m)) {
                    continue;
                }
                let raw_il = mod_ilvl(m);
                let eff_il = if raw_il == 0 { 1u8 } else { raw_il };
                if eff_il == lo_i {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, lo_i)
        }
        RemoveSelector::Desecrated => {
            for i in 0..(st.len as usize) {
                let f = mod_flags(st.mods[i]);
                if (f & (FLG_DESEC | FLG_VEILED)) != 0 && (f & FLG_FRAC) == 0 {
                    idxs[cnt] = i;
                    cnt += 1;
                    break;
                }
            }
            (idxs, cnt, 0)
        }
        RemoveSelector::ExplicitEleRes => {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let mf = mod_flags(m);
                let f = mod_fam(m);
                if (mf & (FLG_FRAC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0
                    && matches!(f, FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1)
                {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, 0)
        }
    }
}
