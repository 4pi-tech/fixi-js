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
//! 5. Per-star measurement: flux-weighted centroid, central second
//!    moments, FWHM = 2 sqrt(2 ln 2) * sigma, HFR by walking concentric
//!    rings up to R_max and interpolating to half the enclosed flux.
//! 6. Aggregate: count, median / mean / stddev of HFR and FWHM.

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

    // Second moments around the centroid, then sigma + FWHM.
    let mut mxx = 0.0f64;
    let mut myy = 0.0f64;
    let mut mxy = 0.0f64;
    let mut wsum = 0.0f64;
    for y in ys..=ye {
        for x in xs..=xe {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            if dx * dx + dy * dy > max_radius * max_radius {
                continue;
            }
            let i = y * width + x;
            let raw = image[i] as f64;
            if !raw.is_finite() {
                continue;
            }
            let v = (raw - background).max(0.0);
            if v <= 0.0 {
                continue;
            }
            wsum += v;
            mxx += v * dx * dx;
            myy += v * dy * dy;
            mxy += v * dx * dy;
        }
    }
    if wsum <= 0.0 {
        return None;
    }
    mxx /= wsum;
    myy /= wsum;
    mxy /= wsum;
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

    let hfr = compute_hfr(image, width, height, cx, cy, background, max_radius);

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
    // Bin bg-subtracted, clamped flux into 1-pixel-wide rings; then walk
    // outward summing flux and find the radius at which the running sum
    // crosses half of the ring-total.
    let nbins = (max_radius.ceil() as usize).max(2);
    let mut ring_flux = vec![0.0f64; nbins + 1];

    let r_box = max_radius.ceil() as i64;
    let xs = ((cx - max_radius).floor().max(0.0)) as i64;
    let xe = ((cx + max_radius).ceil().min(width as f64 - 1.0)) as i64;
    let ys = ((cy - max_radius).floor().max(0.0)) as i64;
    let ye = ((cy + max_radius).ceil().min(height as f64 - 1.0)) as i64;
    let _ = r_box; // r_box was for symmetry with the centroid step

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
            let v = (raw - background).max(0.0);
            let bin = r.floor() as usize;
            if bin <= nbins {
                ring_flux[bin] += v;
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
            let needed = half - cumulative;
            let frac = if ring_flux[i] > 0.0 {
                needed / ring_flux[i]
            } else {
                0.0
            };
            return i as f64 + frac;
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
                (star.hfr - expected_hfr).abs() / expected_hfr < 0.25,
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

    #[allow(dead_code)]
    fn _silence_pi(_: f64) {
        let _ = PI;
    }
}
