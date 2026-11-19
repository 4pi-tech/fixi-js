//! zscale display range (IRAF algorithm), NaN-aware.

use crate::error::Error;

/// Options for [`zscale`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZscaleOptions {
    /// Contrast; non-positive or non-finite values fall back to 0.25.
    pub contrast: f64,
    /// Number of samples (clamped to 8..=1 000 000).
    pub numsamples: usize,
    /// Samples per image line.
    pub perline: usize,
}

impl Default for ZscaleOptions {
    fn default() -> Self {
        Self {
            contrast: 0.25,
            numsamples: 600,
            perline: 120,
        }
    }
}

/// Display range computed by [`zscale`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ZscaleResult {
    /// Lower bound.
    pub z1: f64,
    /// Upper bound.
    pub z2: f64,
    /// Number of finite samples used.
    pub samples: usize,
}

/// zscale range of a `width` x `height` image (row-major). Non-finite pixels
/// are never sampled; an image with none finite gives `(0, 0, 0 samples)`.
pub fn zscale(
    data: &[f32],
    width: usize,
    height: usize,
    opts: &ZscaleOptions,
) -> Result<ZscaleResult, Error> {
    let values: Vec<f64> = data.iter().map(|&v| v as f64).collect();
    let (z1, z2, samples) = compute_zscale_range(
        &values,
        width,
        height,
        opts.contrast,
        opts.numsamples,
        opts.perline,
    )
    .map_err(Error::InvalidArgument)?;
    Ok(ZscaleResult { z1, z2, samples })
}

/// [`zscale`] on f64 pixels ([`crate::OutputType::F64`]); zscale works in
/// f64 internally, so nothing is converted.
pub fn zscale_f64(data: &[f64], width: usize, height: usize, opts: &ZscaleOptions) -> Result<ZscaleResult, Error> {
    let (z1, z2, samples) = compute_zscale_range(data, width, height, opts.contrast, opts.numsamples, opts.perline)
        .map_err(Error::InvalidArgument)?;
    Ok(ZscaleResult { z1, z2, samples })
}

pub(crate) fn compute_zscale_range(
    data: &[f64],
    width: usize,
    height: usize,
    contrast: f64,
    numsamples: usize,
    perline: usize,
) -> Result<(f64, f64, usize), String> {
    if data.is_empty() {
        return Ok((0.0, 0.0, 0));
    }

    let contrast = if contrast.is_finite() && contrast > 0.0 {
        contrast
    } else {
        0.25
    };
    let numsamples = numsamples.clamp(8, 1_000_000);
    let mut samples = sample_zscale_values(
        data,
        width,
        height,
        numsamples,
        perline.clamp(1, usize::MAX),
    );

    if samples.is_empty() {
        return Ok((0.0, 0.0, 0));
    }

    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = samples.len();
    let zmin = samples[0];
    let zmax = samples[n - 1];

    if n < 16 || !zmin.is_finite() || !zmax.is_finite() || zmin == zmax {
        return Ok((zmin, zmax, n));
    }

    let center = (n - 1) / 2;
    let median = samples[center];
    let mut slope = estimate_slope_with_clipping(&samples);

    if !slope.is_finite() || slope == 0.0 {
        let q1i = ((n - 1) as f64 * 0.25).floor() as usize;
        let q3i = ((n - 1) as f64 * 0.75).floor() as usize;
        slope = (samples[q3i] - samples[q1i]) / ((q3i.saturating_sub(q1i)).max(1) as f64);
    }

    if !slope.is_finite() || slope == 0.0 {
        slope = (zmax - zmin) / ((n - 1).max(1) as f64);
    }

    let mut z1 = median - (center as f64 * slope) / contrast;
    let mut z2 = median + ((n - center - 1) as f64 * slope) / contrast;

    if !z1.is_finite() || !z2.is_finite() {
        z1 = zmin;
        z2 = zmax;
    }

    if z1 > z2 {
        std::mem::swap(&mut z1, &mut z2);
    }

    z1 = z1.clamp(zmin, zmax);
    z2 = z2.clamp(zmin, zmax);
    if z1 == z2 {
        z1 = zmin;
        z2 = zmax;
    }

    Ok((z1, z2, n))
}

