//! Partial reads (spec 7): which pixels of an HDU a read returns.

use crate::error::Error;
use crate::header::{Header, Value};

/// A box of pixels: 0-based, `end` exclusive, FITS axis order (`NAXIS1`
/// first). Axes not listed are read whole. `usize::MAX` as an end means "to
/// the end of the axis"; the helpers use it so they need not know the shape.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Region {
    /// First pixel along each axis, 0-based.
    pub start: Vec<usize>,
    /// One past the last pixel along each axis.
    pub end: Vec<usize>,
}

impl Region {
    /// The box `start..end`.
    pub fn new(start: Vec<usize>, end: Vec<usize>) -> Self {
        Self { start, end }
    }

    /// Plane `k` (along `NAXIS3`) of a cube.
    pub fn plane(k: usize) -> Self {
        Self {
            start: vec![0, 0, k],
            end: vec![usize::MAX, usize::MAX, k + 1],
        }
    }

    /// Rows `y0..y1` (along `NAXIS2`), whole.
    pub fn rows(y0: usize, y1: usize) -> Self {
        Self {
            start: vec![0, y0],
            end: vec![usize::MAX, y1],
        }
    }
}

/// A resolved region and stride: along axis `d`, the source indices
/// `start[d] + k * step[d]` for `k < count[d]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    /// Source axis lengths.
    pub(crate) shape: Vec<usize>,
    pub(crate) start: Vec<usize>,
    pub(crate) step: Vec<usize>,
    /// Output axis lengths.
    pub(crate) count: Vec<usize>,
}

impl Selection {
    /// Validates `region` / `stride` against `shape` (HDU `hdu`).
    pub(crate) fn resolve(
        hdu: usize,
        shape: &[usize],
        region: Option<&Region>,
        stride: Option<&[usize]>,
    ) -> Result<Selection, Error> {
        let invalid = |reason: String| Error::InvalidArgument(format!("HDU {}: {}", hdu, reason));
        let n = shape.len();
        let (mut start, mut end) = (vec![0usize; n], shape.to_vec());
        if let Some(region) = region {
            if region.start.len() != region.end.len() {
                return Err(invalid(format!(
                    "region has {} start values and {} end values",
                    region.start.len(),
                    region.end.len()
                )));
            }
            if region.start.len() > n {
                return Err(invalid(format!(
                    "region has {} axes, the image {}",
                    region.start.len(),
                    n
                )));
            }
            for d in 0..region.start.len() {
                let (s, e) = (region.start[d], region.end[d]);
                let e = if e == usize::MAX { shape[d] } else { e };
                if e > shape[d] {
                    return Err(invalid(format!(
                        "region ends at {} on axis {}, which has {} pixels",
                        e,
                        d + 1,
                        shape[d]
                    )));
                }
                if s >= e {
                    return Err(invalid(format!(
                        "region is empty on axis {} ({}..{})",
                        d + 1,
                        s,
                        e
                    )));
                }
                start[d] = s;
                end[d] = e;
            }
        }
        let mut step = vec![1usize; n];
        if let Some(stride) = stride {
            if stride.len() > n {
                return Err(invalid(format!(
                    "stride has {} axes, the image {}",
                    stride.len(),
                    n
                )));
            }
            for (d, &s) in stride.iter().enumerate() {
                if s == 0 {
                    return Err(invalid(format!("stride is 0 on axis {}", d + 1)));
                }
                step[d] = s;
            }
        }
        let count = (0..n)
            .map(|d| (end[d] - start[d]).div_ceil(step[d]))
            .collect();
        Ok(Selection {
            shape: shape.to_vec(),
            start,
            step,
            count,
        })
    }

    /// Whether every pixel is selected, in order.
    pub(crate) fn is_full(&self) -> bool {
        self.start.iter().all(|&s| s == 0)
            && self.step.iter().all(|&s| s == 1)
            && self.count == self.shape
    }

