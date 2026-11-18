//! Decoded images.

use std::collections::BTreeMap;

use crate::document::Format;
use crate::error::Warning;
use crate::hdu::Compression;
use crate::header::{Header, Value};

/// Options for [`crate::Document::read_image`]. Empty for now; sections and
/// pixel types are added later.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ReadOptions {}

/// A decoded image: physical values (`BZERO + BSCALE * stored`) as `f32`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Image {
    /// HDU index it was read from.
    pub index: usize,
    /// `EXTNAME` or channel label.
    pub extname: Option<String>,
    /// Format of the source document.
    pub format: Format,
    /// `NAXIS` of the source HDU.
    pub naxis: usize,
    /// Axis lengths, `NAXIS1` first, padded with 1 to at least two axes.
    pub shape: Vec<usize>,
    /// Pixels, axis 1 fastest. Undefined pixels (`BLANK`) are NaN.
    pub data: Vec<f32>,
    /// Minimum over finite pixels; NaN when there is none.
    pub min: f64,
    /// Maximum over finite pixels; NaN when there is none.
    pub max: f64,
    /// Pixels turned into NaN because they matched `BLANK`.
    pub blank_count: usize,
    /// All NaN pixels, `blank_count` included.
    pub nan_count: usize,
    /// Header of the returned image (`BITPIX = -32`, original in
    /// `FIXI_ORIG_BITPIX`).
    pub header: Header,
    /// XISF properties (file-level merged under image-level); empty for FITS.
    pub properties: BTreeMap<String, Value>,
    /// Non-fatal anomalies met while decoding.
    pub warnings: Vec<Warning>,
    /// Tile compression of the source HDU, if it was compressed.
    pub compression: Option<Compression>,
    /// Header of the compressed table the image came from (`header` is the
    /// reconstructed image header).
    pub compressed_header: Option<Header>,
}

/// Running min / max / NaN count over decoded pixels.
pub(crate) struct PixelStats {
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) nan_count: usize,
}

impl PixelStats {
    pub(crate) fn new() -> Self {
        Self {
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            nan_count: 0,
        }
    }

    /// Records `value` and returns it as stored (`f32`).
    #[inline]
    pub(crate) fn record(&mut self, value: f64) -> f32 {
        let stored = value as f32;
        if stored.is_nan() {
            self.nan_count += 1;
        } else if value.is_finite() {
            if value < self.min {
                self.min = value;
            }
            if value > self.max {
                self.max = value;
            }
        }
        stored
    }

    /// (min, max): (0, 0) for an empty image, NaN when no pixel is finite.
    pub(crate) fn bounds(&self, pixel_count: usize) -> (f64, f64) {
        if pixel_count == 0 {
            (0.0, 0.0)
        } else if self.min > self.max {
            (f64::NAN, f64::NAN)
        } else {
            (self.min, self.max)
        }
    }
}
