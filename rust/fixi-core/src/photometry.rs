//! Star detection and HFR / FWHM measurement on a planar f32 image.
//!
//! The algorithm is intentionally simple and fast (single pass detection,
//! moments-based shape, radial HFR). It is intended for "is the focus
//! good?" feedback, not for survey-grade photometry.
//!
//! Pipeline:
//! 1. Robust background estimate via median + MAD on a stride-sampled
//!    subset of finite pixels.
//! 2. Threshold = background + sigma_threshold * 1.4826 * MAD.
//! 3. 8-connected component labeling on pixels above threshold using
//!    union-find.
//! 4. Per-component filtering: minimum and maximum size, no edge contact,
//!    peak strictly above threshold.
//! 5. Per-star measurement: flux-weighted centroid, HFR by accumulating
//!    signed background-subtracted flux into sub-pixel rings and
//!    interpolating to half the enclosed flux, then adaptive
//!    (Gaussian-weighted) second moments seeded from that HFR, giving
//!    FWHM = 2 sqrt(2 ln 2) * sigma.
//! 6. Aggregate: count, median / mean / stddev of HFR and FWHM.
//!
//! Three details in step 5 are load-bearing, and each was wrong once:
//! the moments are Gaussian-weighted rather than flat-aperture, the
//! background subtraction is signed rather than clamped, and pixels are
//! spread over the radial span they cover rather than treated as point
//! samples. Without them the reported FWHM tracked R_max instead of the
//! PSF, and HFR drifted with both R_max and the star's sub-pixel position.
//! See the comments in `measure_component` and `compute_hfr`.

use std::cmp::Ordering;

const FWHM_SIGMA: f64 = 2.354_820_045_030_949_4; // 2 * sqrt(2 * ln(2))
const MAD_TO_SIGMA: f64 = 1.482_602_218_505_602; // 1 / Phi^-1(0.75)

/// Inputs accepted via the WASM bridge / direct Rust callers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StarMetricsOptions {
    pub(crate) sigma_threshold: f64,
    pub(crate) min_size: usize,
    pub(crate) max_size: usize,
    pub(crate) max_radius: f64,
    pub(crate) max_stars_returned: usize,
}

