//! Image analysis on decoded `f32` pixels: zscale display range and star
//! detection with HFR / FWHM. NaN pixels are ignored throughout.

pub mod photometry;
pub mod zscale;

pub use photometry::{star_metrics, MetricsSummary, Star, StarMetrics, StarMetricsOptions, Stats};
pub use zscale::{zscale, ZscaleOptions, ZscaleResult};
