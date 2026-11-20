//! Colour filter arrays (Bayer mosaics): detection and debayering (spec 10).
//!
//! A raw one-shot-colour frame is a 2-D image where each pixel sits behind a
//! red, green or blue filter, in a repeating 2 x 2 pattern. The pattern names
//! the filters of the cell starting at the first stored pixel, read along the
//! first axis then the second (`RGGB`: (0,0)=R, (1,0)=G, (0,1)=G, (1,1)=B),
//! shifted by `XBAYROFF` / `YBAYROFF`. `ROWORDER` is reported, never applied:
//! fixi does not reorder rows, so the pattern describes the rows as stored.

use std::fmt;
use std::str::FromStr;

use crate::error::{Error, Warning};
use crate::header::{Header, Value};
use crate::image::{Image, PixelData};
use crate::region::update_wcs;

/// A colour channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum Channel {
    /// Red.
    R = 0,
    /// Green.
    G = 1,
    /// Blue.
    B = 2,
}

/// A 2 x 2 Bayer pattern, named from the first pixel of the cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum CfaPattern {
    /// R G / G B.
    Rggb,
    /// B G / G R.
    Bggr,
    /// G R / B G.
    Grbg,
    /// G B / R G.
    Gbrg,
}

const PATTERNS: [CfaPattern; 4] = [CfaPattern::Rggb, CfaPattern::Bggr, CfaPattern::Grbg, CfaPattern::Gbrg];

impl CfaPattern {
    /// Filters of the cell, in the order (0,0), (1,0), (0,1), (1,1).
    pub fn cell(self) -> [Channel; 4] {
        use Channel::*;
        match self {
            CfaPattern::Rggb => [R, G, G, B],
            CfaPattern::Bggr => [B, G, G, R],
            CfaPattern::Grbg => [G, R, B, G],
            CfaPattern::Gbrg => [G, B, R, G],
        }
    }

    /// The four-letter name, e.g. `"RGGB"`.
    pub fn as_str(self) -> &'static str {
        match self {
            CfaPattern::Rggb => "RGGB",
            CfaPattern::Bggr => "BGGR",
            CfaPattern::Grbg => "GRBG",
            CfaPattern::Gbrg => "GBRG",
        }
    }

    /// The pattern seen from pixel (dx, dy) of this one.
    pub fn shifted(self, dx: usize, dy: usize) -> CfaPattern {
        let cell = self.cell();
        let at = |x: usize, y: usize| cell[(x % 2) + 2 * (y % 2)];
        let wanted = [at(dx, dy), at(dx + 1, dy), at(dx, dy + 1), at(dx + 1, dy + 1)];
        // Shifting a Bayer cell always gives a Bayer cell.
        PATTERNS.into_iter().find(|p| p.cell() == wanted).unwrap_or(self)
    }
}

impl fmt::Display for CfaPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CfaPattern {
    type Err = Error;

    /// Case-insensitive, surrounding spaces ignored.
    fn from_str(s: &str) -> Result<Self, Error> {
        let name = s.trim().to_ascii_uppercase();
        PATTERNS
            .into_iter()
            .find(|p| p.as_str() == name)
            .ok_or_else(|| Error::InvalidArgument(format!("unsupported CFA pattern '{}' (RGGB, BGGR, GRBG, GBRG)", s.trim())))
    }
}

/// Where a [`Cfa`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum CfaSource {
    /// `BAYERPAT` (FITS, or an XISF FITSKeyword).
    Header,
    /// The XISF `ColorFilterArray` element.
    Xisf,
    /// [`crate::ReadOptions::cfa_pattern`].
    Override,
}

impl CfaSource {
    /// `"header"`, `"xisf"` or `"override"`.
    pub fn as_str(self) -> &'static str {
        match self {
            CfaSource::Header => "header",
            CfaSource::Xisf => "xisf",
            CfaSource::Override => "override",
        }
    }
}

/// The colour filter array of a raw frame. It describes the whole frame as
/// stored, whatever region was read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Cfa {
    /// The pattern as written.
    pub pattern: CfaPattern,
    /// `XBAYROFF`, 0 or 1.
    pub x_offset: usize,
    /// `YBAYROFF`, 0 or 1.
    pub y_offset: usize,
    /// `ROWORDER` as written (`TOP-DOWN`, `BOTTOM-UP`), reported only.
    pub row_order: Option<String>,
    /// Where it came from.
    pub source: CfaSource,
}

