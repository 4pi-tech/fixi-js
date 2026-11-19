//! Star detection and HFR / FWHM measurement on a planar f32 image.
//!
//! The algorithm is intentionally simple and fast. It is intended for "is
//! the focus good?" feedback, not for survey-grade photometry, but it has to
//! survive raw, uncalibrated frames: gradients, bright extended objects, and
//! a dense population of hot pixels with a long bright tail.
//!
//! Pipeline:
//! 1. Local background: sigma-clipped median on a ~64 px mesh, 3x3 median
//!    over the mesh, bilinear interpolation. Subtracted from the image.
//! 2. Cosmetics: a 3x3 median of the residual is the detection input;
//!    isolated hot pixels never reach the detector. The image used for
//!    measurement only loses pixels that are far above their 3x3 median and
//!    more than twice it, which a sampled PSF is not at its peak.
//! 3. Matched filter: Gaussian smoothing (sigma 1.5 px) of the median image.
//! 4. Local noise: on the same mesh, the level (P50) and the bright-side
//!    spread ((P97.7 - P50) / 2) of the filtered image, with bright sources
//!    (10 sigma against the P84 core) masked out first. Equal to sigma for
//!    Gaussian noise, but it follows the heavy bright tail of raw frames,
//!    where MAD (symmetric, core-only) sits far below it.
//! 5. 8-connected component labeling on pixels whose significance
//!    (filtered - level) / noise exceeds sigma_threshold, using union-find.
//! 6. Per-component filtering: minimum and maximum size, no edge contact.
//! 7. Per-star measurement on the cleaned residual: flux-weighted centroid,
//!    HFR by accumulating signed background-subtracted flux into sub-pixel
//!    rings and interpolating to half the enclosed flux, then adaptive
//!    (Gaussian-weighted) second moments seeded from that HFR, giving
//!    FWHM = 2 sqrt(2 ln 2) * sigma. Measurements with FWHM < 1 px or with
//!    HFR > max_radius / 2 (flux spread evenly over the aperture: noise or
//!    nebulosity) are rejected.
//! 8. Aggregate: count, median / mean / stddev of HFR and FWHM.
//!
//! v1 used a single global median + MAD threshold on the raw pixels with no
//! smoothing. On a raw 2048x2048 frame of M57 (one pixel in eight carrying
//! hot-pixel excess) it reported 45868 "stars" for ~185 real ones; see the
//! `raw_frame_*` test and test/photometry.test.js.
//!
//! Three details in step 7 are load-bearing, and each was wrong once:
//! the moments are Gaussian-weighted rather than flat-aperture, the
//! background subtraction is signed rather than clamped, and pixels are
//! spread over the radial span they cover rather than treated as point
//! samples. Without them the reported FWHM tracked R_max instead of the
//! PSF, and HFR drifted with both R_max and the star's sub-pixel position.
//! See the comments in `measure_component` and `compute_hfr`.

use std::cmp::Ordering;

use crate::error::{Error, Warning};

const FWHM_SIGMA: f64 = 2.354_820_045_030_949_4; // 2 * sqrt(2 * ln(2))
const MAD_TO_SIGMA: f64 = 1.482_602_218_505_602; // 1 / Phi^-1(0.75)

/// Options for [`star_metrics`].
#[derive(Debug, Clone, Copy)]
pub struct StarMetricsOptions {
    /// Detection threshold, in noise sigma above the local level.
    pub sigma_threshold: f64,
    /// Components with fewer pixels are rejected (hot pixels).
    pub min_size: usize,
    /// Components with more pixels are rejected (saturated / extended).
    pub max_size: usize,
    /// Aperture radius (px) for centroid, HFR and moments.
    pub max_radius: f64,
    /// Cap on the per-star list a caller reports; all stars are measured.
    pub max_stars_returned: usize,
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

/// One measured star.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Star {
    /// Centroid, x (px, 0-based).
    pub x: f64,
    /// Centroid, y (px, 0-based).
    pub y: f64,
    /// Peak value, image units.
    pub peak: f64,
    /// Background-subtracted flux in the aperture.
    pub flux: f64,
    /// Second-moment sigma along x (px).
    pub sigma_x: f64,
    /// Second-moment sigma along y (px).
    pub sigma_y: f64,
    /// Full width at half maximum (px).
    pub fwhm: f64,
    /// Half-flux radius (px).
    pub hfr: f64,
    /// Eccentricity of the second-moment ellipse.
    pub eccentricity: f64,
}

