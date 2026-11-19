//! Pixel decoding loops shared by FITS and XISF (spec 9).
//!
//! The sample type is dispatched once, outside the loop: each entry point
//! takes an iterator of raw values that the caller builds from
//! `chunks_exact` and `from_be_bytes` / `from_le_bytes`, so every loop is
//! monomorphised for its sample type. Output is written through `extend`
//! (one allocation, no per-pixel capacity check), and min / max / NaN count
//! are accumulated in the same pass without branches where possible.
//!
//! Output is bit-identical to the straightforward per-pixel version (kept
//! in the tests as the reference): physical value `BZERO + BSCALE * raw`
//! computed in f64, stored as f32, min / max over finite physical values.

/// Output element of the physical-value loops: `f32` (the default, what
/// JS9 receives) or `f64` (spec 3). Monomorphised, so the f32 loops are the
/// same code as before.
pub(crate) trait Out: Copy + Default {
    const NAN: Self;
    fn from_f64(v: f64) -> Self;
    fn from_f32(v: f32) -> Self;
    fn from_i64(v: i64) -> Self;
    fn from_i32(v: i32) -> Self;
    fn is_nan(self) -> bool;
}

impl Out for f32 {
    const NAN: Self = f32::NAN;
    #[inline(always)]
    fn from_f64(v: f64) -> Self {
        v as f32
    }
    #[inline(always)]
    fn from_f32(v: f32) -> Self {
        v
    }
    #[inline(always)]
    fn from_i64(v: i64) -> Self {
        v as f32
    }
    #[inline(always)]
    fn from_i32(v: i32) -> Self {
        v as f32
    }
    #[inline(always)]
    fn is_nan(self) -> bool {
        self.is_nan()
    }
}

impl Out for f64 {
    const NAN: Self = f64::NAN;
    #[inline(always)]
    fn from_f64(v: f64) -> Self {
        v
    }
    #[inline(always)]
    fn from_f32(v: f32) -> Self {
        v as f64
    }
    #[inline(always)]
    fn from_i64(v: i64) -> Self {
        v as f64
    }
    #[inline(always)]
    fn from_i32(v: i32) -> Self {
        v as f64
    }
    #[inline(always)]
    fn is_nan(self) -> bool {
        self.is_nan()
    }
}

/// How raw values become physical values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    /// `BSCALE = 1` and an integral `BZERO`, on integers of at most 32 bits:
    /// the physical value is an exact integer, so it is computed (and its
    /// min / max taken) in integers. `Offset(0)` is the identity.
    Offset(i64),
    /// `BZERO + BSCALE * raw`, in f64.
    Linear { zero: f64, scale: f64 },
}

impl Mode {
    /// `exact_ints`: raw values are integers of at most 32 bits, for which
    /// an integral offset is exact in both i64 and f64.
    pub(crate) fn new(zero: f64, scale: f64, exact_ints: bool) -> Mode {
        if exact_ints && scale == 1.0 && zero.fract() == 0.0 && zero.abs() <= (1u64 << 52) as f64 {
            Mode::Offset(zero as i64)
        } else {
            Mode::Linear { zero, scale }
        }
    }
}

/// Decoded pixels and their statistics.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pixels<E = f32> {
    pub(crate) data: Vec<E>,
    /// Over finite values; (0, 0) when empty, NaN when no value is finite.
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) nan_count: usize,
    pub(crate) blank_count: usize,
}

// Min / max over finite values.
//
// - Not `f64::min`: WebAssembly's native min propagates NaN, so the
//   NaN-ignoring `min` becomes a call into a software `fmin` per pixel.
// - Not a select either (which LLVM makes of a plain `if v < lo { lo = v }`):
//   it chains every pixel to the previous one, 3x slower natively.
// - A new extreme is rare, so a real branch to a cold function is almost
//   never taken and costs nothing. NaN fails the compare; the finiteness
//   test only runs on a candidate.
#[inline(always)]
fn track(lo: &mut f64, hi: &mut f64, v: f64) {
    if v < *lo {
        *lo = finite_or(v, *lo);
    }
    if v > *hi {
        *hi = finite_or(v, *hi);
    }
}