impl Cfa {
    /// The pattern of the cell starting at the first stored pixel, offsets
    /// folded in.
    pub fn effective(&self) -> CfaPattern {
        self.pattern.shifted(self.x_offset, self.y_offset)
    }

    /// The filter of stored pixel (x, y), 0-based.
    pub fn channel_at(&self, x: usize, y: usize) -> Channel {
        self.effective().cell()[(x % 2) + 2 * (y % 2)]
    }
}

/// A debayering algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum Debayer {
    /// Full resolution: each missing colour is the mean of the nearest
    /// pixels of that colour.
    Bilinear,
    /// Half resolution: each 2 x 2 cell becomes one RGB pixel (G the mean of
    /// the two greens).
    Superpixel,
}

impl Debayer {
    /// `"BILINEAR"` or `"SUPERPIXEL"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Debayer::Bilinear => "BILINEAR",
            Debayer::Superpixel => "SUPERPIXEL",
        }
    }
}

impl FromStr for Debayer {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Error> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bilinear" => Ok(Debayer::Bilinear),
            "superpixel" => Ok(Debayer::Superpixel),
            _ => Err(Error::InvalidArgument(format!("unknown debayer method '{}' (bilinear, superpixel)", s.trim()))),
        }
    }
}

fn text(header: &Header, key: &str) -> Option<String> {
    match header.get(key)? {
        Value::String(s) => Some(s.trim().to_string()),
        other => Some(other.to_text().trim().to_string()),
    }
}

/// Whether `image` is a single 2-D plane (not a cube, not one channel of a
/// multi-channel XISF image).
fn is_single_plane(image: &Image) -> bool {
    image.naxis == 2 && image.header.get("FIXI_CHANNEL").is_none()
}

/// The CFA described by the header of `image` (`BAYERPAT`, `XBAYROFF`,
/// `YBAYROFF`, `ROWORDER`). Unusable values become warnings.
pub(crate) fn detect(image: &mut Image) -> Option<Cfa> {
    let raw = text(&image.header, "BAYERPAT")?;
    let hdu = Some(image.index);
    if !is_single_plane(image) {
        image.warnings.push(Warning::new(
            "cfa-ignored",
            hdu,
            format!("HDU {}: BAYERPAT '{}' on an image that is not a single 2-D plane, ignored", image.index, raw),
        ));
        return None;
    }
    let pattern = match raw.parse::<CfaPattern>() {
        Ok(p) => p,
        Err(_) => {
            image.warnings.push(Warning::new(
                "cfa-unsupported",
                hdu,
                format!("HDU {}: BAYERPAT '{}' is not a 2 x 2 RGB Bayer pattern, not debayered", image.index, raw),
            ));
            return None;
        }
    };
    let offset = |key: &str| image.header.get(key).and_then(Value::as_i64).unwrap_or(0).rem_euclid(2) as usize;
    Some(Cfa {
        pattern,
        x_offset: offset("XBAYROFF"),
        y_offset: offset("YBAYROFF"),
        row_order: text(&image.header, "ROWORDER"),
        source: CfaSource::Header,
    })
}

/// An explicit pattern for `image`, replacing whatever the file says.
pub(crate) fn overridden(image: &mut Image, pattern: CfaPattern) -> Option<Cfa> {
    if !is_single_plane(image) {
        image.warnings.push(Warning::new(
            "cfa-ignored",
            Some(image.index),
            format!("HDU {}: CFA pattern override on an image that is not a single 2-D plane, ignored", image.index),
        ));
        return None;
    }
    Some(Cfa {
        pattern,
        x_offset: 0,
        y_offset: 0,
        row_order: text(&image.header, "ROWORDER"),
        source: CfaSource::Override,
    })
}

trait Sample: Copy {
    fn to_f64(self) -> f64;
    fn from_f64(v: f64) -> Self;
}

impl Sample for f32 {
    #[inline]
    fn to_f64(self) -> f64 {
        self as f64
    }
    #[inline]
    fn from_f64(v: f64) -> Self {
        v as f32
    }
}

impl Sample for f64 {
    #[inline]
    fn to_f64(self) -> f64 {
        self
    }
    #[inline]
    fn from_f64(v: f64) -> Self {
        v
    }
}

/// Mean of the finite-or-infinite (non-NaN) values, NaN when there is none.
#[inline]
fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let (mut sum, mut n) = (0.0, 0u32);
    for v in values {
        if !v.is_nan() {
            sum += v;
            n += 1;
        }
    }
    if n == 0 {
        f64::NAN
    } else {
        sum / n as f64
    }
}