/// Result of [`star_metrics`].
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct StarMetrics {
    /// Median background level (NaN when nothing was measured).
    pub background: f64,
    /// Robust noise sigma of the background-subtracted image.
    pub noise: f64,
    /// Detection threshold in image units.
    pub threshold: f64,
    /// Measured stars, brightest peak first.
    pub stars: Vec<Star>,
    /// Candidates dropped because a NaN pixel fell inside their aperture.
    pub rejected_nan: usize,
    /// Non-fatal anomalies.
    pub warnings: Vec<Warning>,
}

/// Below this many finite pixels there is nothing to measure.
const MIN_FINITE_PIXELS: usize = 16;

/// Detects stars and measures HFR / FWHM on a `width` x `height` image
/// (row-major, x fastest). NaN pixels are ignored; a star with a NaN pixel in
/// its aperture is rejected and counted in [`StarMetrics::rejected_nan`].
pub fn star_metrics(
    image: &[f32],
    width: usize,
    height: usize,
    opts: &StarMetricsOptions,
) -> Result<StarMetrics, Error> {
    compute_star_metrics(image, width, height, *opts).map_err(Error::InvalidArgument)
}

/// [`star_metrics`] on f64 pixels ([`crate::OutputType::F64`]).
///
/// The detector works in f32. Converting f64 pixels directly would lose the
/// background's low digits when it is large (a 1e6 ADU level keeps ~0.06 ADU
/// of resolution in f32), so a reference level, the median of a sample of
/// the finite pixels, is subtracted in f64 first and added back to the
/// absolute results (background, threshold, peaks). Flux, HFR, FWHM and
/// shapes are background-relative and come out unchanged.
pub fn star_metrics_f64(
    image: &[f64],
    width: usize,
    height: usize,
    opts: &StarMetricsOptions,
) -> Result<StarMetrics, Error> {
    let level = reference_level(image);
    let shifted: Vec<f32> = image.iter().map(|&v| (v - level) as f32).collect();
    let mut metrics = star_metrics(&shifted, width, height, opts)?;
    metrics.background += level;
    metrics.threshold += level;
    for star in metrics.stars.iter_mut() {
        star.peak += level;
    }
    Ok(metrics)
}

/// Median of up to ~10 000 finite pixels, 0 when there is none.
fn reference_level(image: &[f64]) -> f64 {
    let stride = (image.len() / 10_000).max(1);
    let mut sample: Vec<f64> = image.iter().step_by(stride).copied().filter(|v| v.is_finite()).collect();
    if sample.is_empty() {
        return 0.0;
    }
    let mid = sample.len() / 2;
    let (_, m, _) = sample.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    *m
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

    let finite_pixels = image.iter().filter(|v| v.is_finite()).count();
    if finite_pixels < MIN_FINITE_PIXELS {
        return Ok(StarMetrics {
            background: f64::NAN,
            noise: f64::NAN,
            threshold: f64::NAN,
            stars: Vec::new(),
            rejected_nan: 0,
            warnings: vec![Warning::new(
                "too_few_finite_pixels",
                None,
                format!(
                    "photometry: only {} finite pixels out of {}, need at least {}",
                    finite_pixels,
                    image.len(),
                    MIN_FINITE_PIXELS
                ),
            )],
        });
    }

    // 1. Local background, subtracted. NaNs stay NaN.
    let bg_map = background_map(image, width, height);
    let residual: Vec<f32> = image
        .iter()
        .zip(bg_map.iter())
        .map(|(v, b)| v - b)
        .collect();
    let background = median_finite(&bg_map).unwrap_or(0.0);
    let noise = robust_sigma(&residual);

    // 2. Cosmetic pass. The 3x3 median removes isolated hot pixels (and
    //    pairs and triplets of them) from the detection image. The image we
    //    measure on only loses pixels that are both far above their local
    //    median and more than twice it, which a sampled PSF never is at its
    //    peak (see HOT_PIXEL_RATIO).
    let med = median3x3(&residual, width, height);
    let clean: Vec<f32> = residual
        .iter()
        .zip(med.iter())
        .map(|(&r, &m)| {
            let excess = (r - m) as f64;
            if r.is_finite()
                && m.is_finite()
                && excess > HOT_PIXEL_SIGMA * noise
                && m < HOT_PIXEL_RATIO * r
            {
                m
            } else {
                r
            }
        })
        .collect();

    // 3. Matched filter, then a local noise map measured on the bright side
    //    of the filtered image's own distribution.
    let detect = gaussian_smooth(&med, width, height, DETECT_KERNEL_SIGMA);
    let noise_floor = (background.abs() * NOISE_FLOOR_REL).max(1e-12) as f32;
    // Bright sources are masked first: in a crowded cell they cover more
    // than the 2.3% of pixels the noise quantile reads, and would inflate it.
    let source_mask = bright_source_mask(&detect, width, height, noise_floor);
    let (level_map, noise_map) = upper_noise_map(
        &detect,
        Some(&source_mask),
        width,
        height,
        0.977_249_868,
        2.0,
    );
    let significance: Vec<f32> = detect
        .iter()
        .zip(level_map.iter().zip(noise_map.iter()))
        .map(|(&d, (&l, &n))| (d - l) / n.max(noise_floor))
        .collect();
    let detection_noise = median_finite(&noise_map)
        .unwrap_or(0.0)
        .max(noise_floor as f64);
    let threshold = background + opts.sigma_threshold * detection_noise;

    // 4. Connected components above the threshold, measured on the cleaned
    //    background-subtracted image.
    let labels = label_above_threshold(&significance, width, height, opts.sigma_threshold as f32);

    let mut stars = Vec::<Star>::new();
    let mut rejected_nan = 0usize;
    for component in collect_components(&labels, &clean, width, height) {
        if component.pixels.len() < opts.min_size || component.pixels.len() > opts.max_size {
            continue;
        }
        if component.touches_edge {
            continue;
        }
        if !(component.peak > 0.0) {
            continue;
        }
        let measured =
            match measure_component(&component, &clean, width, height, 0.0, opts.max_radius) {
                Measurement::Star(star) => Some(star),
                Measurement::NanInAperture => {
                    // Never interpolate over undefined pixels: the HFR and
                    // moments of a star with a hole in it are not its own.
                    rejected_nan += 1;
                    None
                }
                Measurement::Rejected => None,
            };
        if let Some(mut star) = measured {
            // A PSF narrower than this is a cosmic ray or a hot-pixel cluster
            // that survived the median, not a star.
            if !(star.fwhm >= MIN_FWHM) || !(star.hfr > 0.0) {
                continue;
            }
            // Half the flux must sit well inside the measurement aperture.
            // Noise and extended emission fill it evenly, which drives HFR
            // to ~0.7 * max_radius (a flat disc); a star that big is not
            // measurable at this max_radius anyway.
            if star.hfr > MAX_HFR_FRACTION * opts.max_radius {
                continue;
            }
            // Report the peak in image units, as before.
            let px = (star.x.round() as usize).min(width - 1);
            let py = (star.y.round() as usize).min(height - 1);
            star.peak += bg_map[py * width + px] as f64;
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
        rejected_nan,
        warnings: Vec::new(),
    })
}