#[inline(always)]
fn track32(lo: &mut f32, hi: &mut f32, v: f32) {
    if v < *lo {
        *lo = finite_or32(v, *lo);
    }
    if v > *hi {
        *hi = finite_or32(v, *hi);
    }
}

// By value, not `&mut`: an address-taken accumulator would live in WASM
// linear memory for the whole loop.
#[cold]
#[inline(never)]
fn finite_or(v: f64, keep: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        keep
    }
}

#[cold]
#[inline(never)]
fn finite_or32(v: f32, keep: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        keep
    }
}

fn bounds(len: usize, lo: f64, hi: f64) -> (f64, f64) {
    if len == 0 {
        (0.0, 0.0)
    } else if lo > hi {
        (f64::NAN, f64::NAN)
    } else {
        (lo, hi)
    }
}

/// Big-endian i16 samples with an integral offset and no BLANK: the
/// common BITPIX = 16 case (BZERO 0 or 32768), in 32-bit integers. The sum
/// cannot overflow (`offset` fits in i32 with room for an i16), and i32 ->
/// f32 rounds exactly like the exact integer would.
pub(crate) fn i16_offset<E: Out>(raw: &[[u8; 2]], offset: i32) -> Pixels<E> {
    let len = raw.len();
    let mut data = vec![E::default(); len];
    let (mut lo, mut hi) = (i16::MAX, i16::MIN);
    for (out, &b) in data.iter_mut().zip(raw) {
        let r = i16::from_be_bytes(b);
        lo = lo.min(r);
        hi = hi.max(r);
        *out = E::from_i32(r as i32 + offset);
    }
    let (min, max) = bounds(
        len,
        (lo as i32 + offset) as f64,
        (hi as i32 + offset) as f64,
    );
    Pixels {
        data,
        min,
        max,
        nan_count: 0,
        blank_count: 0,
    }
}

/// Largest offset `i16_offset` takes.
pub(crate) const I16_OFFSET_LIMIT: i64 = i32::MAX as i64 - i16::MAX as i64 - 1;

/// Integer samples. A raw value equal to `blank` becomes NaN.
///
/// Every loop writes into a pre-sized output and keeps its accumulators in
/// locals: captured by reference in an `extend` closure, they went through
/// memory on every pixel and the f64 paths ran 2x slower than before.
pub(crate) fn integers<E: Out>(
    raw: impl Iterator<Item = i64>,
    len: usize,
    blank: Option<i64>,
    scaling: Mode,
) -> Pixels<E> {
    let mut data = vec![E::default(); len];
    match (scaling, blank) {
        (Mode::Offset(offset), None) => {
            let (mut lo, mut hi) = (i64::MAX, i64::MIN);
            for (out, r) in data.iter_mut().zip(raw) {
                let v = r + offset;
                lo = lo.min(v);
                hi = hi.max(v);
                *out = E::from_i64(v);
            }
            let (min, max) = bounds(len, lo as f64, hi as f64);
            Pixels {
                data,
                min,
                max,
                nan_count: 0,
                blank_count: 0,
            }
        }
        (Mode::Offset(offset), Some(blank)) => {
            let (mut lo, mut hi) = (i64::MAX, i64::MIN);
            let mut blanks = 0usize;
            for (out, r) in data.iter_mut().zip(raw) {
                if r == blank {
                    blanks += 1;
                    *out = E::NAN;
                } else {
                    let v = r + offset;
                    lo = lo.min(v);
                    hi = hi.max(v);
                    *out = E::from_i64(v);
                }
            }
            let (min, max) = bounds(len, lo as f64, hi as f64);
            Pixels {
                data,
                min,
                max,
                nan_count: blanks,
                blank_count: blanks,
            }
        }
        (Mode::Linear { zero, scale }, blank) => {
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut nans, mut blanks) = (0usize, 0usize);
            // With finite BZERO / BSCALE, an integer never scales to NaN
            // (only to +-inf on overflow): no per-pixel NaN test needed.
            let can_nan = !(zero.is_finite() && scale.is_finite());
            match blank {
                None if !can_nan => {
                    for (out, r) in data.iter_mut().zip(raw) {
                        let v = zero + scale * r as f64;
                        track(&mut lo, &mut hi, v);
                        *out = E::from_f64(v);
                    }
                }
                _ => {
                    for (out, r) in data.iter_mut().zip(raw) {
                        if Some(r) == blank {
                            blanks += 1;
                            nans += 1;
                            *out = E::NAN;
                            continue;
                        }
                        let v = zero + scale * r as f64;
                        let stored = E::from_f64(v);
                        nans += stored.is_nan() as usize;
                        track(&mut lo, &mut hi, v);
                        *out = stored;
                    }
                }
            }
            let (min, max) = bounds(len, lo, hi);
            Pixels {
                data,
                min,
                max,
                nan_count: nans,
                blank_count: blanks,
            }
        }
    }
}

