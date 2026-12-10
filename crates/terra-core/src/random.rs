//! Xorwow generator with Kotlin-compatible seeding and sampling.
//!
//! This is not a general-purpose or cryptographic RNG. It exists to reproduce the
//! archived Kotlin generator exactly: seed expansion, the 64-word warm-up, word
//! mixing and the order in which callers draw values are a legacy parity
//! contract. Reordering draws, changing the warm-up or substituting another
//! generator changes every generated world and the legacy fixture comparison.
//!
//! The module is private to `terra-core`; callers use [`Random::boolean`],
//! [`Random::index`] and [`Random::range`].

/// Xorwow with Kotlin's seeded initialization and sampling convention.
///
/// Retains the draw order of saved legacy procedural seeds.
pub(crate) struct Random {
    history: [u32; 5],
    counter: u32,
}

impl Random {
    /// Initialise for a signed 32-bit seed, including Kotlin's 64-word warm-up.
    pub(crate) fn from_seed(seed: i32) -> Self {
        let high = (seed >> 31) as u32;
        let low = seed as u32;
        let mut random = Self {
            history: [low, high, 0, 0, !low],
            counter: (low << 10) ^ (high >> 4),
        };
        for _ in 0..64 {
            random.word();
        }
        random
    }

    /// Next 32-bit output word.
    ///
    /// Prefer the typed helpers; raw words expose the underlying stream.
    pub(crate) fn word(&mut self) -> u32 {
        let [x, y, z, w, v] = self.history;
        let shifted = x ^ (x >> 2);
        let next = shifted ^ shifted.wrapping_shl(1) ^ v ^ v.wrapping_shl(4);
        self.history = [y, z, w, v, next];
        self.counter = self.counter.wrapping_add(362_437);
        next.wrapping_add(self.counter)
    }

    fn bits(&mut self, count: u32) -> u32 {
        let value = self.word();
        if count == 0 { 0 } else { value >> (32 - count) }
    }

    /// One uniformly random bit.
    pub(crate) fn boolean(&mut self) -> bool {
        self.bits(1) != 0
    }

    /// Uniform integer in `[start, end)`.
    ///
    /// # Panics
    ///
    /// Panics if `end <= start` or the width exceeds `i32::MAX`.
    pub(crate) fn index(&mut self, start: u32, end: u32) -> u32 {
        let width = end - start;
        assert!(width > 0 && width <= i32::MAX as u32);
        if width.is_power_of_two() {
            return start + self.bits(width.trailing_zeros());
        }
        loop {
            let bits = self.bits(31);
            let sample = bits % width;
            if bits - sample + width - 1 <= i32::MAX as u32 {
                return start + sample;
            }
        }
    }

    /// Uniform float in `[from, to)`.
    ///
    /// Always draws two words (26 + 27 bits) to build a 53-bit sample, matching
    /// Kotlin's draw order. Never returns `to`.
    pub(crate) fn range(&mut self, from: f64, to: f64) -> f64 {
        let upper = u64::from(self.bits(26));
        let lower = u64::from(self.bits(27));
        let sample = ((upper << 27) | lower) as f64 / (1_u64 << 53) as f64;
        (from + sample * (to - from)).min(to.next_down())
    }
}