enum Measurement {
    Star(Star),
    /// A NaN pixel lies inside the measurement aperture.
    NanInAperture,
    Rejected,
}

/// Whether any pixel within `radius` of (cx, cy) is not finite.
fn has_non_finite_within(
    image: &[f32],
    width: usize,
    height: usize,
    cx: f64,
    cy: f64,
    radius: f64,
) -> bool {
    let xs = (cx - radius).floor().max(0.0) as usize;
    let ys = (cy - radius).floor().max(0.0) as usize;
    let xe = ((cx + radius).ceil().max(0.0) as usize).min(width - 1);
    let ye = ((cy + radius).ceil().max(0.0) as usize).min(height - 1);
    let r2 = radius * radius;
    for y in ys..=ye {
        let dy = y as f64 - cy;
        for x in xs..=xe {
            let dx = x as f64 - cx;
            if dx * dx + dy * dy <= r2 && !image[y * width + x].is_finite() {
                return true;
            }
        }
    }
    false
}

/// Background mesh cell size in pixels (target; cells are evenly split).
const MESH_CELL: usize = 64;
/// Gaussian sigma (px) of the detection matched filter.
const DETECT_KERNEL_SIGMA: f64 = 1.5;
/// A pixel is a hot pixel when it is this many sigma above its 3x3 median...
const HOT_PIXEL_SIGMA: f64 = 5.0;
/// ...and that median is below this fraction of it. For a Gaussian PSF with
/// sigma >= 0.85 px the 3x3 median at the peak is >= 0.5 of the peak.
const HOT_PIXEL_RATIO: f32 = 0.5;
/// Components measuring narrower than this are rejected.
const MIN_FWHM: f64 = 1.0;
/// First-pass significance (against core-only noise) above which a source
/// is masked out of the noise estimate.
const MASK_SIGMA: f32 = 10.0;
/// Extra pixels the source mask is grown by, beyond half the source extent.
const MASK_GROW: usize = 4;
/// Components whose HFR exceeds this fraction of max_radius are rejected.
const MAX_HFR_FRACTION: f64 = 0.5;
/// Noise floor relative to the background level, so noiseless (synthetic)
/// frames do not divide by zero and f32 rounding is not "signal".
const NOISE_FLOOR_REL: f64 = 8.0 * f32::EPSILON as f64;

