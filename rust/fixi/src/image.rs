//! Decoded images.

use std::collections::BTreeMap;

use crate::cfa::{Cfa, CfaPattern, Debayer};
use crate::document::Format;
use crate::error::Warning;
use crate::hdu::Compression;
use crate::region::Region;
use crate::header::{Header, Value};

/// Pixel representation returned by [`crate::Document::read_image`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum OutputType {
    /// Physical values (`BZERO + BSCALE * stored`) as `f32`, `BLANK` -> NaN.
    /// What the JS9 path has always received.
    #[default]
    F32,
    /// Physical values as `f64`, `BLANK` -> NaN: no precision lost for
    /// `BITPIX = -64`, 32 or 64.
    F64,
    /// Stored values, unscaled, `BLANK` untouched, in the stored type, except
    /// that the unsigned conventions (`BZERO` = -128, 2^15, 2^31, 2^63 with
    /// `BSCALE` = 1) are applied exactly: `I8`, `U16`, `U32`, `U64`.
    /// [`Image::scaling`] says what is left to apply. XISF: the sample format.
    Native,
}

/// Options for [`crate::Document::read_image`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ReadOptions {
    /// Pixel representation (default [`OutputType::F32`]).
    pub output: OutputType,
    /// Read only this box (default: the whole image).
    pub region: Option<Region>,
    /// Keep every n-th pixel along each axis (decimation, nearest sample;
    /// default 1). Axes not listed keep every pixel.
    pub stride: Option<Vec<usize>>,
    /// Debayer a raw colour frame (one with a [`Cfa`]) into three planes,
    /// R, G, B (spec 10). Ignored for an image without CFA. Needs F32 or
    /// F64 output; cannot be combined with `stride`.
    pub debayer: Option<Debayer>,
    /// Use this pattern instead of the file's (`BAYERPAT`, XISF
    /// `ColorFilterArray`), for files whose header is wrong or missing.
    pub cfa_pattern: Option<CfaPattern>,
    /// For a channel of a multi-channel RGB XISF image (one logical HDU per
    /// channel), return the whole image instead: `[w, h, 3]`, planes R, G, B
    /// (an alpha channel is left out). Ignored for anything else.
    pub combine_rgb: bool,
}

impl ReadOptions {
    /// Options returning pixels as `output`.
    pub fn output(output: OutputType) -> Self {
        Self {
            output,
            ..Self::default()
        }
    }

    /// The same options, reading only `region`.
    pub fn with_region(mut self, region: Region) -> Self {
        self.region = Some(region);
        self
    }

    /// The same options, keeping every `stride[d]`-th pixel along axis `d`.
    pub fn with_stride(mut self, stride: Vec<usize>) -> Self {
        self.stride = Some(stride);
        self
    }

    /// The same options, debayering raw colour frames with `method`.
    pub fn with_debayer(mut self, method: Debayer) -> Self {
        self.debayer = Some(method);
        self
    }

    /// The same options, reading RGB XISF images whole.
    pub fn with_combine_rgb(mut self) -> Self {
        self.combine_rgb = true;
        self
    }

    /// The same options, taking `pattern` as the frame's CFA.
    pub fn with_cfa_pattern(mut self, pattern: CfaPattern) -> Self {
        self.cfa_pattern = Some(pattern);
        self
    }
}

/// Pixels in the representation asked for, axis 1 fastest.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum PixelData {
    /// `BITPIX = 8`; XISF `UInt8`.
    U8(Vec<u8>),
    /// `BITPIX = 8` with `BZERO = -128` (Native); XISF `Int8`.
    I8(Vec<i8>),
    /// `BITPIX = 16`; XISF `Int16`.
    I16(Vec<i16>),
    /// `BITPIX = 16` with `BZERO = 32768` (Native); XISF `UInt16`.
    U16(Vec<u16>),
    /// `BITPIX = 32`; XISF `Int32`.
    I32(Vec<i32>),
    /// `BITPIX = 32` with `BZERO = 2147483648` (Native); XISF `UInt32`.
    U32(Vec<u32>),
    /// `BITPIX = 64`.
    I64(Vec<i64>),
    /// `BITPIX = 64` with `BZERO = 9223372036854775808` (Native).
    U64(Vec<u64>),
    /// [`OutputType::F32`]; `BITPIX = -32`, XISF `Float32` (Native).
    F32(Vec<f32>),
    /// [`OutputType::F64`]; `BITPIX = -64`, XISF `Float64` (Native).
    F64(Vec<f64>),
}

impl PixelData {
    /// Number of pixels.
    pub fn len(&self) -> usize {
        match self {
            PixelData::U8(v) => v.len(),
            PixelData::I8(v) => v.len(),
            PixelData::I16(v) => v.len(),
            PixelData::U16(v) => v.len(),
            PixelData::I32(v) => v.len(),
            PixelData::U32(v) => v.len(),
            PixelData::I64(v) => v.len(),
            PixelData::U64(v) => v.len(),
            PixelData::F32(v) => v.len(),
            PixelData::F64(v) => v.len(),
        }
    }