/// Floating-point samples (f32 widened, or f64), scaled in f64 by
/// `linear = Some((BZERO, BSCALE))`, or taken as they are with `None`
/// (XISF, which has no scaling and keeps -0.0).
pub(crate) fn floats<E: Out>(
    raw: impl Iterator<Item = f64>,
    len: usize,
    linear: Option<(f64, f64)>,
) -> Pixels<E> {
    match linear {
        Some((zero, scale)) => floats_with(raw, len, |x| zero + scale * x),
        None => floats_with(raw, len, |x| x),
    }
}

#[inline(always)]
fn floats_with<E: Out>(
    raw: impl Iterator<Item = f64>,
    len: usize,
    physical: impl Fn(f64) -> f64,
) -> Pixels<E> {
    let mut data = vec![E::default(); len];
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut nans = 0usize;
    for (out, x) in data.iter_mut().zip(raw) {
        let v = physical(x);
        let stored = E::from_f64(v);
        nans += stored.is_nan() as usize;
        track(&mut lo, &mut hi, v);
        *out = stored;
    }
    let (min, max) = bounds(len, lo, hi);
    Pixels {
        data,
        min,
        max,
        nan_count: nans,
        blank_count: 0,
    }
}

/// f32 samples with no scaling: a byte swap. With `fits_identity`,
/// `x + 0.0` reproduces FITS's `0.0 + 1.0 * x` exactly (it turns -0.0 into
/// +0.0); XISF samples are taken as they are.
pub(crate) fn f32s<E: Out>(raw: impl Iterator<Item = f32>, len: usize, fits_identity: bool) -> Pixels<E> {
    if fits_identity {
        f32s_with(raw, len, |x| x + 0.0)
    } else {
        f32s_with(raw, len, |x| x)
    }
}

#[inline(always)]
fn f32s_with<E: Out>(
    raw: impl Iterator<Item = f32>,
    len: usize,
    physical: impl Fn(f32) -> f32,
) -> Pixels<E> {
    let mut data = vec![E::default(); len];
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut nans = 0usize;
    for (out, x) in data.iter_mut().zip(raw) {
        let v = physical(x);
        nans += v.is_nan() as usize;
        track32(&mut lo, &mut hi, v);
        *out = E::from_f32(v);
    }
    let (min, max) = bounds(len, lo as f64, hi as f64);
    Pixels {
        data,
        min,
        max,
        nan_count: nans,
        blank_count: 0,
    }
}