/// Even split of `n` pixels into cells of roughly `MESH_CELL`.
fn mesh_edges(n: usize) -> Vec<usize> {
    let cells = ((n as f64 / MESH_CELL as f64).round() as usize).max(1);
    (0..=cells).map(|i| i * n / cells).collect()
}

/// Smooth a mesh with a 3x3 median (edge cells use their available
/// neighbours) and interpolate it bilinearly between cell centres.
fn expand_mesh(mesh: &[f64], xe: &[usize], ye: &[usize], width: usize, height: usize) -> Vec<f32> {
    let nx = xe.len() - 1;
    let ny = ye.len() - 1;
    let mut smooth = vec![0.0f64; nx * ny];
    let mut buf: Vec<f64> = Vec::with_capacity(9);
    for j in 0..ny {
        for i in 0..nx {
            buf.clear();
            for jj in j.saturating_sub(1)..=(j + 1).min(ny - 1) {
                for ii in i.saturating_sub(1)..=(i + 1).min(nx - 1) {
                    let v = mesh[jj * nx + ii];
                    if v.is_finite() {
                        buf.push(v);
                    }
                }
            }
            smooth[j * nx + i] = if buf.is_empty() {
                f64::NAN
            } else {
                buf.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
                let n = buf.len();
                if n % 2 == 1 {
                    buf[n / 2]
                } else {
                    0.5 * (buf[n / 2 - 1] + buf[n / 2])
                }
            };
        }
    }
    // Fill cells with no finite data from the mesh median.
    let fill = {
        let mut v: Vec<f64> = smooth.iter().copied().filter(|v| v.is_finite()).collect();
        if v.is_empty() {
            0.0
        } else {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            v[v.len() / 2]
        }
    };
    for v in smooth.iter_mut() {
        if !v.is_finite() {
            *v = fill;
        }
    }

    let centres = |edges: &[usize]| -> Vec<f64> {
        edges
            .windows(2)
            .map(|w| 0.5 * (w[0] + w[1]) as f64 - 0.5)
            .collect()
    };
    let cx = centres(xe);
    let cy = centres(ye);
    // Index of the lower bracketing centre and the interpolation weight.
    let bracket = |c: &[f64], p: f64| -> (usize, usize, f64) {
        if c.len() == 1 || p <= c[0] {
            return (0, 0, 0.0);
        }
        let last = c.len() - 1;
        if p >= c[last] {
            return (last, last, 0.0);
        }
        let mut k = 0;
        while c[k + 1] < p {
            k += 1;
        }
        (k, k + 1, (p - c[k]) / (c[k + 1] - c[k]))
    };
    let xb: Vec<(usize, usize, f64)> = (0..width).map(|x| bracket(&cx, x as f64)).collect();
    let mut out = vec![0.0f32; width * height];
    for y in 0..height {
        let (j0, j1, ty) = bracket(&cy, y as f64);
        for x in 0..width {
            let (i0, i1, tx) = xb[x];
            let a = smooth[j0 * nx + i0];
            let b = smooth[j0 * nx + i1];
            let c = smooth[j1 * nx + i0];
            let d = smooth[j1 * nx + i1];
            let top = if a == b { a } else { a + (b - a) * tx };
            let bot = if c == d { c } else { c + (d - c) * tx };
            out[y * width + x] = (if top == bot {
                top
            } else {
                top + (bot - top) * ty
            }) as f32;
        }
    }
    out
}

/// Per-pixel background: sigma-clipped median on a mesh, median-smoothed,
/// bilinearly interpolated. A single global level cannot follow vignetting,
/// gradients or the glow around a bright extended object, and every pixel of
/// such a structure that crosses a global threshold used to become a "star".
fn background_map(image: &[f32], width: usize, height: usize) -> Vec<f32> {
    let xe = mesh_edges(width);
    let ye = mesh_edges(height);
    let (nx, ny) = (xe.len() - 1, ye.len() - 1);
    let mut mesh = vec![f64::NAN; nx * ny];
    let mut cell: Vec<f32> = Vec::with_capacity(MESH_CELL * MESH_CELL * 2);
    for j in 0..ny {
        for i in 0..nx {
            cell.clear();
            for y in ye[j]..ye[j + 1] {
                let row = &image[y * width + xe[i]..y * width + xe[i + 1]];
                cell.extend(row.iter().copied().filter(|v| v.is_finite()));
            }
            mesh[j * nx + i] = clipped_median(&mut cell);
        }
    }
    expand_mesh(&mesh, &xe, &ye, width, height)
}