const ORTHOGONAL: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
const DIAGONAL: [(isize, isize); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];

/// For each pixel parity (x % 2 + 2 (y % 2)) and channel, the neighbour
/// offsets holding that channel (empty for the pixel's own channel).
fn neighbour_table(pattern: CfaPattern) -> [[Vec<(isize, isize)>; 3]; 4] {
    let cell = pattern.cell();
    let at = |x: isize, y: isize| cell[(x.rem_euclid(2) + 2 * y.rem_euclid(2)) as usize];
    std::array::from_fn(|parity| {
        let (x, y) = ((parity % 2) as isize, (parity / 2) as isize);
        let own = at(x, y);
        std::array::from_fn(|c| {
            if own as usize == c {
                return Vec::new();
            }
            let close: Vec<_> = ORTHOGONAL.into_iter().filter(|&(dx, dy)| at(x + dx, y + dy) as usize == c).collect();
            if close.is_empty() {
                DIAGONAL.into_iter().filter(|&(dx, dy)| at(x + dx, y + dy) as usize == c).collect()
            } else {
                close
            }
        })
    })
}

/// How a missing colour is interpolated at an interior pixel.
#[derive(Clone, Copy)]
enum Kind {
    Own,
    Horizontal,
    Vertical,
    Cross,
    Diagonal,
}

fn kind_of(offsets: &[(isize, isize)]) -> Kind {
    match offsets {
        [] => Kind::Own,
        [(-1, 0), (1, 0)] => Kind::Horizontal,
        [(0, -1), (0, 1)] => Kind::Vertical,
        [_, _, _, _] if offsets[0].1 == 0 => Kind::Cross,
        _ => Kind::Diagonal,
    }
}

fn bilinear<T: Sample>(data: &[T], w: usize, h: usize, pattern: CfaPattern) -> Vec<T> {
    let plane = w * h;
    let mut out = vec![T::from_f64(f64::NAN); plane * 3];
    let table = neighbour_table(pattern);
    let kinds: [[Kind; 3]; 4] = std::array::from_fn(|p| std::array::from_fn(|c| kind_of(&table[p][c])));

    // General path: any pixel, bounds-checked, NaN neighbours skipped.
    let slow = |out: &mut [T], x: usize, y: usize| {
        let parity = (x % 2) + 2 * (y % 2);
        let i = y * w + x;
        for (c, offsets) in table[parity].iter().enumerate() {
            if offsets.is_empty() {
                out[c * plane + i] = data[i];
                continue;
            }
            let value = mean(offsets.iter().filter_map(|&(dx, dy)| {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                (nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h)
                    .then(|| data[ny as usize * w + nx as usize].to_f64())
            }));
            out[c * plane + i] = T::from_f64(value);
        }
    };

    for y in 0..h {
        let interior_row = y > 0 && y + 1 < h;
        for x in 0..w {
            if !interior_row || x == 0 || x + 1 == w {
                slow(&mut out, x, y);
                continue;
            }
            // Interior: fixed neighbourhoods, no bounds checks. Same order of
            // summation as `mean`, so the results are identical; a NaN
            // anywhere sends the pixel to the general path.
            let parity = (x % 2) + 2 * (y % 2);
            let i = y * w + x;
            let v = |j: usize| data[j].to_f64();
            let mut any_nan = false;
            for c in 0..3 {
                let value = match kinds[parity][c] {
                    Kind::Own => v(i),
                    Kind::Horizontal => (v(i - 1) + v(i + 1)) / 2.0,
                    Kind::Vertical => (v(i - w) + v(i + w)) / 2.0,
                    Kind::Cross => (v(i - 1) + v(i + 1) + v(i - w) + v(i + w)) / 4.0,
                    Kind::Diagonal => (v(i - w - 1) + v(i - w + 1) + v(i + w - 1) + v(i + w + 1)) / 4.0,
                };
                any_nan |= value.is_nan();
                out[c * plane + i] = T::from_f64(value);
            }
            if any_nan {
                slow(&mut out, x, y);
            }
        }
    }
    out
}

