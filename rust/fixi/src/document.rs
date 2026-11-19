//! Documents: a FITS or XISF file held in memory, parsed once.

use crate::error::{Error, Warning};
use crate::fits;
use crate::hdu::Hdu;
use crate::image::{Image, ReadOptions};
#[cfg(feature = "xisf")]
use crate::xisf;

/// File format of a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum Format {
    /// FITS.
    Fits,
    /// XISF 1.0.
    Xisf,
}

/// How strictly the FITS standard is enforced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Compliance {
    /// Mandatory keywords are checked; unusable values are errors.
    #[default]
    Strict,
    /// Permissive mode for legacy files: anomalies become warnings.
    Compat,
}

/// Options for [`Document::from_bytes`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseOptions {
    /// Compliance mode, used for parsing and for every later read.
    pub compliance: Compliance,
}

impl ParseOptions {
    /// Options in the given compliance mode.
    pub fn new(compliance: Compliance) -> Self {
        Self { compliance }
    }

    pub(crate) fn strict(&self) -> bool {
        self.compliance == Compliance::Strict
    }
}

enum Parsed {
    Fits(Vec<fits::ParsedHdu>),
    #[cfg(feature = "xisf")]
    Xisf(xisf::ParsedXisf),
}

/// A FITS or XISF file, parsed once and queried many times.
///
/// ```
/// # fn demo(bytes: Vec<u8>) -> Result<(), fixi::Error> {
/// let doc = fixi::Document::from_bytes(bytes, &fixi::ParseOptions::default())?;
/// for hdu in doc.hdus() {
///     if hdu.kind == fixi::HduKind::Image {
///         let image = doc.read_image(hdu.index, &fixi::ReadOptions::default())?;
///         println!("{:?} min={} max={}", image.shape, image.min, image.max);
///     }
/// }
/// # Ok(()) }
/// ```
pub struct Document {
    bytes: Vec<u8>,
    options: ParseOptions,
    format: Format,
    hdus: Vec<Hdu>,
    parsed: Parsed,
    warnings: Vec<Warning>,
}

impl Document {
    /// Parses all headers. The bytes are kept (not copied) for later reads.
    pub fn from_bytes(bytes: impl Into<Vec<u8>>, options: &ParseOptions) -> Result<Self, Error> {
        let bytes = bytes.into();
        if is_xisf(&bytes) {
            return Self::from_xisf(bytes, options);
        }
        let parsed = fits::parse_hdus(&bytes, options.strict())?;
        let hdus = parsed.iter().map(fits::ParsedHdu::to_hdu).collect();
        Ok(Self {
            bytes,
            options: options.clone(),
            format: Format::Fits,
            hdus,
            parsed: Parsed::Fits(parsed),
            warnings: Vec::new(),
        })
    }

    #[cfg(feature = "xisf")]
    fn from_xisf(bytes: Vec<u8>, options: &ParseOptions) -> Result<Self, Error> {
        let parsed = xisf::parse_xisf(&bytes, options.strict()).map_err(Error::Xisf)?;
        let hdus = xisf::logical_hdus(&parsed);
        Ok(Self {
            bytes,
            options: options.clone(),
            format: Format::Xisf,
            hdus,
            parsed: Parsed::Xisf(parsed),
            warnings: Vec::new(),
        })
    }

    #[cfg(not(feature = "xisf"))]
    fn from_xisf(_bytes: Vec<u8>, _options: &ParseOptions) -> Result<Self, Error> {
        Err(Error::Unsupported {
            hdu: None,
            what: "XISF (fixi built without the `xisf` feature)".to_string(),
        })
    }

    /// File format.
    pub fn format(&self) -> Format {
        self.format
    }

    /// Options the document was parsed with.
    pub fn options(&self) -> &ParseOptions {
        &self.options
    }

    /// HDUs (for XISF, one logical HDU per channel).
    pub fn hdus(&self) -> &[Hdu] {
        &self.hdus
    }

    /// The whole file.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Parse-time warnings.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Decodes the image of HDU `index`.
    pub fn read_image(&self, index: usize, options: &ReadOptions) -> Result<Image, Error> {
        match &self.parsed {
            Parsed::Fits(hdus) => {
                let hdu = hdus.get(index).ok_or(Error::IndexOutOfRange {
                    index,
                    count: hdus.len(),
                })?;
                if let Some(info) = &hdu.tiled {
                    return fits::tiled::decode(&self.bytes, hdu, info, self.options.strict(), options);
                }
                if !hdu.is_image {
                    return Err(Error::NotAnImage { hdu: index });
                }
                fits::decode_image_hdu(&self.bytes, hdu, self.options.strict(), options)
            }
            #[cfg(feature = "xisf")]
            Parsed::Xisf(parsed) => {
                if index >= self.hdus.len() {
                    return Err(Error::IndexOutOfRange {
                        index,
                        count: self.hdus.len(),
                    });
                }
                xisf::decode_image(&self.bytes, parsed, index, options)
            }
        }
    }
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("format", &self.format)
            .field("bytes", &self.bytes.len())
            .field("hdus", &self.hdus.len())
            .finish()
    }
}

/// Whether `bytes` start with the XISF 1.0 signature.
pub fn is_xisf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"XISF0100")
}
