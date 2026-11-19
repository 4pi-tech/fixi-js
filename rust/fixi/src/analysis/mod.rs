//! Image analysis on decoded `f32` (or `f64`, via the `_f64` entry points) pixels: zscale display range and star
//! detection with HFR / FWHM. NaN pixels are ignored throughout.

pub mod photometry;
pub mod zscale;

pub use photometry::{star_metrics, star_metrics_f64, MetricsSummary, Star, StarMetrics, StarMetricsOptions, Stats};
pub use zscale::{zscale, zscale_f64, ZscaleOptions, ZscaleResult};