impl Default for StarMetricsOptions {
    fn default() -> Self {
        Self {
            sigma_threshold: 5.0,
            min_size: 3,
            max_size: 1024,
            max_radius: 12.0,
            max_stars_returned: 500,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Star {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) peak: f64,
    pub(crate) flux: f64,
    pub(crate) sigma_x: f64,
    pub(crate) sigma_y: f64,
    pub(crate) fwhm: f64,
    pub(crate) hfr: f64,
    pub(crate) eccentricity: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct StarMetrics {
    pub(crate) background: f64,
    pub(crate) noise: f64,
    pub(crate) threshold: f64,
    pub(crate) stars: Vec<Star>,
}

pub(crate) fn compute_star_metrics(
    image: &[f32],
    width: usize,
    height: usize,
    opts: StarMetricsOptions,
) -> Result<StarMetrics, String> {
    if width == 0 || height == 0 {
        return Err("photometry: empty image".to_string());
    }
    if image.len() != width * height {
        return Err(format!(
            "photometry: expected {} pixels, got {}",
            width * height,
            image.len()
        ));
    }

    let (background, noise) = robust_background(image);
    let threshold = background + opts.sigma_threshold * noise;

    let labels = label_above_threshold(image, width, height, threshold as f32);

    let mut stars = Vec::<Star>::new();
    for component in collect_components(&labels, image, width, height) {
        if component.pixels.len() < opts.min_size || component.pixels.len() > opts.max_size {
            continue;
        }
        if component.touches_edge {
            continue;
        }
        if (component.peak as f64) <= threshold {
            continue;
        }
        if let Some(star) = measure_component(&component, image, width, height, background, opts.max_radius) {
            stars.push(star);
        }
    }

    // Sort by peak descending so the first N are the brightest, which is
    // what UIs typically want when truncating.
    stars.sort_by(|a, b| b.peak.partial_cmp(&a.peak).unwrap_or(Ordering::Equal));

    Ok(StarMetrics {
        background,
        noise,
        threshold,
        stars,
    })
}

fn robust_background(image: &[f32]) -> (f64, f64) {
    // Sample at most ~100k pixels evenly distributed through the image so
    // the median+MAD estimate stays cheap on full-frame sensors.
    let target_samples = 100_000usize;
    let stride = ((image.len() + target_samples - 1) / target_samples).max(1);

    let mut samples: Vec<f32> = image
        .iter()
        .step_by(stride)
        .copied()
        .filter(|v| v.is_finite())
        .collect();

    if samples.is_empty() {
        return (0.0, 0.0);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let median = samples[samples.len() / 2] as f64;

    let mut deviations: Vec<f32> = samples
        .iter()
        .map(|v| ((*v as f64) - median).abs() as f32)
        .collect();
    deviations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let mad = deviations[deviations.len() / 2] as f64;
    let sigma = mad * MAD_TO_SIGMA;
    (median, sigma.max(f64::EPSILON))
}

fn label_above_threshold(image: &[f32], width: usize, height: usize, threshold: f32) -> Vec<u32> {
    // Two-pass union-find connected component labeling, 8-connected.
    let n = width * height;
    let mut labels = vec![0u32; n];
    let mut parent: Vec<u32> = vec![0]; // index 0 is "no label" / background

    let make_set = |parent: &mut Vec<u32>| -> u32 {
        let id = parent.len() as u32;
        parent.push(id);
        id
    };

    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }

    fn union(parent: &mut [u32], a: u32, b: u32) -> u32 {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra == rb {
            return ra;
        }
        if ra < rb {
            parent[rb as usize] = ra;
            ra
        } else {
            parent[ra as usize] = rb;
            rb
        }
    }

    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if !(image[i] > threshold) || !image[i].is_finite() {
                continue;
            }
            let mut neighbours: [u32; 4] = [0, 0, 0, 0];
            let mut count = 0usize;

            // Already-visited neighbours: NW, N, NE, W.
            if y > 0 {
                if x > 0 {
                    let nw = labels[i - width - 1];
                    if nw != 0 {
                        neighbours[count] = nw;
                        count += 1;
                    }
                }
                let n = labels[i - width];
                if n != 0 {
                    neighbours[count] = n;
                    count += 1;
                }
                if x + 1 < width {
                    let ne = labels[i - width + 1];
                    if ne != 0 {
                        neighbours[count] = ne;
                        count += 1;
                    }
                }
            }
            if x > 0 {
                let w = labels[i - 1];
                if w != 0 {
                    neighbours[count] = w;
                    count += 1;
                }
            }

            if count == 0 {
                labels[i] = make_set(&mut parent);
            } else {
                let mut chosen = neighbours[0];
                for k in 1..count {
                    chosen = union(&mut parent, chosen, neighbours[k]);
                }
                labels[i] = chosen;
            }
        }
    }

    // Resolve each label to its root.
    for v in labels.iter_mut() {
        if *v != 0 {
            *v = find(&mut parent, *v);
        }
    }
    labels
}

#[derive(Debug, Default)]
struct Component {
    pixels: Vec<(usize, usize)>, // (x, y)
    peak: f32,
    touches_edge: bool,
}

fn collect_components(
    labels: &[u32],
    image: &[f32],
    width: usize,
    height: usize,
) -> Vec<Component> {
    use std::collections::HashMap;
    let mut map: HashMap<u32, Component> = HashMap::new();

    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let lbl = labels[i];
            if lbl == 0 {
                continue;
            }
            let entry = map.entry(lbl).or_default();
            entry.pixels.push((x, y));
            if image[i] > entry.peak {
                entry.peak = image[i];
            }
            if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
                entry.touches_edge = true;
            }
        }
    }

    map.into_values().collect()
}

