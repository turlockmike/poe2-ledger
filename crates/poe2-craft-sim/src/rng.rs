//! Deterministic zero-dependency SplitMix64 + Xoshiro256++ PRNG for crafting simulations.

/// SplitMix64 generator used to expand a 64-bit seed into Xoshiro256++ state.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Create a new SplitMix64 generator from a 64-bit seed.
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Produce the next 64-bit pseudo-random value.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Fast, deterministic Xoshiro256++ PRNG seeded via [`SplitMix64`].
#[derive(Clone, Debug)]
pub struct SimRng {
    s: [u64; 4],
}

impl SimRng {
    /// Initialize a deterministic generator from any 64-bit seed.
    pub fn new(seed: u64) -> Self {
        let mut sm = SplitMix64::new(seed);
        let mut s = [sm.next_u64(), sm.next_u64(), sm.next_u64(), sm.next_u64()];
        if s == [0, 0, 0, 0] {
            s[0] = 1;
        }
        Self { s }
    }

    /// Generate the next 64-bit unsigned integer (Blackman & Vigna Xoshiro256++).
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = (self.s[0].wrapping_add(self.s[3]))
            .rotate_left(23)
            .wrapping_add(self.s[0]);

        let t = self.s[1] << 17;

        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];

        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);

        result
    }

    /// Generate a uniform `f64` in `[0.0, 1.0)` with full 53-bit significand precision.
    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    /// Generate an unbiased integer uniformly in `0..bound`. Returns `0` when `bound <= 1`.
    #[inline]
    pub fn next_usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        let b = bound as u64;
        let threshold = b.wrapping_neg() % b;
        loop {
            let r = self.next_u64();
            if r >= threshold {
                return (r % b) as usize;
            }
        }
    }

    /// Return `true` with probability `prob` (clamped safely for non-finite / out-of-range inputs).
    #[inline]
    pub fn chance(&mut self, prob: f64) -> bool {
        if !prob.is_finite() || prob <= 0.0 {
            return false;
        }
        if prob >= 1.0 {
            return true;
        }
        self.next_f64() < prob
    }

    /// Sample an index from `weights` proportionally to positive finite weights.
    /// Returns `None` if `weights` is empty or has no positive weight.
    pub fn choose_weighted(&mut self, weights: &[f64]) -> Option<usize> {
        let mut total = 0.0_f64;
        for &w in weights {
            if w.is_finite() && w > 0.0 {
                total += w;
            }
        }
        if !total.is_finite() || total <= 0.0 {
            return None;
        }

        let mut threshold = self.next_f64() * total;
        let mut last_positive = None;
        for (idx, &w) in weights.iter().enumerate() {
            if w.is_finite() && w > 0.0 {
                last_positive = Some(idx);
                if threshold < w {
                    return Some(idx);
                }
                threshold -= w;
            }
        }
        last_positive
    }
}