    /// Whether there is no pixel.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Type name, as typed-array element types are named in JavaScript:
    /// `uint8`, `int8`, `int16`, `uint16`, `int32`, `uint32`, `int64`,
    /// `uint64`, `float32`, `float64`.
    pub fn dtype(&self) -> &'static str {
        match self {
            PixelData::U8(_) => "uint8",
            PixelData::I8(_) => "int8",
            PixelData::I16(_) => "int16",
            PixelData::U16(_) => "uint16",
            PixelData::I32(_) => "int32",
            PixelData::U32(_) => "uint32",
            PixelData::I64(_) => "int64",
            PixelData::U64(_) => "uint64",
            PixelData::F32(_) => "float32",
            PixelData::F64(_) => "float64",
        }
    }

    /// Bytes per pixel.
    pub fn sample_size(&self) -> usize {
        match self {
            PixelData::U8(_) | PixelData::I8(_) => 1,
            PixelData::I16(_) | PixelData::U16(_) => 2,
            PixelData::I32(_) | PixelData::U32(_) | PixelData::F32(_) => 4,
            PixelData::I64(_) | PixelData::U64(_) | PixelData::F64(_) => 8,
        }
    }

    /// The pixels, if they are `f32`.
    pub fn as_f32(&self) -> Option<&[f32]> {
        match self {
            PixelData::F32(v) => Some(v),
            _ => None,
        }
    }

    /// The pixels, if they are `f64`.
    pub fn as_f64(&self) -> Option<&[f64]> {
        match self {
            PixelData::F64(v) => Some(v),
            _ => None,
        }
    }

    /// The pixels as `f64` (exact, except for 64-bit integers beyond 2^53).
    pub fn to_f64_vec(&self) -> Vec<f64> {
        match self {
            PixelData::U8(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::I8(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::I16(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::U16(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::I32(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::U32(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::I64(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::U64(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::F32(v) => v.iter().map(|&x| x as f64).collect(),
            PixelData::F64(v) => v.clone(),
        }
    }

    /// Native-endian bytes of the pixels (for zero-copy hand-over, e.g. to a
    /// JavaScript typed array).
    pub fn as_bytes(&self) -> Vec<u8> {
        fn bytes<T: Copy, const N: usize>(v: &[T], f: impl Fn(T) -> [u8; N]) -> Vec<u8> {
            v.iter().flat_map(|&x| f(x)).collect()
        }
        match self {
            PixelData::U8(v) => v.clone(),
            PixelData::I8(v) => bytes(v, i8::to_ne_bytes),
            PixelData::I16(v) => bytes(v, i16::to_ne_bytes),
            PixelData::U16(v) => bytes(v, u16::to_ne_bytes),
            PixelData::I32(v) => bytes(v, i32::to_ne_bytes),
            PixelData::U32(v) => bytes(v, u32::to_ne_bytes),
            PixelData::I64(v) => bytes(v, i64::to_ne_bytes),
            PixelData::U64(v) => bytes(v, u64::to_ne_bytes),
            PixelData::F32(v) => bytes(v, f32::to_ne_bytes),
            PixelData::F64(v) => bytes(v, f64::to_ne_bytes),
        }
    }
}

#[cfg(test)]
impl PixelData {
    /// The f32 pixels; panics otherwise (tests only).
    pub(crate) fn f32(&self) -> &[f32] {
        self.as_f32().expect("f32 pixels")
    }
}

/// Scaling still to apply to [`OutputType::Native`] pixels:
/// physical = `bzero + bscale * stored`, except where stored == `blank`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Scaling {
    /// `BZERO`.
    pub bzero: f64,
    /// `BSCALE`.
    pub bscale: f64,
    /// `BLANK`, as a value of the returned pixel type.
    pub blank: Option<i64>,
}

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
    /// Axis lengths of the returned pixels (the region / stride applied),
    /// `NAXIS1` first, padded with 1 to at least two axes.
    pub shape: Vec<usize>,
    /// The representation asked for.
    pub output: OutputType,
    /// Pixels, axis 1 fastest, in the representation asked for. For F32 /
    /// F64, undefined pixels (`BLANK`) are NaN.
    pub data: PixelData,
    /// Scaling left to apply, for [`OutputType::Native`] (None when there
    /// is none, or for F32 / F64, which are already physical).
    pub scaling: Option<Scaling>,
    /// Minimum over finite, defined pixels of `data`; NaN when there is none.
    pub min: f64,
    /// Maximum over finite, defined pixels of `data`; NaN when there is none.
    pub max: f64,
    /// Pixels equal to `BLANK`: turned into NaN for F32 / F64, left as they
    /// are for Native.
    pub blank_count: usize,
    /// NaN pixels in `data` (for F32 / F64, `blank_count` included).
    pub nan_count: usize,
    /// Header of the returned image. For a region or stride, `NAXISn`, the
    /// WCS (`CRPIXn`, `CDi_j` / `CDELTn`, alternates included) and IRAF's
    /// `LTVn` / `LTMn_n` describe the sub-image; the raw `cards` stay those
    /// of the file. F32: `BITPIX = -32`, original in
    /// `FIXI_ORIG_BITPIX`, the rest as in the file (JS9 has always received
    /// that). F64: `BITPIX = -64` and `BZERO` / `BSCALE` / `BLANK` removed,
    /// since they have been applied. Native: as in the file.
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
    /// Colour filter array of a raw colour frame (spec 10), debayered or not.
    /// It describes the whole stored frame, whatever region was read.
    pub cfa: Option<Cfa>,
}

impl Image {
    /// Whether this is a colour image: three planes, R, G, B (a debayered
    /// frame, or a combined RGB XISF image).
    pub fn is_rgb(&self) -> bool {
        self.naxis == 3 && self.shape.get(2) == Some(&3) && self.header.get_str("FIXI_COLORSPACE") == Some("RGB")
    }

    /// The pixels as `f32`, if that is what was asked for.
    pub fn as_f32(&self) -> Option<&[f32]> {
        self.data.as_f32()
    }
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

    /// Records `value` and returns it.
    #[inline]
    pub(crate) fn record64(&mut self, value: f64) -> f64 {
        if value.is_nan() {
            self.nan_count += 1;
        } else if value.is_finite() {
            if value < self.min {
                self.min = value;
            }
            if value > self.max {
                self.max = value;
            }
        }
        value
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