fn measure_component(
    component: &Component,
    image: &[f32],
    width: usize,
    height: usize,
    background: f64,
    max_radius: f64,
) -> Option<Star> {
    // Bounding box, then refine centroid using flux-weighted moments
    // over a small box around the brightest pixel.
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0usize, 0usize);
    let mut peak_idx: usize = 0;
    let mut peak_val = f32::NEG_INFINITY;
    for &(x, y) in component.pixels.iter() {
        if x < min_x {
            min_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if x > max_x {
            max_x = x;
        }
        if y > max_y {
            max_y = y;
        }
        let i = y * width + x;
        if image[i] > peak_val {
            peak_val = image[i];
            peak_idx = i;
        }
    }
    let peak_x = (peak_idx % width) as i64;
    let peak_y = (peak_idx / width) as i64;
    let r_box = max_radius.ceil() as i64;
    let xs = (peak_x - r_box).max(0) as usize;
    let xe = (peak_x + r_box).min(width as i64 - 1) as usize;
    let ys = (peak_y - r_box).max(0) as usize;
    let ye = (peak_y + r_box).min(height as i64 - 1) as usize;

    // Flux-weighted centroid using a circular aperture (max_radius) around
    // the peak, with bg subtraction; clamp negative residuals to 0.
    let mut sw = 0.0f64;
    let mut sx = 0.0f64;
    let mut sy = 0.0f64;
    let mut total_flux = 0.0f64;
    for y in ys..=ye {
        for x in xs..=xe {
            let dx = x as f64 - peak_x as f64;
            let dy = y as f64 - peak_y as f64;
            if dx * dx + dy * dy > max_radius * max_radius {
                continue;
            }
            let i = y * width + x;
            let raw = image[i] as f64;
            if !raw.is_finite() {
                continue;
            }
            let v = (raw - background).max(0.0);
            total_flux += v;
            if v <= 0.0 {
                continue;
            }
            sw += v;
            sx += v * x as f64;
            sy += v * y as f64;
        }
    }
    if sw <= 0.0 {
        return None;
    }
    let cx = sx / sw;
    let cy = sy / sw;

    let hfr = compute_hfr(image, width, height, cx, cy, background, max_radius);

    // Adaptive (Gaussian-weighted) second moments.
    //
    // Unweighted moments over a flat aperture of radius max_radius weight
    // every pixel by r^2, and most of the aperture *area* sits in the outer
    // annulus where there is no star left - only background noise clamped to
    // non-negative values, which therefore contributes a large, strictly
    // positive bias. The measured FWHM then grows with max_radius instead of
    // measuring the PSF. Weighting by a Gaussian matched to the source kills
    // that contribution exponentially; the weighting is then divided out:
    //   M_measured^-1 = M_true^-1 + W^-1,  W = sigma_w^2 * I
    let (mut mxx, mut myy, mut mxy) = (0.0f64, 0.0f64, 0.0f64);
    let seed = (hfr / 1.177_410_022_515_474_7).max(0.5);
    let mut sw2 = (seed * seed).clamp(0.25, max_radius * max_radius * 0.25);
    for _ in 0..12 {
        let r_w = (3.0 * sw2.sqrt()).min(max_radius);
        let (mut wxx, mut wyy, mut wxy, mut wsum) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for y in ys..=ye {
            for x in xs..=xe {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                let r2 = dx * dx + dy * dy;
                if r2 > r_w * r_w {
                    continue;
                }
                let raw = image[y * width + x] as f64;
                if !raw.is_finite() {
                    continue;
                }
                let v = (raw - background).max(0.0);
                if v <= 0.0 {
                    continue;
                }
                let w = v * (-0.5 * r2 / sw2).exp();
                wsum += w;
                wxx += w * dx * dx;
                wyy += w * dy * dy;
                wxy += w * dx * dy;
            }
        }
        if wsum <= 0.0 {
            break;
        }
        wxx /= wsum;
        wyy /= wsum;
        wxy /= wsum;
        // Deconvolve the weight: M_true = (M_meas^-1 - W^-1)^-1.
        let det = wxx * wyy - wxy * wxy;
        let (txx, tyy, txy) = if det > 0.0 {
            let (ixx, iyy, ixy) = (wyy / det - 1.0 / sw2, wxx / det - 1.0 / sw2, -wxy / det);
            let idet = ixx * iyy - ixy * ixy;
            if idet > 0.0 && ixx > 0.0 && iyy > 0.0 {
                (iyy / idet, ixx / idet, -ixy / idet)
            } else {
                (wxx, wyy, wxy) // weight too narrow to deconvolve; keep as-is
            }
        } else {
            (wxx, wyy, wxy)
        };
        mxx = txx;
        myy = tyy;
        mxy = txy;
        // Re-match the weight to the current estimate and iterate.
        let next = (0.5 * (txx + tyy)).clamp(0.25, max_radius * max_radius * 0.25);
        if ((next - sw2) / sw2).abs() < 1e-3 {
            break;
        }
        sw2 = next;
    }
    if !(mxx.is_finite() && myy.is_finite()) || mxx <= 0.0 || myy <= 0.0 {
        return None;
    }
    let sigma_x = mxx.max(0.0).sqrt();
    let sigma_y = myy.max(0.0).sqrt();
    let avg_var = 0.5 * (mxx + myy);
    let fwhm = if avg_var > 0.0 {
        FWHM_SIGMA * avg_var.sqrt()
    } else {
        0.0
    };

    // Eccentricity from second-moment ellipse.
    let trace = mxx + myy;
    let det = mxx * myy - mxy * mxy;
    let disc = (trace * trace * 0.25 - det).max(0.0).sqrt();
    let lambda1 = trace * 0.5 + disc;
    let lambda2 = (trace * 0.5 - disc).max(0.0);
    let eccentricity = if lambda1 > 0.0 {
        (1.0 - (lambda2 / lambda1)).max(0.0).sqrt()
    } else {
        0.0
    };

    Some(Star {
        x: cx,
        y: cy,
        peak: peak_val as f64,
        flux: total_flux,
        sigma_x,
        sigma_y,
        fwhm,
        hfr,
        eccentricity,
    })
}