fn superpixel<T: Sample>(data: &[T], w: usize, h: usize, pattern: CfaPattern) -> Vec<T> {
    let (ow, oh) = (w / 2, h / 2);
    let plane = ow * oh;
    let mut out = vec![T::from_f64(f64::NAN); plane * 3];
    let cell = pattern.cell();
    for y in 0..oh {
        for x in 0..ow {
            let i = 2 * y * w + 2 * x;
            let px = [data[i], data[i + 1], data[i + w], data[i + w + 1]];
            let o = y * ow + x;
            for c in 0..3 {
                let value = mean((0..4).filter(|&k| cell[k] as usize == c).map(|k| px[k].to_f64()));
                out[c * plane + o] = T::from_f64(value);
            }
        }
    }
    out
}

fn stats<T: Sample>(data: &[T]) -> (f64, f64, usize) {
    let (mut min, mut max, mut nans) = (f64::INFINITY, f64::NEG_INFINITY, 0usize);
    for v in data {
        let v = v.to_f64();
        if v.is_nan() {
            nans += 1;
        } else if v.is_finite() {
            min = min.min(v);
            max = max.max(v);
        }
    }
    if data.is_empty() {
        (0.0, 0.0, 0)
    } else if min > max {
        (f64::NAN, f64::NAN, nans)
    } else {
        (min, max, nans)
    }
}