/// Median after three rounds of 3-sigma (MAD) clipping. NaN when empty.
fn clipped_median(values: &mut Vec<f32>) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    for _ in 0..3 {
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        let m = values[values.len() / 2] as f64;
        let mut dev: Vec<f32> = values
            .iter()
            .map(|v| ((*v as f64) - m).abs() as f32)
            .collect();
        dev.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        let s = dev[dev.len() / 2] as f64 * MAD_TO_SIGMA;
        if s <= 0.0 {
            return m;
        }
        let before = values.len();
        values.retain(|v| ((*v as f64) - m).abs() <= 3.0 * s);
        if values.len() == before || values.is_empty() {
            break;
        }
    }
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    values[values.len() / 2] as f64
}

/// Per-pixel detection level and noise: on each mesh cell, the median of the
/// filtered image (P50) and its spread on the *bright* side, read at the
/// quantile `upper_q` and scaled to sigma (`(q(upper_q) - P50) / z`, exact
/// for Gaussian noise). Pixels flagged in `mask` are left out; a cell with
/// too few unmasked pixels falls back to all of them.
///
/// The level matters: the clipped background of a skewed distribution sits
/// below its median, so the filtered image is not centred on zero. The
/// bright side matters more: raw, uncalibrated frames have a long bright tail
/// from dark current and hot pixels, MAD sees only the symmetric core, and
/// the tail is exactly what produces false detections.
fn upper_noise_map(
    detect: &[f32],
    mask: Option<&[bool]>,
    width: usize,
    height: usize,
    upper_q: f64,
    z: f64,
) -> (Vec<f32>, Vec<f32>) {
    let xe = mesh_edges(width);
    let ye = mesh_edges(height);
    let (nx, ny) = (xe.len() - 1, ye.len() - 1);
    let mut level = vec![f64::NAN; nx * ny];
    let mut mesh = vec![f64::NAN; nx * ny];
    let mut cell: Vec<f32> = Vec::with_capacity(MESH_CELL * MESH_CELL * 2);
    for j in 0..ny {
        for i in 0..nx {
            let area = (ye[j + 1] - ye[j]) * (xe[i + 1] - xe[i]);
            for use_mask in [true, false] {
                cell.clear();
                for y in ye[j]..ye[j + 1] {
                    for x in xe[i]..xe[i + 1] {
                        let k = y * width + x;
                        let v = detect[k];
                        if !v.is_finite() {
                            continue;
                        }
                        if use_mask && mask.map_or(false, |m| m[k]) {
                            continue;
                        }
                        cell.push(v);
                    }
                }
                if mask.is_none() || !use_mask || cell.len() * 4 >= area {
                    break;
                }
            }
            if cell.is_empty() {
                continue;
            }
            cell.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            let q = |p: f64| cell[((cell.len() - 1) as f64 * p).round() as usize] as f64;
            level[j * nx + i] = q(0.5);
            mesh[j * nx + i] = ((q(upper_q) - q(0.5)) / z).max(0.0);
        }
    }
    (
        expand_mesh(&level, &xe, &ye, width, height),
        expand_mesh(&mesh, &xe, &ye, width, height),
    )
}