fn compute_hfr(
    image: &[f32],
    width: usize,
    height: usize,
    cx: f64,
    cy: f64,
    background: f64,
    max_radius: f64,
) -> f64 {
    // Bin background-subtracted flux into narrow rings, then walk outward and
    // find the radius at which the running sum crosses half the total.
    //
    // Two details matter for accuracy, and both used to be wrong:
    //
    // * The subtraction is *signed*. Clamping residuals to non-negative
    //   rectifies the background noise into a strictly positive pedestal,
    //   and since ring area grows with r that pedestal piles up in the outer
    //   rings and drags the half-flux radius outward. Letting negative
    //   residuals cancel positive ones keeps the sky at zero in the mean.
    //
    // * A pixel is an area, not a point. Dropping all of a pixel's flux at
    //   the single radius of its centre makes the sampled curve a staircase
    //   whose risers sit at the handful of radii the grid happens to offer
    //   (0, 1, sqrt(2), 2, ... for a star centred on a pixel). The half-flux
    //   level then lands in a gap between risers and the answer snaps to the
    //   edge of that gap, so HFR swung by -9%..+14% purely with the star's
    //   sub-pixel position at sigma = 1.5 px. Spreading each pixel's flux
    //   across the radial span it physically covers, [r - 1/2, r + 1/2],
    //   removes that dependence.
    const SUBBINS: usize = 16; // rings per pixel
    let nbins = ((max_radius.ceil() as usize).max(2) + 1) * SUBBINS;
    let mut ring_flux = vec![0.0f64; nbins + 1];
    let scale = SUBBINS as f64;

    let xs = ((cx - max_radius).floor().max(0.0)) as i64;
    let xe = ((cx + max_radius).ceil().min(width as f64 - 1.0)) as i64;
    let ys = ((cy - max_radius).floor().max(0.0)) as i64;
    let ye = ((cy + max_radius).ceil().min(height as f64 - 1.0)) as i64;

    for y in ys..=ye {
        for x in xs..=xe {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            if r > max_radius {
                continue;
            }
            let i = (y as usize) * width + x as usize;
            let raw = image[i] as f64;
            if !raw.is_finite() {
                continue;
            }
            let v = raw - background;
            // Smear the pixel over [r - 1/2, r + 1/2] with exact fractional
            // overlap, so the result does not depend on where the sub-bin
            // edges happen to fall.
            let lo = (r - 0.5).max(0.0);
            let hi = r + 0.5;
            let span = hi - lo;
            if span <= 0.0 {
                continue;
            }
            let first = (lo * scale).floor() as usize;
            let last = ((hi * scale).ceil() as usize).min(nbins);
            for k in first..=last {
                let bin_lo = k as f64 / scale;
                let bin_hi = (k + 1) as f64 / scale;
                let overlap = hi.min(bin_hi) - lo.max(bin_lo);
                if overlap > 0.0 {
                    ring_flux[k] += v * overlap / span;
                }
            }
        }
    }

    let total: f64 = ring_flux.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    let half = total * 0.5;
    let mut cumulative = 0.0f64;
    for i in 0..=nbins {
        let new_cum = cumulative + ring_flux[i];
        if new_cum >= half {
            // Linear interpolation inside this ring.
            let frac = if ring_flux[i] > 0.0 {
                ((half - cumulative) / ring_flux[i]).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return (i as f64 + frac) / scale;
        }
        cumulative = new_cum;
    }
    max_radius
}

pub(crate) fn metrics_to_json(metrics: &StarMetrics, max_returned: usize) -> String {
    let count = metrics.stars.len();
    let hfrs: Vec<f64> = metrics.stars.iter().map(|s| s.hfr).collect();
    let fwhms: Vec<f64> = metrics.stars.iter().map(|s| s.fwhm).collect();
    let eccs: Vec<f64> = metrics.stars.iter().map(|s| s.eccentricity).collect();

    let (hfr_med, hfr_mean, hfr_std) = stats(&hfrs);
    let (fwhm_med, fwhm_mean, fwhm_std) = stats(&fwhms);
    let (ecc_med, ecc_mean, _) = stats(&eccs);

    let limit = count.min(max_returned);
    let mut out = String::from("{");
    out.push_str(&format!("\"count\":{},", count));
    out.push_str(&format!("\"background\":{},", finite(metrics.background)));
    out.push_str(&format!("\"noise\":{},", finite(metrics.noise)));
    out.push_str(&format!("\"threshold\":{},", finite(metrics.threshold)));
    out.push_str(&format!(
        "\"hfr\":{{\"median\":{},\"mean\":{},\"stddev\":{}}},",
        finite(hfr_med),
        finite(hfr_mean),
        finite(hfr_std)
    ));
    out.push_str(&format!(
        "\"fwhm\":{{\"median\":{},\"mean\":{},\"stddev\":{}}},",
        finite(fwhm_med),
        finite(fwhm_mean),
        finite(fwhm_std)
    ));
    out.push_str(&format!(
        "\"eccentricity\":{{\"median\":{},\"mean\":{}}},",
        finite(ecc_med),
        finite(ecc_mean)
    ));
    out.push_str(&format!("\"returned\":{},", limit));
    out.push_str("\"stars\":[");
    for (i, star) in metrics.stars.iter().take(limit).enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('{');
        out.push_str(&format!("\"x\":{},", finite(star.x)));
        out.push_str(&format!("\"y\":{},", finite(star.y)));
        out.push_str(&format!("\"peak\":{},", finite(star.peak)));
        out.push_str(&format!("\"flux\":{},", finite(star.flux)));
        out.push_str(&format!("\"hfr\":{},", finite(star.hfr)));
        out.push_str(&format!("\"fwhm\":{},", finite(star.fwhm)));
        out.push_str(&format!("\"sigmaX\":{},", finite(star.sigma_x)));
        out.push_str(&format!("\"sigmaY\":{},", finite(star.sigma_y)));
        out.push_str(&format!("\"eccentricity\":{}", finite(star.eccentricity)));
        out.push('}');
    }
    out.push_str("],\"algorithm\":\"fixi-photometry-v1\"}");
    out
}