/// Replaces the mosaic in `image` by its RGB planes. `(dx, dy)` is the
/// position of the image's first pixel in the stored frame (a region start),
/// so that the pattern stays aligned.
pub(crate) fn debayer_image(image: &mut Image, cfa: &Cfa, dx: usize, dy: usize, method: Debayer) -> Result<(), Error> {
    let (w, h) = (image.shape[0], image.shape[1]);
    let pattern = cfa.effective().shifted(dx, dy);
    if method == Debayer::Superpixel && (w < 2 || h < 2) {
        return Err(Error::InvalidArgument(format!(
            "HDU {}: a {} x {} image is too small for superpixel debayering",
            image.index, w, h
        )));
    }
    let (data, (min, max, nan_count)) = match &image.data {
        PixelData::F32(d) => {
            let out = match method {
                Debayer::Bilinear => bilinear(d, w, h, pattern),
                Debayer::Superpixel => superpixel(d, w, h, pattern),
            };
            let s = stats(&out);
            (PixelData::F32(out), s)
        }
        PixelData::F64(d) => {
            let out = match method {
                Debayer::Bilinear => bilinear(d, w, h, pattern),
                Debayer::Superpixel => superpixel(d, w, h, pattern),
            };
            let s = stats(&out);
            (PixelData::F64(out), s)
        }
        _ => {
            return Err(Error::InvalidArgument(format!(
                "HDU {}: debayering needs f32 or f64 output, not native",
                image.index
            )))
        }
    };
    let (ow, oh) = match method {
        Debayer::Bilinear => (w, h),
        Debayer::Superpixel => (w / 2, h / 2),
    };

    let header = &mut image.header;
    if method == Debayer::Superpixel {
        // Each output pixel averages a 2 x 2 cell: its centre sits half a pixel
        // into the cell, `CRPIX' = (CRPIX + 0.5) / 2`, the scale doubles.
        update_wcs(header, &[ow, oh], &[0.5, 0.5], &[2, 2]);
    }
    header.insert("NAXIS", Value::Int(3));
    header.insert("NAXIS1", Value::Int(ow as i64));
    header.insert("NAXIS2", Value::Int(oh as i64));
    header.insert("NAXIS3", Value::Int(3));
    header.insert("CTYPE3", Value::String("RGB".into()));
    for key in ["BAYERPAT", "XBAYROFF", "YBAYROFF"] {
        header.remove(key);
    }
    header.insert("FIXI_CFA", Value::String(cfa.effective().as_str().into()));
    header.insert("FIXI_DEBAYER", Value::String(method.as_str().into()));
    header.insert("FIXI_COLORSPACE", Value::String("RGB".into()));

    image.naxis = 3;
    image.shape = vec![ow, oh, 3];
    image.data = data;
    image.min = min;
    image.max = max;
    image.nan_count = nan_count;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mosaic sampled from three planes (f(x, y) per channel) with `pattern`.
    fn mosaic(w: usize, h: usize, pattern: CfaPattern, f: impl Fn(usize, usize, usize) -> f32) -> Vec<f32> {
        let cell = pattern.cell();
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| f(cell[(x % 2) + 2 * (y % 2)] as usize, x, y))
            .collect()
    }

    #[test]
    fn parses_patterns_case_and_spaces() {
        for p in PATTERNS {
            assert_eq!(p.as_str().parse::<CfaPattern>().unwrap(), p);
            assert_eq!(format!(" {}  ", p.as_str().to_lowercase()).parse::<CfaPattern>().unwrap(), p);
        }
        assert!("CYGM".parse::<CfaPattern>().is_err());
        assert!("GRBGBRGBRGRBBGRGRBGRBGRGRB".parse::<CfaPattern>().is_err());
    }

    #[test]
    fn shifting_moves_through_the_four_patterns() {
        use CfaPattern::*;
        assert_eq!(Rggb.shifted(1, 0), Grbg);
        assert_eq!(Rggb.shifted(0, 1), Gbrg);
        assert_eq!(Rggb.shifted(1, 1), Bggr);
        assert_eq!(Rggb.shifted(2, 2), Rggb);
        for p in PATTERNS {
            assert_eq!(p.shifted(1, 1).shifted(1, 1), p);
        }
    }

    #[test]
    fn channel_at_follows_pattern_and_offsets() {
        let cfa = Cfa { pattern: CfaPattern::Rggb, x_offset: 1, y_offset: 0, row_order: None, source: CfaSource::Header };
        assert_eq!(cfa.effective(), CfaPattern::Grbg);
        let grid: Vec<Channel> = (0..4).flat_map(|y| (0..4).map(move |x| (x, y))).map(|(x, y)| cfa.channel_at(x, y)).collect();
        use Channel::*;
        assert_eq!(&grid[..8], &[G, R, G, R, B, G, B, G]);
    }

    #[test]
    fn constant_planes_come_back_exactly() {
        for p in PATTERNS {
            let data = mosaic(7, 5, p, |c, _, _| [10.0, 20.0, 30.0][c]);
            let out = bilinear(&data, 7, 5, p);
            for c in 0..3 {
                assert!(out[c * 35..(c + 1) * 35].iter().all(|&v| v == [10.0, 20.0, 30.0][c]), "{p} {c}");
            }
            let out = superpixel(&data, 7, 5, p);
            assert_eq!(out.len(), 3 * 3 * 2);
            for c in 0..3 {
                assert!(out[c * 6..(c + 1) * 6].iter().all(|&v| v == [10.0, 20.0, 30.0][c]));
            }
        }
    }

    #[test]
    fn bilinear_reproduces_linear_ramps_away_from_borders() {
        let (w, h) = (12, 10);
        for p in PATTERNS {
            let f = |c: usize, x: usize, y: usize| (100 * c + 3 * x + 7 * y) as f32;
            let out = bilinear(&mosaic(w, h, p, f), w, h, p);
            for c in 0..3 {
                for y in 1..h - 1 {
                    for x in 1..w - 1 {
                        assert_eq!(out[c * w * h + y * w + x], f(c, x, y), "{p} c={c} ({x},{y})");
                    }
                }
            }
        }
    }

    #[test]
    fn superpixel_averages_greens_and_keeps_r_and_b() {
        // RGGB: R=1, G=2 and 4, B=8.
        let data = [1.0f32, 2.0, 4.0, 8.0];
        let out = superpixel(&data, 2, 2, CfaPattern::Rggb);
        assert_eq!(out, vec![1.0, 3.0, 8.0]);
    }

    #[test]
    fn nan_neighbours_are_skipped() {
        let p = CfaPattern::Rggb;
        let mut data = mosaic(6, 6, p, |c, _, _| [10.0, 20.0, 30.0][c]);
        // Green neighbours of the red pixel at (2, 2): (1,2), (3,2), (2,1), (2,3).
        data[2 * 6 + 1] = f32::NAN;
        data[2 * 6 + 3] = f32::NAN;
        let out = bilinear(&data, 6, 6, p);
        assert_eq!(out[36 + 2 * 6 + 2], 20.0);
        data[6 + 2] = f32::NAN;
        data[3 * 6 + 2] = f32::NAN;
        let out = bilinear(&data, 6, 6, p);
        assert!(out[36 + 2 * 6 + 2].is_nan());
        // Superpixel: one green left in the cell.
        let mut cell = [1.0f32, f32::NAN, 4.0, 8.0];
        assert_eq!(superpixel(&cell, 2, 2, p), vec![1.0, 4.0, 8.0]);
        cell[0] = f32::NAN;
        assert!(superpixel(&cell, 2, 2, p)[0].is_nan());
    }
}