fn sample_zscale_values(
    data: &[f64],
    width: usize,
    height: usize,
    max_samples: usize,
    perline: usize,
) -> Vec<f64> {
    let total = data.len();
    if total == 0 {
        return Vec::new();
    }

    let mut w = width.max(1).min(total);
    let mut h = height.max(1).min(total);
    if w.saturating_mul(h) > total {
        w = total;
        h = 1;
    }

    let samples_goal = max_samples.clamp(8, 1_000_000);
    let samples_per_line = perline.max(1).min(w);
    let row_budget = ((samples_goal as f64) / (samples_per_line as f64))
        .ceil()
        .max(1.0) as usize;
    let row_step = (h / row_budget).max(1);
    let col_step = (w / samples_per_line).max(1);

    let mut samples = Vec::with_capacity(samples_goal);
    for y in (0..h).step_by(row_step) {
        let row_offset = y.saturating_mul(w);
        for x in (0..w).step_by(col_step) {
            let idx = row_offset + x;
            if idx >= total {
                break;
            }
            let value = data[idx];
            if value.is_finite() {
                samples.push(value);
                if samples.len() >= samples_goal {
                    return samples;
                }
            }
        }
    }

    if samples.len() < samples_goal.min(64) {
        let stride = (total / samples_goal).max(1);
        for i in (0..total).step_by(stride) {
            let value = data[i];
            if value.is_finite() {
                samples.push(value);
                if samples.len() >= samples_goal {
                    break;
                }
            }
        }
    }

    samples
}

fn estimate_slope_with_clipping(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n < 8 {
        return 0.0;
    }

    let mut good = vec![true; n];
    let min_good = ((n as f64) * 0.5).floor().max(8.0) as usize;
    let mut slope = 0.0;

    for _ in 0..6 {
        let mut count = 0usize;
        let mut sum_x = 0.0;
        let mut sum_y = 0.0;
        let mut sum_xx = 0.0;
        let mut sum_xy = 0.0;

        for (i, flag) in good.iter().enumerate() {
            if !*flag {
                continue;
            }
            let x = i as f64;
            let y = sorted[i];
            count += 1;
            sum_x += x;
            sum_y += y;
            sum_xx += x * x;
            sum_xy += x * y;
        }

        if count < 2 {
            break;
        }

        let denom = (count as f64) * sum_xx - sum_x * sum_x;
        if !denom.is_finite() || denom.abs() < 1.0e-12 {
            break;
        }

        slope = ((count as f64) * sum_xy - sum_x * sum_y) / denom;
        let intercept = (sum_y - slope * sum_x) / (count as f64);

        let mut residual_sum = 0.0;
        for (i, flag) in good.iter().enumerate() {
            if !*flag {
                continue;
            }
            let model = intercept + slope * (i as f64);
            let residual = sorted[i] - model;
            residual_sum += residual * residual;
        }

        let sigma = (residual_sum / ((count as f64 - 2.0).max(1.0))).sqrt();
        if !sigma.is_finite() || sigma <= 0.0 {
            break;
        }

        let threshold = 2.5 * sigma;
        let mut changed = 0usize;
        let mut keep = 0usize;
        for (i, flag) in good.iter_mut().enumerate() {
            if !*flag {
                continue;
            }
            let model = intercept + slope * (i as f64);
            let residual = sorted[i] - model;
            if residual.abs() > threshold {
                *flag = false;
                changed += 1;
            } else {
                keep += 1;
            }
        }

        if changed == 0 || keep < min_good {
            break;
        }
    }

    if slope.is_finite() {
        slope
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NaN samples are dropped, so an image that is half NaN gives the same
    /// range as its finite half alone. The sample budget covers every pixel,
    /// so both runs see exactly the same finite values.
    #[test]
    fn half_nan_image_matches_its_finite_half() {
        let (width, height) = (64usize, 64usize);
        let value = |x: usize, y: usize| ((x * 7 + y * 13) % 97) as f64 + 0.25 * x as f64;

        let mut mixed = Vec::with_capacity(width * height);
        let mut finite_half = Vec::with_capacity(width * height / 2);
        for y in 0..height {
            for x in 0..width {
                if x % 2 == 0 {
                    mixed.push(f64::NAN);
                } else {
                    mixed.push(value(x, y));
                    finite_half.push(value(x, y));
                }
            }
        }

        let all = width * height;
        let (z1a, z2a, na) = compute_zscale_range(&mixed, width, height, 0.25, all, width).unwrap();
        let (z1b, z2b, nb) =
            compute_zscale_range(&finite_half, width / 2, height, 0.25, all, width / 2).unwrap();
        assert_eq!(na, nb);
        assert_eq!(na, all / 2);
        assert!(z1a.is_finite() && z2a.is_finite());
        assert_eq!((z1a, z2a), (z1b, z2b));
    }

    #[test]
    fn all_nan_image_gives_a_finite_empty_range() {
        let data = vec![f64::NAN; 100];
        assert_eq!(
            compute_zscale_range(&data, 10, 10, 0.25, 600, 120).unwrap(),
            (0.0, 0.0, 0)
        );
    }
}