    /// Number of selected pixels.
    pub(crate) fn len(&self) -> usize {
        self.count.iter().product()
    }

    /// Source flat index (axis 1 fastest) of the first pixel of each output
    /// row along axis 1, in output order; the row then continues every
    /// `step[0]` pixels for `count[0]` pixels.
    pub(crate) fn rows(&self) -> impl Iterator<Item = usize> + '_ {
        let n = self.shape.len();
        let mut strides = vec![1usize; n];
        for d in 1..n {
            strides[d] = strides[d - 1] * self.shape[d - 1];
        }
        let rows: usize = self.count.iter().skip(1).product();
        let mut coord = vec![0usize; n];
        (0..if self.len() == 0 { 0 } else { rows }).map(move |_| {
            let mut base = 0;
            for d in 0..n {
                let c = if d == 0 { 0 } else { coord[d] };
                base += (self.start[d] + c * self.step[d]) * strides[d];
            }
            for d in 1..n {
                coord[d] += 1;
                if coord[d] < self.count[d] {
                    break;
                }
                coord[d] = 0;
            }
            base
        })
    }

    /// Source flat indices of the selected pixels, in output order.
    pub(crate) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        let (count, step) = (self.count[0], self.step[0]);
        self.rows()
            .flat_map(move |base| (0..count).map(move |k| base + k * step))
    }

    /// Copies the selected `size`-byte samples of `raw` (the whole data
    /// unit) into a compact buffer: the bytes of the sub-image.
    pub(crate) fn gather(&self, raw: &[u8], size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.len() * size);
        let (count, step) = (self.count[0], self.step[0]);
        for base in self.rows() {
            if step == 1 {
                out.extend_from_slice(&raw[base * size..(base + count) * size]);
            } else {
                for k in 0..count {
                    let i = (base + k * step) * size;
                    out.extend_from_slice(&raw[i..i + size]);
                }
            }
        }
        out
    }

    /// Byte ranges of the data unit (`start..end`) that hold the selected
    /// samples: one per selected row (first to last selected sample),
    /// adjacent rows merged; the whole payload for a full selection.
    pub(crate) fn spans(&self, size: usize, payload_len: usize) -> Vec<(usize, usize)> {
        if self.is_full() {
            return vec![(0, payload_len)];
        }
        let (count, step) = (self.count[0], self.step[0]);
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for base in self.rows() {
            let (s, e) = (base * size, (base + (count - 1) * step + 1) * size);
            match spans.last_mut() {
                Some(last) if last.1 == s => last.1 = e,
                _ => spans.push((s, e)),
            }
        }
        spans
    }

    /// The selected samples from `buf`, the bytes of `spans` (from
    /// [`Selection::spans`]) concatenated.
    pub(crate) fn gather_spans(&self, size: usize, spans: &[(usize, usize)], buf: &[u8]) -> Vec<u8> {
        let (count, step) = (self.count[0], self.step[0]);
        if step == 1 {
            // The spans hold exactly the selected samples, in order.
            return buf.to_vec();
        }
        let mut out = Vec::with_capacity(self.len() * size);
        let (mut span, mut span_pos) = (0usize, 0usize);
        for base in self.rows() {
            let row = base * size;
            while row >= spans[span].1 {
                span_pos += spans[span].1 - spans[span].0;
                span += 1;
            }
            let at = span_pos + row - spans[span].0;
            for k in 0..count {
                let i = at + k * step * size;
                out.extend_from_slice(&buf[i..i + size]);
            }
        }
        out
    }

    /// Output axis lengths, padded with 1 to at least two axes.
    pub(crate) fn out_shape(&self) -> Vec<usize> {
        let mut shape = self.count.clone();
        while shape.len() < 2 {
            shape.push(1);
        }
        shape
    }
}