/// Mask of pixels belonging to bright sources (significance above
/// `MASK_SIGMA` against a core-only noise estimate), each grown by half its
/// own extent plus a few pixels so the wings are covered too.
fn bright_source_mask(detect: &[f32], width: usize, height: usize, floor: f32) -> Vec<bool> {
    let (level, core) = upper_noise_map(detect, None, width, height, 0.841_344_746, 1.0);
    let sig: Vec<f32> = detect
        .iter()
        .zip(level.iter().zip(core.iter()))
        .map(|(&d, (&l, &n))| (d - l) / n.max(floor))
        .collect();
    let labels = label_above_threshold(&sig, width, height, MASK_SIGMA);
    let mut mask = vec![false; width * height];
    for component in collect_components(&labels, detect, width, height) {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for &(x, y) in component.pixels.iter() {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let grow = (x1 - x0).max(y1 - y0) / 2 + MASK_GROW;
        let (xs, xe) = (x0.saturating_sub(grow), (x1 + grow).min(width - 1));
        let (ys, ye) = (y0.saturating_sub(grow), (y1 + grow).min(height - 1));
        for y in ys..=ye {
            mask[y * width + xs..=y * width + xe]
                .iter_mut()
                .for_each(|m| *m = true);
        }
    }
    mask
}

/// 3x3 median; edge pixels use their available neighbours, NaNs ignored.
fn median3x3(image: &[f32], width: usize, height: usize) -> Vec<f32> {
    let mut out = vec![f32::NAN; width * height];
    let mut buf = [0.0f32; 9];
    for y in 0..height {
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(height - 1);
        for x in 0..width {
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(width - 1);
            let mut n = 0usize;
            for yy in y0..=y1 {
                for xx in x0..=x1 {
                    let v = image[yy * width + xx];
                    if v.is_finite() {
                        buf[n] = v;
                        n += 1;
                    }
                }
            }
            if n == 0 {
                continue;
            }
            let s = &mut buf[..n];
            s.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            out[y * width + x] = if n % 2 == 1 {
                s[n / 2]
            } else {
                0.5 * (s[n / 2 - 1] + s[n / 2])
            };
        }
    }
    out
}

/// Separable Gaussian smoothing, truncated at 3 sigma, NaN-aware and
/// renormalised at the edges.
fn gaussian_smooth(image: &[f32], width: usize, height: usize, sigma: f64) -> Vec<f32> {
    let r = (3.0 * sigma).ceil() as isize;
    let kernel: Vec<f64> = (-r..=r)
        .map(|k| (-0.5 * (k * k) as f64 / (sigma * sigma)).exp())
        .collect();
    let pass = |src: &[f32], horizontal: bool| -> Vec<f32> {
        let mut dst = vec![f32::NAN; width * height];
        for y in 0..height {
            for x in 0..width {
                let (mut s, mut w) = (0.0f64, 0.0f64);
                for (ki, kv) in kernel.iter().enumerate() {
                    let o = ki as isize - r;
                    let (xx, yy) = if horizontal {
                        (x as isize + o, y as isize)
                    } else {
                        (x as isize, y as isize + o)
                    };
                    if xx < 0 || yy < 0 || xx >= width as isize || yy >= height as isize {
                        continue;
                    }
                    let v = src[yy as usize * width + xx as usize];
                    if v.is_finite() {
                        s += kv * v as f64;
                        w += kv;
                    }
                }
                if w > 0.0 {
                    dst[y * width + x] = (s / w) as f32;
                }
            }
        }
        dst
    };
    let h = pass(image, true);
    pass(&h, false)
}

fn median_finite(values: &[f32]) -> Option<f64> {
    let mut v: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    let mid = v.len() / 2;
    let (_, m, _) =
        v.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    Some(*m as f64)
}

/// MAD-based sigma of the background-subtracted image, on a stride-sampled
/// subset of at most ~100k pixels. Reported as the image "noise".
fn robust_sigma(residual: &[f32]) -> f64 {
    let target_samples = 100_000usize;
    let stride = ((residual.len() + target_samples - 1) / target_samples).max(1);
    let mut samples: Vec<f32> = residual
        .iter()
        .step_by(stride)
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let median = samples[samples.len() / 2] as f64;
    let mut deviations: Vec<f32> = samples
        .iter()
        .map(|v| ((*v as f64) - median).abs() as f32)
        .collect();
    deviations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    deviations[deviations.len() / 2] as f64 * MAD_TO_SIGMA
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
) -> Measurement {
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

    if has_non_finite_within(
        image,
        width,
        height,
        peak_x as f64,
        peak_y as f64,
        max_radius,
    ) {
        return Measurement::NanInAperture;
    }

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
        return Measurement::Rejected;
    }
    let cx = sx / sw;
    let cy = sy / sw;
    // HFR and moments are taken around the centroid, not the peak.
    if has_non_finite_within(image, width, height, cx, cy, max_radius) {
        return Measurement::NanInAperture;
    }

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
        return Measurement::Rejected;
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

    Measurement::Star(Star {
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

/// Median, mean and standard deviation of a per-star quantity (NaN when
/// there is no star).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Stats {
    /// Median (upper median for an even count).
    pub median: f64,
    /// Mean.
    pub mean: f64,
    /// Population standard deviation.
    pub stddev: f64,
}

/// Aggregates over all measured stars.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MetricsSummary {
    /// Half-flux radius.
    pub hfr: Stats,
    /// Full width at half maximum.
    pub fwhm: Stats,
    /// Eccentricity.
    pub eccentricity: Stats,
}

impl StarMetrics {
    /// Median / mean / stddev of HFR, FWHM and eccentricity.
    pub fn summary(&self) -> MetricsSummary {
        let of = |f: fn(&Star) -> f64| {
            let values: Vec<f64> = self.stars.iter().map(f).collect();
            let (median, mean, stddev) = stats(&values);
            Stats {
                median,
                mean,
                stddev,
            }
        };
        MetricsSummary {
            hfr: of(|s| s.hfr),
            fwhm: of(|s| s.fwhm),
            eccentricity: of(|s| s.eccentricity),
        }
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
            let (image, width, height) =
                noisy_star_field_with_noise(sigma_truth, noise, 0x5DEE_CE66_D0F1_1EE5);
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
                    "{label}: sparse field at R={max_radius}"
                );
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
                add_gaussian(
                    &mut image,
                    width,
                    32.0 + phase,
                    32.0 + phase,
                    sigma_truth,
                    5000.0,
                );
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
            let (image, width, height) =
                noisy_star_field(sigma_truth, 0x9E37_79B9_7F4A_7C15 + i as u64);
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

    /// Regression test for raw, uncalibrated frames.
    ///
    /// A real 300 s frame from a cooled CCD with no dark subtracted has about
    /// one pixel in eight carrying hundreds of ADU of excess, which gives the
    /// pixel distribution a long bright tail, plus a background gradient. v1
    /// estimated a symmetric MAD sigma from the core of that distribution and
    /// thresholded single pixels against one global level, so every clump of
    /// three hot pixels became a "star": thousands on this field.
    #[test]
    fn raw_frame_hot_pixels_and_gradient_are_not_stars() {
        let (width, height) = (512usize, 512usize);
        let sigma_truth = 2.5f64;
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let mut image = vec![0.0f32; width * height];
        for y in 0..height {
            for x in 0..width {
                let gradient =
                    1000.0 + 400.0 * (x as f64 / width as f64) + 150.0 * (y as f64 / height as f64);
                let mut v = gradient + 20.0 * rng.normal();
                if rng.uniform() < 0.12 {
                    // Exponential excess, mean 200 ADU: dark current tail.
                    v += -200.0 * rng.uniform().max(1e-12).ln();
                }
                image[y * width + x] = v as f32;
            }
        }
        let mut injected = 0usize;
        let step = 56usize;
        let mut y = step;
        while y < height - step / 2 {
            let mut x = step;
            while x < width - step / 2 {
                let flux = 4.0e4 * (10.0f64).powf(rng.uniform());
                let peak = flux / (2.0 * PI * sigma_truth * sigma_truth);
                add_gaussian(
                    &mut image,
                    width,
                    x as f64 + rng.uniform(),
                    y as f64 + rng.uniform(),
                    sigma_truth,
                    peak,
                );
                injected += 1;
                x += step;
            }
            y += step;
        }

        let metrics = compute_star_metrics(&image, width, height, StarMetricsOptions::default())
            .expect("metrics");
        let n = metrics.stars.len();
        assert!(
            n >= injected * 9 / 10 && n <= injected + injected / 10,
            "raw frame: detected {n} stars, injected {injected}"
        );
        let expected_fwhm = FWHM_SIGMA * sigma_truth;
        let fwhm = median_of(metrics.stars.iter().map(|s| s.fwhm).collect());
        assert!(
            (fwhm - expected_fwhm).abs() / expected_fwhm < 0.10,
            "raw frame: median FWHM {fwhm:.3}, expected ~{expected_fwhm:.3}"
        );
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
    fn summary_aggregates_stars() {
        let width = 64usize;
        let height = 64usize;
        let mut image = vec![100.0f32; width * height];
        add_gaussian(&mut image, width, 32.0, 32.0, 2.0, 4000.0);
        let metrics =
            star_metrics(&image, width, height, &StarMetricsOptions::default()).expect("metrics");
        assert_eq!(metrics.stars.len(), 1);
        let summary = metrics.summary();
        assert_eq!(summary.hfr.median, metrics.stars[0].hfr);
        assert_eq!(summary.fwhm.stddev, 0.0);
    }
}

#[cfg(test)]
mod nan_tests {
    use super::*;

    /// 20 noiseless Gaussian stars on a flat pedestal, on a 4 x 5 grid.
    fn twenty_star_field() -> (Vec<f32>, usize, usize, Vec<(f64, f64)>) {
        let (width, height) = (320usize, 256usize);
        let mut image = vec![500.0f32; width * height];
        let mut centres = Vec::new();
        for j in 0..4 {
            for i in 0..5 {
                let cx = 40.0 + 56.0 * i as f64 + 0.3;
                let cy = 40.0 + 56.0 * j as f64 + 0.6;
                let peak = 2000.0 + 150.0 * (j * 5 + i) as f64;
                let r = 8i64;
                for dy in -r..=r {
                    for dx in -r..=r {
                        let x = cx as i64 + dx;
                        let y = cy as i64 + dy;
                        let (ddx, ddy) = (x as f64 - cx, y as f64 - cy);
                        image[y as usize * width + x as usize] +=
                            (peak * (-(ddx * ddx + ddy * ddy) / (2.0 * 1.8 * 1.8)).exp()) as f32;
                    }
                }
                centres.push((cx, cy));
            }
        }
        (image, width, height, centres)
    }

    fn opts() -> StarMetricsOptions {
        StarMetricsOptions {
            max_radius: 8.0,
            ..Default::default()
        }
    }

    fn sorted_by_position(mut stars: Vec<Star>) -> Vec<Star> {
        stars.sort_by(|a, b| {
            (a.y, a.x)
                .partial_cmp(&(b.y, b.x))
                .unwrap_or(Ordering::Equal)
        });
        stars
    }

    #[test]
    fn nan_block_far_from_stars_changes_nothing() {
        let (image, width, height, _) = twenty_star_field();
        let reference = compute_star_metrics(&image, width, height, opts()).expect("metrics");
        assert_eq!(reference.stars.len(), 20);

        // A 30 x 30 hole between the star rows and columns.
        let mut holed = image.clone();
        for y in 56..86 {
            for x in 52..82 {
                holed[y * width + x] = f32::NAN;
            }
        }
        let metrics = compute_star_metrics(&holed, width, height, opts()).expect("metrics");
        assert_eq!(metrics.rejected_nan, 0);

        let a = sorted_by_position(reference.stars);
        let b = sorted_by_position(metrics.stars);
        assert_eq!(a.len(), b.len());
        for (s, t) in a.iter().zip(b.iter()) {
            for (u, v) in [
                (s.x, t.x),
                (s.y, t.y),
                (s.flux, t.flux),
                (s.hfr, t.hfr),
                (s.fwhm, t.fwhm),
                (s.peak, t.peak),
            ] {
                assert!(
                    (u - v).abs() <= 1e-6,
                    "star at ({:.2}, {:.2}): {u} vs {v}",
                    s.x,
                    s.y
                );
            }
        }
    }

    #[test]
    fn star_with_nan_at_its_centre_is_rejected() {
        let (mut image, width, height, centres) = twenty_star_field();
        let reference = compute_star_metrics(&image, width, height, opts()).expect("metrics");

        let (cx, cy) = centres[7];
        image[cy.round() as usize * width + cx.round() as usize] = f32::NAN;
        let metrics = compute_star_metrics(&image, width, height, opts()).expect("metrics");

        assert_eq!(metrics.rejected_nan, 1);
        assert_eq!(metrics.stars.len(), 19);
        assert!(metrics
            .stars
            .iter()
            .all(|s| (s.x - cx).abs() > 5.0 || (s.y - cy).abs() > 5.0));

        let others: Vec<Star> = reference
            .stars
            .into_iter()
            .filter(|s| (s.x - cx).abs() > 5.0 || (s.y - cy).abs() > 5.0)
            .collect();
        let a = sorted_by_position(others);
        let b = sorted_by_position(metrics.stars.clone());
        for (s, t) in a.iter().zip(b.iter()) {
            assert!((s.x - t.x).abs() <= 1e-6 && (s.y - t.y).abs() <= 1e-6);
            assert!((s.hfr - t.hfr).abs() <= 1e-6 && (s.fwhm - t.fwhm).abs() <= 1e-6);
        }
    }

    #[test]
    fn all_nan_image_returns_empty_result_with_a_warning() {
        let image = vec![f32::NAN; 64 * 64];
        let metrics =
            compute_star_metrics(&image, 64, 64, StarMetricsOptions::default()).expect("no error");
        assert!(metrics.stars.is_empty());
        assert_eq!(metrics.warnings.len(), 1);
        assert_eq!(metrics.warnings[0].code, "too_few_finite_pixels");
        assert!(metrics.background.is_nan());
        assert!(metrics.summary().hfr.median.is_nan());
    }

    /// On a 1e6 ADU background, the f64 entry point keeps the precision the
    /// f32 one loses, and finds the same stars.
    #[test]
    fn f64_entry_point_keeps_a_large_background() {
        let (mut image32, width, height, _) = twenty_star_field();
        // Gaussian-ish noise (sum of uniforms), sigma ~ 6 ADU.
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        for p in image32.iter_mut() {
            let mut sum = 0.0;
            for _ in 0..4 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                sum += (x >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
            }
            *p += (sum * 10.4) as f32;
        }
        let offset = 1.0e6;
        let image64: Vec<f64> = image32.iter().map(|&v| v as f64 + offset).collect();
        let opts = StarMetricsOptions { max_radius: 8.0, ..Default::default() };

        let reference = star_metrics(&image32, width, height, &opts).expect("f32");
        let wide = star_metrics_f64(&image64, width, height, &opts).expect("f64");
        assert_eq!(wide.stars.len(), reference.stars.len());
        assert!((wide.background - offset - reference.background).abs() < 0.01, "background {}", wide.background);
        let fwhm = |m: &StarMetrics| m.summary().fwhm.median;
        assert!((fwhm(&wide) - fwhm(&reference)).abs() < 1e-3);

        // The same data squeezed through f32 directly loses the noise.
        let lossy: Vec<f32> = image64.iter().map(|&v| v as f32).collect();
        let direct = star_metrics(&lossy, width, height, &opts).expect("lossy");
        assert!((direct.noise - reference.noise).abs() > (wide.noise - reference.noise).abs());
    }
}
