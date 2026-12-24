use std::ops::RangeInclusive;

const SCRAMBLE: u64 = 0x9E37_79B9_7F4A_7C15;
const ROUNDS_VARIABLE: &str = "RUSTLE_ROUNDS";

pub struct Random(u64);

impl Random {
    /// Starts a series of numbers, always the same one for a seed.
    ///
    /// # Arguments
    /// * `seed` - The seed, not 0.
    ///
    /// # Returns
    /// The series.
    pub fn new(seed: u64) -> Self {
        let mut random = Self(seed.wrapping_mul(SCRAMBLE));
        random.below(2);
        random
    }

    /// Gives a number under a limit.
    ///
    /// # Arguments
    /// * `limit` - The limit.
    ///
    /// # Returns
    /// The number.
    pub fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    /// Gives a number between two others.
    ///
    /// # Arguments
    /// * `numbers` - The lowest and the highest.
    ///
    /// # Returns
    /// The number.
    pub fn between(&mut self, numbers: RangeInclusive<u16>) -> u16 {
        let count = u64::from(numbers.end() - numbers.start()) + 1;
        numbers.start() + u16::try_from(self.below(count)).unwrap()
    }
}

/// Tells how often the tests with random numbers repeat, once unless `RUSTLE_ROUNDS` says more.
///
/// # Returns
/// The rounds.
pub fn rounds() -> u64 {
    std::env::var(ROUNDS_VARIABLE).map_or(1, |text| text.parse().unwrap())
}