/// Stored values as they are ([`crate::OutputType::Native`]): no scaling,
/// `BLANK` left in place. Statistics over defined, finite values, as f64.
pub(crate) fn native<T: Copy>(
    raw: impl Iterator<Item = T>,
    len: usize,
    value: impl Fn(T) -> f64,
    is_blank: impl Fn(T) -> bool,
) -> Pixels<T> {
    let mut data = Vec::with_capacity(len);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut nans, mut blanks) = (0usize, 0usize);
    for x in raw {
        data.push(x);
        if is_blank(x) {
            blanks += 1;
            continue;
        }
        let v = value(x);
        nans += v.is_nan() as usize;
        track(&mut lo, &mut hi, v);
    }
    let (min, max) = bounds(len, lo, hi);
    Pixels {
        data,
        min,
        max,
        nan_count: nans,
        blank_count: blanks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The per-pixel decoder of fixi 0.8-0.11, kept as the reference.
    fn reference(raw: &[f64], is_int: bool, blank: Option<i64>, zero: f64, scale: f64) -> Pixels {
        let mut data = Vec::new();
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut nans, mut blanks) = (0, 0);
        for &r in raw {
            if is_int && blank == Some(r as i64) {
                blanks += 1;
                nans += 1;
                data.push(f32::NAN);
                continue;
            }
            let v = zero + scale * r;
            let stored = v as f32;
            if stored.is_nan() {
                nans += 1;
            } else if v.is_finite() {
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
            }
            data.push(stored);
        }
        let (min, max) = if raw.is_empty() {
            (0.0, 0.0)
        } else if min > max {
            (f64::NAN, f64::NAN)
        } else {
            (min, max)
        };
        Pixels {
            data,
            min,
            max,
            nan_count: nans,
            blank_count: blanks,
        }
    }

    /// The per-pixel XISF loop of fixi 0.8-0.11: no scaling.
    fn reference_unscaled(raw: &[f64]) -> Pixels {
        let mut data = Vec::new();
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut nans = 0;
        for &v in raw {
            let stored = v as f32;
            if stored.is_nan() {
                nans += 1;
            } else if v.is_finite() {
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
            }
            data.push(stored);
        }
        let (min, max) = if raw.is_empty() {
            (0.0, 0.0)
        } else if min > max {
            (f64::NAN, f64::NAN)
        } else {
            (min, max)
        };
        Pixels {
            data,
            min,
            max,
            nan_count: nans,
            blank_count: 0,
        }
    }

    fn same_f64(a: f64, b: f64) -> bool {
        (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
    }

    fn assert_same(got: &Pixels, want: &Pixels, what: &str) {
        assert_eq!(got.data.len(), want.data.len(), "{what}");
        for (i, (g, w)) in got.data.iter().zip(&want.data).enumerate() {
            assert!(
                (g.is_nan() && w.is_nan()) || g.to_bits() == w.to_bits(),
                "{what}: pixel {i}: {g} vs {w}"
            );
        }
        assert!(
            same_f64(got.min, want.min),
            "{what}: min {} vs {}",
            got.min,
            want.min
        );
        assert!(
            same_f64(got.max, want.max),
            "{what}: max {} vs {}",
            got.max,
            want.max
        );
        assert_eq!(got.nan_count, want.nan_count, "{what}: NaN count");
        assert_eq!(got.blank_count, want.blank_count, "{what}: blank count");
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn pick<T: Copy>(&mut self, items: &[T]) -> T {
            items[(self.next() % items.len() as u64) as usize]
        }
    }

    /// Random buffers for every BITPIX, random BZERO / BSCALE / BLANK:
    /// the new loops equal the reference bit for bit.
    #[test]
    fn matches_the_reference_decoder() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let scalings = [
            (0.0, 1.0),
            (32768.0, 1.0),
            (-128.0, 1.0),
            (2147483648.0, 1.0),
            (100.0, 0.5),
            (-3.25, 1.0),
            (1.5e3, 2.0e-3),
            (0.0, -1.0),
            (1e300, 1e10),
        ];
        for round in 0..400 {
            let bitpix = rng.pick(&[8, 16, 32, 64, -32, -64]);
            let len = (rng.next() % 300) as usize;
            let (zero, scale) = rng.pick(&scalings);
            let raw: Vec<f64> = (0..len)
                .map(|_| {
                    let r = rng.next();
                    match bitpix {
                        8 => (r as u8) as f64,
                        16 => (r as i16) as f64,
                        32 => (r as i32) as f64,
                        64 => (r as i64) as f64,
                        -32 => match r % 23 {
                            0 => f64::NAN,
                            1 => f64::INFINITY,
                            2 => -0.0,
                            _ => f32::from_bits(r as u32 & 0x7f7f_ffff | (r as u32 & 0x8000_0000))
                                as f64,
                        },
                        _ => match r % 23 {
                            0 => f64::NAN,
                            1 => f64::NEG_INFINITY,
                            2 => -0.0,
                            _ => (r as i64) as f64 / 1e9,
                        },
                    }
                })
                .collect();
            let what = format!("round {round}: BITPIX {bitpix}, BZERO {zero}, BSCALE {scale}");
            if bitpix > 0 {
                // BLANK: sometimes one of the values, sometimes absent.
                let blank = match rng.next() % 3 {
                    0 if len > 0 => Some(raw[(rng.next() as usize) % len] as i64),
                    1 => Some(-1),
                    _ => None,
                };
                let ints = raw.iter().map(|&r| r as i64);
                let mode = Mode::new(zero, scale, bitpix != 64);
                let got = integers::<f32>(ints.clone(), len, blank, mode);
                let want = reference(&raw, true, blank, zero, scale);
                assert_same(&got, &want, &what);
                // f64 output (spec 3): the physical value itself, same stats.
                let wide = integers::<f64>(ints, len, blank, mode);
                for (i, (&w, &r)) in wide.data.iter().zip(&raw).enumerate() {
                    let exact = if blank == Some(r as i64) { f64::NAN } else { zero + scale * (r as i64) as f64 };
                    assert!(same_f64(w, exact), "{what}: f64 pixel {i}: {w} vs {exact}");
                }
                assert!(same_f64(wide.min, want.min) && same_f64(wide.max, want.max), "{what}: f64 stats");
                assert_eq!((wide.nan_count, wide.blank_count), (want.nan_count, want.blank_count));
            } else {
                let got = floats::<f32>(raw.iter().copied(), len, Some((zero, scale)));
                assert_same(&got, &reference(&raw, false, None, zero, scale), &what);
                let wide = floats::<f64>(raw.iter().copied(), len, Some((zero, scale)));
                for (i, (&w, &x)) in wide.data.iter().zip(&raw).enumerate() {
                    assert!(same_f64(w, zero + scale * x), "{what}: f64 pixel {i}");
                }
                if bitpix == -32 && (zero, scale) == (0.0, 1.0) {
                    let got = f32s::<f32>(raw.iter().map(|&r| r as f32), len, true);
                    assert_same(&got, &reference(&raw, false, None, 0.0, 1.0), &what);
                }
                // XISF: no scaling at all, -0.0 kept.
                let got = floats::<f32>(raw.iter().copied(), len, None);
                assert_same(&got, &reference_unscaled(&raw), &what);
                if bitpix == -32 {
                    let got = f32s::<f32>(raw.iter().map(|&r| r as f32), len, false);
                    assert_same(&got, &reference_unscaled(&raw), &what);
                }
            }
        }
    }

    #[test]
    fn negative_zero_becomes_positive_as_before() {
        let got = f32s::<f32>([-0.0f32, 1.0].into_iter(), 2, true);
        assert_eq!(got.data[0].to_bits(), 0.0f32.to_bits());
        let got = floats::<f32>([-0.0f64].into_iter(), 1, Some((0.0, 1.0)));
        assert_eq!(got.data[0].to_bits(), 0.0f32.to_bits());
        // XISF keeps it.
        let got = f32s::<f32>([-0.0f32].into_iter(), 1, false);
        assert_eq!(got.data[0].to_bits(), (-0.0f32).to_bits());
    }

    #[test]
    fn offset_needs_exact_integers() {
        assert_eq!(Mode::new(32768.0, 1.0, true), Mode::Offset(32768));
        assert_eq!(Mode::new(0.0, 1.0, true), Mode::Offset(0));
        assert!(matches!(
            Mode::new(0.5, 1.0, true),
            Mode::Linear { .. }
        ));
        assert!(matches!(
            Mode::new(0.0, 2.0, true),
            Mode::Linear { .. }
        ));
        assert!(matches!(
            Mode::new(0.0, 1.0, false),
            Mode::Linear { .. }
        ));
    }
}
