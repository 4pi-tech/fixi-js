//! Floating-point quantization: the dithering sequence and unquantizing
//! (FITS Standard 4.0 §10.2; cfitsio `fits_init_randoms`, `unquantize_i4r4`).

use std::sync::OnceLock;

pub(crate) const N_RANDOM: usize = 10_000;
/// Integer coding an exact 0.0 under SUBTRACTIVE_DITHER_2 (cfitsio ZERO_VALUE).
pub(crate) const ZERO_VALUE: i64 = -2_147_483_646;

/// The 10 000 uniform deviates, stored as `f32` exactly as cfitsio does, and
/// the final generator state (1043618065 when correct).
fn generate() -> (Vec<f32>, f64) {
    let a = 16807.0f64;
    let m = 2147483647.0f64;
    let mut seed = 1.0f64;
    let mut values = Vec::with_capacity(N_RANDOM);
    for _ in 0..N_RANDOM {
        let temp = a * seed;
        seed = temp - m * ((temp / m) as i32 as f64);
        values.push((seed / m) as f32);
    }
    (values, seed)
}

fn table() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| generate().0)
}

/// Position in the dithering sequence for one tile.
pub(crate) struct Dither {
    iseed: usize,
    next: usize,
}

impl Dither {
    /// `row` is the 1-based tile (table row) number, `zdither0` the
    /// `ZDITHER0` keyword (1 when absent).
    pub(crate) fn new(row: usize, zdither0: i64) -> Self {
        let iseed = (row as i64 - 1 + zdither0 - 1).rem_euclid(N_RANDOM as i64) as usize;
        Self {
            iseed,
            next: Self::start(iseed),
        }
    }

    fn start(iseed: usize) -> usize {
        (table()[iseed] * 500.0f32) as usize
    }

    /// The next deviate. Advances for every pixel, null or zero included,
    /// as cfitsio does.
    #[inline]
    pub(crate) fn next(&mut self) -> f64 {
        let r = table()[self.next] as f64;
        self.next += 1;
        if self.next == N_RANDOM {
            self.iseed += 1;
            if self.iseed == N_RANDOM {
                self.iseed = 0;
            }
            self.next = Self::start(self.iseed);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_matches_the_standard() {
        let (values, seed) = generate();
        assert_eq!(seed, 1043618065.0);
        assert_eq!(values.len(), N_RANDOM);
        assert!(values.iter().all(|&v| v > 0.0 && v < 1.0));
    }

    #[test]
    fn tile_seeds_wrap_and_advance() {
        // ZDITHER0 = 1, row 1 -> iseed 0.
        let mut d = Dither::new(1, 1);
        assert_eq!(d.iseed, 0);
        assert_eq!(d.next, (table()[0] * 500.0) as usize);
        let first = d.next();
        assert_eq!(first, table()[(table()[0] * 500.0) as usize] as f64);
        // Row 10000 with ZDITHER0 = 2 wraps to iseed 0.
        assert_eq!(Dither::new(10_000, 2).iseed, 0);
        // Walking past the end of the table moves to the next seed.
        let mut d = Dither::new(1, 1);
        for _ in 0..(N_RANDOM - d.next) {
            d.next();
        }
        assert_eq!(d.iseed, 1);
        assert_eq!(d.next, (table()[1] * 500.0) as usize);
    }
}