/// Rewrites the header of a sub-image so that `NAXISn` and the WCS describe
/// it: a sub-image pixel p (1-based) is source pixel `start + 1 + (p - 1) *
/// step` along each axis, hence `CRPIX' = (CRPIX - start - 1) / step + 1`
/// and each column of the linear transform scaled by `step`. IRAF's
/// physical-to-logical transform (`LTV`, `LTM`) is composed the same way,
/// for traceability.
pub(crate) fn update_header(header: &mut Header, sel: &Selection) {
    if sel.is_full() {
        return;
    }
    let start: Vec<f64> = sel.start.iter().map(|&s| s as f64).collect();
    update_wcs(header, &sel.count, &start, &sel.step);
}

/// [`update_header`] for any affine resampling: output pixel `i` (0-based)
/// along axis `d` starts at input pixel `start[d] + i * step[d]`. A
/// fractional start describes an average (a 2 x 2 superpixel has its centre
/// half a pixel into the cell: start 0.5, step 2). Axes past `count` are left
/// alone.
pub(crate) fn update_wcs(header: &mut Header, count: &[usize], start: &[f64], step: &[usize]) {
    let n = count.len();
    for d in 0..n {
        header.insert(format!("NAXIS{}", d + 1), Value::Int(count[d] as i64));
    }
    let shift = |d: usize, p: f64| (p - start[d] - 1.0) / step[d] as f64 + 1.0;
    let number = |v: &Value| v.as_f64();

    let keys: Vec<String> = header.values().keys().cloned().collect();
    // WCS alternates ("", "A".."Z") that have a CD matrix.
    let mut cd_alternates = std::collections::BTreeSet::new();
    for key in &keys {
        if let Some((_, j, alt)) = cd_key(key) {
            if j <= n {
                cd_alternates.insert(alt);
            }
        }
    }
    let mut pc_or_cdelt_alternates = std::collections::BTreeSet::new();
    for key in &keys {
        let Some(value) = header.get(key).and_then(number) else {
            continue;
        };
        if let Some((d, _)) = axis_key(key, "CRPIX") {
            if d < n {
                header.insert(key.clone(), Value::Float(shift(d, value)));
            }
        } else if let Some((d, alt)) = axis_key(key, "CDELT") {
            pc_or_cdelt_alternates.insert(alt);
            if d < n && step[d] != 1 {
                header.insert(key.clone(), Value::Float(value * step[d] as f64));
            }
        } else if let Some((_, j, _)) = cd_key(key) {
            if j <= n && step[j - 1] != 1 {
                header.insert(key.clone(), Value::Float(value * step[j - 1] as f64));
            }
        } else if let Some((_, _, alt)) = pc_key(key) {
            pc_or_cdelt_alternates.insert(alt);
        }
    }
    // PC matrix without CDELT: CDELT defaults to 1, so it must appear.
    for alt in pc_or_cdelt_alternates.difference(&cd_alternates) {
        for d in 0..n {
            let key = format!("CDELT{}{}", d + 1, alt);
            if step[d] != 1 && header.get(&key).is_none() {
                header.insert(key, Value::Float(step[d] as f64));
            }
        }
    }
    for d in 0..n {
        if start[d] == 0.0 && step[d] == 1 {
            continue;
        }
        let ltv = format!("LTV{}", d + 1);
        let old = header.get(&ltv).and_then(number).unwrap_or(0.0);
        header.insert(ltv, Value::Float(shift(d, old)));
        if step[d] != 1 {
            let ltm = format!("LTM{}_{}", d + 1, d + 1);
            let old = header.get(&ltm).and_then(number).unwrap_or(1.0);
            header.insert(ltm, Value::Float(old / step[d] as f64));
        }
    }
}

/// `CRPIX3A` -> (2, "A") for prefix `CRPIX` (axis 0-based).
fn axis_key<'a>(key: &'a str, prefix: &str) -> Option<(usize, &'a str)> {
    let rest = key.strip_prefix(prefix)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let alt = &rest[digits..];
    if digits == 0 || alt.len() > 1 || !alt.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let axis: usize = rest[..digits].parse().ok()?;
    (axis >= 1).then_some((axis - 1, alt))
}