fn finite(v: f64) -> String {
    if v.is_finite() {
        format!("{}", v)
    } else {
        "null".to_string()
    }
}

fn stats(values: &[f64]) -> (f64, f64, f64) {
    if values.is_empty() {
        return (f64::NAN, f64::NAN, f64::NAN);
    }
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return (f64::NAN, f64::NAN, f64::NAN);
    }
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let n = sorted.len() as f64;
    let mean = sorted.iter().sum::<f64>() / n;
    let var = sorted.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    (median, mean, var.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn add_gaussian(image: &mut [f32], width: usize, cx: f64, cy: f64, sigma: f64, peak: f64) {
        let r = (4.0 * sigma).ceil() as i64;
        let height = image.len() / width;
        let xc = cx as i64;
        let yc = cy as i64;
        for dy in -r..=r {
            for dx in -r..=r {
                let x = xc + dx;
                let y = yc + dy;
                if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
                    continue;
                }
                let dxd = x as f64 - cx;
                let dyd = y as f64 - cy;
                let v = peak * (-(dxd * dxd + dyd * dyd) / (2.0 * sigma * sigma)).exp();
                let i = y as usize * width + x as usize;
                image[i] += v as f32;
            }
        }
    }

    /// Deterministic gaussian deviates (Box-Muller over a xorshift stream) so
    /// the noisy tests below are reproducible without a dev-dependency.
    struct Rng(u64);
    impl Rng {
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn uniform(&mut self) -> f64 {
            ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
        }
        fn normal(&mut self) -> f64 {
            let u1 = self.uniform().max(1e-12);
            let u2 = self.uniform();
            (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
        }
    }

    /// A noisy field of identical Gaussian stars, at the statistics of a real
    /// sub-frame (background 1188 ADU, read+sky noise sigma ~6 ADU).
    fn noisy_star_field(sigma_truth: f64, seed: u64) -> (Vec<f32>, usize, usize) {
        noisy_star_field_with_noise(sigma_truth, 5.93, seed)
    }

    fn noisy_star_field_with_noise(
        sigma_truth: f64,
        noise: f64,
        seed: u64,
    ) -> (Vec<f32>, usize, usize) {
        let (width, height) = (512usize, 512usize);
        let mut rng = Rng(seed);
        let mut image = vec![0.0f32; width * height];
        for p in image.iter_mut() {
            *p = (1188.0 + noise * rng.normal()) as f32;
        }
        let step = 48usize;
        let mut y = step;
        while y < height - step {
            let mut x = step;
            while x < width - step {
                let flux = 2.0e3 * (100.0f64).powf(rng.uniform());
                let peak = flux / (2.0 * PI * sigma_truth * sigma_truth);
                add_gaussian(
                    &mut image,
                    width,
                    x as f64 + rng.uniform(),
                    y as f64 + rng.uniform(),
                    sigma_truth,
                    peak,
                );
                x += step;
            }
            y += step;
        }
        (image, width, height)
    }

    fn median_of(mut v: Vec<f64>) -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        v[v.len() / 2]
    }

    /// Regression test for the flat-aperture moment bias.
    ///
    /// Background noise clamped to non-negative values leaves a positive
    /// pedestal across the whole aperture. Unweighted moments weight that
    /// pedestal by r^2, and since most of a disc's area sits in its outer
    /// annulus, the sky rather than the star used to set the answer: the
    /// reported FWHM grew with max_radius (+22% at R=12, +126% at R=20 for a
    /// sigma=1.767 px PSF) while HFR stayed put, so FWHM/HFR ran up to ~3
    /// where a Gaussian demands exactly 2.
    ///
    /// The measured FWHM must be a property of the PSF, not of the aperture
    /// we happened to measure it in.
    #[test]
    fn fwhm_is_independent_of_max_radius_under_realistic_noise() {
        let sigma_truth = 1.767f64; // FWHM 4.16 px, HFR 2.08 px
        let expected_fwhm = FWHM_SIGMA * sigma_truth;
        let (image, width, height) = noisy_star_field(sigma_truth, 0x2545_F491_4F6C_DD1D);

        for max_radius in [8.0f64, 12.0, 20.0] {
            let opts = StarMetricsOptions {
                sigma_threshold: 5.0,
                min_size: 3,
                max_size: 1024,
                max_radius,
                max_stars_returned: 5000,
            };
            let metrics = compute_star_metrics(&image, width, height, opts).expect("metrics");
            assert!(
                metrics.stars.len() > 30,
                "expected a populated field at R={max_radius}, got {}",
                metrics.stars.len()
            );

            let fwhm = median_of(metrics.stars.iter().map(|s| s.fwhm).collect());
            let hfr = median_of(metrics.stars.iter().map(|s| s.hfr).collect());

            assert!(
                (fwhm - expected_fwhm).abs() / expected_fwhm < 0.10,
                "median FWHM at max_radius={max_radius}: got {fwhm:.3}, expected ~{expected_fwhm:.3}"
            );
            // The Gaussian identity FWHM = 2 * HFR is the cross-check that
            // originally exposed the bug in the field.
            let ratio = fwhm / hfr;
            assert!(
                (1.90..=2.10).contains(&ratio),
                "FWHM/HFR at max_radius={max_radius}: got {ratio:.2} (FWHM {fwhm:.3}, HFR {hfr:.3}), \
                 a Gaussian PSF requires 2.00"
            );
        }
    }

    /// Regression test for the two HFR biases.
    ///
    /// (1) Clamping background residuals to non-negative rectified the sky
    /// noise into a positive pedestal; ring area grows with r, so the
    /// pedestal accumulated outward and HFR crept up with max_radius
    /// (2.11 -> 2.35 over R = 8..20 against a truth of 2.08).
    ///
    /// (2) One-pixel rings placed a pixel centred at r anywhere in
    /// [floor(r), floor(r)+1), biasing every pixel outward by up to half a
    /// pixel - worth about +16% on a sigma=1.6 PSF even with no noise at all.
    #[test]
    fn hfr_is_unbiased_and_independent_of_max_radius() {
        let sigma_truth = 1.767f64;
        let expected_hfr = sigma_truth * (2.0f64 * 2.0f64.ln()).sqrt(); // 2.080 px

        // Both with and without noise: (2) must hold even on a clean frame.
        for (label, noise) in [("noiseless", 0.0f64), ("noisy", 5.93)] {
            let (image, width, height) = noisy_star_field_with_noise(
                sigma_truth,
                noise,
                0x5DEE_CE66_D0F1_1EE5,
            );
            for max_radius in [8.0f64, 12.0, 20.0] {
                let opts = StarMetricsOptions {
                    sigma_threshold: 5.0,
                    min_size: 3,
                    max_size: 1024,
                    max_radius,
                    max_stars_returned: 5000,
                };
                let metrics = compute_star_metrics(&image, width, height, opts).expect("metrics");
                assert!(metrics.stars.len() > 30, "{label}: sparse field at R={max_radius}");
                let hfr = median_of(metrics.stars.iter().map(|s| s.hfr).collect());
                assert!(
                    (hfr - expected_hfr).abs() / expected_hfr < 0.05,
                    "{label}: median HFR at max_radius={max_radius}: got {hfr:.3}, \
                     expected ~{expected_hfr:.3}"
                );
            }
        }
    }

    /// HFR must not depend on where the star happens to land within a pixel.
    ///
    /// Treating each pixel as a point sample at the radius of its centre made
    /// the sampled growth curve a staircase with risers only at the radii the
    /// grid offers. At sigma = 1.5 px the half-flux level fell in a gap
    /// between risers, and HFR swung from -8.8% (star on a pixel corner) to
    /// +13.9% (star on a pixel centre) - pure sampling phase, no noise.
    #[test]
    fn hfr_does_not_depend_on_sub_pixel_phase() {
        for sigma_truth in [1.5f64, 2.5] {
            let expected = sigma_truth * (2.0f64 * 2.0f64.ln()).sqrt();
            let mut seen: Vec<f64> = Vec::new();
            for k in 0..=8 {
                let phase = k as f64 / 16.0; // 0 .. 0.5 px, centre to corner
                let (width, height) = (64usize, 64usize);
                let mut image = vec![100.0f32; width * height];
                add_gaussian(&mut image, width, 32.0 + phase, 32.0 + phase, sigma_truth, 5000.0);
                let opts = StarMetricsOptions {
                    sigma_threshold: 5.0,
                    min_size: 3,
                    max_size: 1024,
                    max_radius: 8.0,
                    max_stars_returned: 10,
                };
                let metrics = compute_star_metrics(&image, width, height, opts).expect("metrics");
                assert_eq!(metrics.stars.len(), 1, "sigma={sigma_truth} phase={phase}");
                let hfr = metrics.stars[0].hfr;
                assert!(
                    (hfr - expected).abs() / expected < 0.04,
                    "sigma={sigma_truth} phase={phase}: HFR {hfr:.3}, expected ~{expected:.3}"
                );
                seen.push(hfr);
            }
            let lo = seen.iter().cloned().fold(f64::INFINITY, f64::min);
            let hi = seen.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (hi - lo) / expected < 0.03,
                "sigma={sigma_truth}: HFR swings {lo:.3}..{hi:.3} across sub-pixel phase"
            );
        }
    }

    /// The recovered FWHM must track the PSF it is given, across the range of
    /// seeing and focus a telescope actually delivers.
    #[test]
    fn fwhm_tracks_psf_width_under_realistic_noise() {
        for (i, sigma_truth) in [1.0f64, 1.767, 2.5, 4.0].into_iter().enumerate() {
            let expected_fwhm = FWHM_SIGMA * sigma_truth;
            let (image, width, height) = noisy_star_field(sigma_truth, 0x9E37_79B9_7F4A_7C15 + i as u64);
            let opts = StarMetricsOptions {
                max_radius: 12.0,
                max_stars_returned: 5000,
                ..Default::default()
            };
            let metrics = compute_star_metrics(&image, width, height, opts).expect("metrics");
            let fwhm = median_of(metrics.stars.iter().map(|s| s.fwhm).collect());
            assert!(
                (fwhm - expected_fwhm).abs() / expected_fwhm < 0.10,
                "sigma={sigma_truth}: median FWHM {fwhm:.3}, expected ~{expected_fwhm:.3}"
            );
        }
    }

    #[test]
    fn detects_synthetic_stars_and_recovers_fwhm() {
        let width = 128usize;
        let height = 128usize;
        let mut image = vec![100.0f32; width * height];
        // Background noise replaced by a constant pedestal; MAD will be ~0.
        // Sprinkle a few well-separated synthetic stars with sigma=1.5 px.
        let truth: [(f64, f64, f64); 4] = [
            (32.0, 32.0, 5000.0),
            (96.0, 32.0, 3000.0),
            (32.0, 96.0, 2000.0),
            (96.0, 96.0, 1500.0),
        ];
        let sigma_truth = 1.5;
        for (cx, cy, peak) in truth.iter() {
            add_gaussian(&mut image, width, *cx, *cy, sigma_truth, *peak);
        }
        let opts = StarMetricsOptions {
            sigma_threshold: 5.0,
            min_size: 3,
            max_size: 1024,
            max_radius: 8.0,
            max_stars_returned: 100,
        };
        let metrics = compute_star_metrics(&image, width, height, opts).expect("metrics");
        assert_eq!(metrics.stars.len(), 4, "should detect all 4 stars");
        let expected_fwhm = FWHM_SIGMA * sigma_truth;
        for star in metrics.stars.iter() {
            // FWHM accuracy on a clean Gaussian should be within ~10%.
            assert!(
                (star.fwhm - expected_fwhm).abs() / expected_fwhm < 0.15,
                "FWHM off: got {}, expected ~{}",
                star.fwhm,
                expected_fwhm
            );
            // HFR for a 2D Gaussian: sigma * sqrt(2 * ln 2) ~= 1.1774 * sigma.
            let expected_hfr = sigma_truth * (2.0_f64 * 2.0_f64.ln()).sqrt();
            assert!(
                (star.hfr - expected_hfr).abs() / expected_hfr < 0.08,
                "HFR off: got {}, expected ~{}",
                star.hfr,
                expected_hfr
            );
        }
    }

    #[test]
    fn flat_image_returns_zero_stars() {
        let width = 64usize;
        let height = 64usize;
        let image = vec![42.0f32; width * height];
        let metrics = compute_star_metrics(&image, width, height, StarMetricsOptions::default())
            .expect("metrics");
        assert_eq!(metrics.stars.len(), 0);
    }

    #[test]
    fn rejects_hot_pixel_below_min_size() {
        let width = 32usize;
        let height = 32usize;
        let mut image = vec![10.0f32; width * height];
        image[16 * width + 16] = 5000.0; // single hot pixel
        let metrics = compute_star_metrics(&image, width, height, StarMetricsOptions::default())
            .expect("metrics");
        assert_eq!(metrics.stars.len(), 0, "hot pixel should be rejected");
    }

    #[test]
    fn json_output_shape() {
        let width = 64usize;
        let height = 64usize;
        let mut image = vec![100.0f32; width * height];
        add_gaussian(&mut image, width, 32.0, 32.0, 2.0, 4000.0);
        let metrics = compute_star_metrics(&image, width, height, StarMetricsOptions::default())
            .expect("metrics");
        let json = metrics_to_json(&metrics, 100);
        assert!(json.contains("\"count\":1"));
        assert!(json.contains("\"hfr\""));
        assert!(json.contains("\"fwhm\""));
        assert!(json.contains("\"algorithm\":\"fixi-photometry-v1\""));
    }
}