/// `CD1_2A` -> (1, 2, "A"), axes 1-based.
fn matrix_key<'a>(key: &'a str, prefix: &str) -> Option<(usize, usize, &'a str)> {
    let rest = key.strip_prefix(prefix)?;
    let (i, rest) = rest.split_once('_')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let alt = &rest[digits..];
    if i.is_empty() || !i.bytes().all(|b| b.is_ascii_digit()) || digits == 0 || alt.len() > 1 {
        return None;
    }
    if !alt.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some((i.parse().ok()?, rest[..digits].parse().ok()?, alt))
}

fn cd_key(key: &str) -> Option<(usize, usize, &str)> {
    matrix_key(key, "CD")
}

fn pc_key(key: &str) -> Option<(usize, usize, &str)> {
    matrix_key(key, "PC")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(
        shape: &[usize],
        region: Option<Region>,
        stride: Option<Vec<usize>>,
    ) -> Result<Selection, Error> {
        Selection::resolve(0, shape, region.as_ref(), stride.as_deref())
    }

    #[test]
    fn full_selection_is_detected() {
        let s = sel(&[4, 3], None, None).unwrap();
        assert!(s.is_full());
        assert_eq!(s.indices().collect::<Vec<_>>(), (0..12).collect::<Vec<_>>());
        assert!(!sel(&[4, 3], None, Some(vec![2])).unwrap().is_full());
    }

    #[test]
    fn region_and_stride_pick_the_right_pixels() {
        // 5 x 4 image, columns 1..5 step 2, rows 1..4 step 2.
        let s = sel(
            &[5, 4],
            Some(Region::new(vec![1, 1], vec![5, 4])),
            Some(vec![2, 2]),
        )
        .unwrap();
        assert_eq!(s.count, vec![2, 2]);
        assert_eq!(s.indices().collect::<Vec<_>>(), vec![6, 8, 16, 18]);
        let raw: Vec<u8> = (0..20u8).collect();
        assert_eq!(s.gather(&raw, 1), vec![6, 8, 16, 18]);
        let raw2: Vec<u8> = (0..40u8).collect();
        assert_eq!(s.gather(&raw2, 2), vec![12, 13, 16, 17, 32, 33, 36, 37]);
    }

    #[test]
    fn helpers_and_open_ends() {
        let s = sel(&[3, 2, 5], Some(Region::plane(4)), None).unwrap();
        assert_eq!(s.count, vec![3, 2, 1]);
        assert_eq!(s.indices().next(), Some(24));
        let s = sel(&[3, 6], Some(Region::rows(2, 4)), None).unwrap();
        assert_eq!(s.indices().collect::<Vec<_>>(), vec![6, 7, 8, 9, 10, 11]);
        // Fewer axes than the image: the others are whole.
        let s = sel(&[3, 2, 2], Some(Region::new(vec![1], vec![3])), None).unwrap();
        assert_eq!(s.count, vec![2, 2, 2]);
    }

    #[test]
    fn bad_regions_are_errors() {
        for (region, stride) in [
            (Some(Region::new(vec![0, 0], vec![5, 2])), None),
            (Some(Region::new(vec![2, 0], vec![2, 2])), None),
            (Some(Region::new(vec![0], vec![1, 1])), None),
            (Some(Region::new(vec![0, 0, 0], vec![1, 1, 1])), None),
            (Some(Region::plane(0)), None),
            (None, Some(vec![0])),
            (None, Some(vec![1, 1, 1])),
        ] {
            assert!(
                sel(&[4, 2], region.clone(), stride.clone()).is_err(),
                "{region:?} {stride:?}"
            );
        }
    }

    fn header(pairs: &[(&str, f64)]) -> Header {
        let mut h = Header::default();
        for (k, v) in pairs {
            h.insert(*k, Value::Float(*v));
        }
        h
    }

    fn get(h: &Header, k: &str) -> f64 {
        h.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
    }

    #[test]
    fn header_follows_the_sub_image() {
        // 100 x 80 image, region x 10..90 step 2, y 20..80 step 3.
        let s = sel(
            &[100, 80],
            Some(Region::new(vec![10, 20], vec![90, 80])),
            Some(vec![2, 3]),
        )
        .unwrap();
        let mut h = header(&[
            ("CRPIX1", 50.0),
            ("CRPIX2", 41.0),
            ("CD1_1", -1e-4),
            ("CD1_2", 2e-5),
            ("CD2_1", 3e-5),
            ("CD2_2", 1e-4),
            ("CRPIX1A", 11.0),
            ("PC1_1A", 1.0),
            ("LTV2", -600.0),
        ]);
        update_header(&mut h, &s);
        assert_eq!(h.get("NAXIS1"), Some(&Value::Int(40)));
        assert_eq!(h.get("NAXIS2"), Some(&Value::Int(20)));
        assert_eq!(get(&h, "CRPIX1"), (50.0 - 11.0) / 2.0 + 1.0);
        assert_eq!(get(&h, "CRPIX2"), (41.0 - 21.0) / 3.0 + 1.0);
        // Columns scaled by the stride of their axis.
        assert_eq!(get(&h, "CD1_1"), -2e-4);
        assert_eq!(get(&h, "CD2_1"), 6e-5);
        assert_eq!(get(&h, "CD1_2"), 2e-5 * 3.0);
        // Alternate A: PC without CDELT gets CDELT = stride.
        assert_eq!(get(&h, "CRPIX1A"), 1.0);
        assert_eq!(get(&h, "CDELT1A"), 2.0);
        assert_eq!(get(&h, "CDELT2A"), 3.0);
        assert_eq!(get(&h, "PC1_1A"), 1.0);
        // IRAF: composed with the existing LTV2.
        assert_eq!(get(&h, "LTV1"), (0.0 - 11.0) / 2.0 + 1.0);
        assert_eq!(get(&h, "LTV2"), (-600.0 - 21.0) / 3.0 + 1.0);
        assert_eq!(get(&h, "LTM1_1"), 0.5);
        assert_eq!(get(&h, "LTM2_2"), 1.0 / 3.0);

        // A sub-image pixel maps to the same sky as its source pixel.
        let (px, py) = (7.0, 5.0);
        let (sx, sy) = (11.0 + (px - 1.0) * 2.0, 21.0 + (py - 1.0) * 3.0);
        let world = |h: &Header, x: f64, y: f64| {
            let (dx, dy) = (x - get(h, "CRPIX1"), y - get(h, "CRPIX2"));
            (
                get(h, "CD1_1") * dx + get(h, "CD1_2") * dy,
                get(h, "CD2_1") * dx + get(h, "CD2_2") * dy,
            )
        };
        let full = header(&[
            ("CRPIX1", 50.0),
            ("CRPIX2", 41.0),
            ("CD1_1", -1e-4),
            ("CD1_2", 2e-5),
            ("CD2_1", 3e-5),
            ("CD2_2", 1e-4),
        ]);
        let (a, b) = (world(&h, px, py), world(&full, sx, sy));
        assert!((a.0 - b.0).abs() < 1e-15 && (a.1 - b.1).abs() < 1e-15);
    }

    #[test]
    fn full_reads_leave_the_header_alone() {
        let s = sel(
            &[10, 10],
            Some(Region::new(vec![0, 0], vec![10, 10])),
            Some(vec![1]),
        )
        .unwrap();
        let mut h = header(&[("CRPIX1", 5.0)]);
        update_header(&mut h, &s);
        assert_eq!(h.get("NAXIS1"), None);
        assert_eq!(get(&h, "CRPIX1"), 5.0);
    }
}
