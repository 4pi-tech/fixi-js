//! Errors and non-fatal warnings.

use std::fmt;

/// Everything that can go wrong while reading a document or analysing an
/// image. Messages name the HDU (or XISF image) and the keyword involved.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub enum Error {
    /// The data ends before a structure it declares.
    Truncated {
        /// HDU being read.
        hdu: usize,
        /// Bytes needed from the start of the structure.
        needed: usize,
        /// Bytes actually available.
        available: usize,
    },
    /// A keyword is present but its value cannot be used.
    InvalidKeyword {
        /// HDU being read.
        hdu: usize,
        /// Keyword name.
        key: String,
        /// Why the value was rejected.
        reason: String,
    },
    /// A mandatory keyword is absent.
    MissingKeyword {
        /// HDU being read.
        hdu: usize,
        /// Keyword name.
        key: String,
    },
    /// Valid input that fixi does not handle (yet).
    Unsupported {
        /// HDU being read, if any.
        hdu: Option<usize>,
        /// What is not supported.
        what: String,
    },
    /// The HDU exists but holds no image.
    NotAnImage {
        /// HDU index.
        hdu: usize,
    },
    /// The HDU exists but holds no table.
    NotATable {
        /// HDU index.
        hdu: usize,
    },
    /// An HDU index past the end of the document.
    IndexOutOfRange {
        /// Requested index.
        index: usize,
        /// Number of HDUs in the document.
        count: usize,
    },
    /// A compressed block could not be decoded.
    Decompression {
        /// HDU being read, if known.
        hdu: Option<usize>,
        /// Codec name, e.g. `zlib`.
        codec: String,
        /// Decoder message.
        reason: String,
    },
    /// A data block does not match its declared checksum.
    Checksum {
        /// XISF image index.
        image: usize,
        /// Checksum algorithm, e.g. `sha-256`.
        algorithm: String,
    },
    /// A caller-supplied argument is unusable (empty image, size mismatch…).
    InvalidArgument(String),
    /// Malformed XISF document.
    Xisf(String),
    /// A byte source could not deliver the bytes asked for (I/O error, a
    /// range not loaded yet, a read past the end).
    Source {
        /// What went wrong.
        reason: String,
    },
    /// Malformed FITS structure not covered by a more specific variant.
    Fits {
        /// HDU being read.
        hdu: usize,
        /// What is wrong.
        reason: String,
    },
}

impl Error {
    /// Short stable identifier of the variant, e.g. `"truncated"`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Truncated { .. } => "truncated",
            Error::InvalidKeyword { .. } => "invalid_keyword",
            Error::MissingKeyword { .. } => "missing_keyword",
            Error::Unsupported { .. } => "unsupported",
            Error::NotAnImage { .. } => "not_an_image",
            Error::NotATable { .. } => "not_a_table",
            Error::IndexOutOfRange { .. } => "index_out_of_range",
            Error::Decompression { .. } => "decompression",
            Error::Checksum { .. } => "checksum",
            Error::InvalidArgument(_) => "invalid_argument",
            Error::Xisf(_) => "xisf",
            Error::Fits { .. } => "fits",
            Error::Source { .. } => "source",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Truncated {
                hdu,
                needed,
                available,
            } => write!(
                f,
                "truncated data in HDU {}: need {} bytes, have {}",
                hdu, needed, available
            ),
            Error::InvalidKeyword { hdu, key, reason } => {
                write!(f, "invalid keyword {} in HDU {}: {}", key, hdu, reason)
            }
            Error::MissingKeyword { hdu, key } => {
                write!(f, "missing keyword {} in HDU {}", key, hdu)
            }
            Error::Unsupported {
                hdu: Some(hdu),
                what,
            } => write!(f, "unsupported in HDU {}: {}", hdu, what),
            Error::Unsupported { hdu: None, what } => write!(f, "unsupported: {}", what),
            Error::NotAnImage { hdu } => write!(f, "HDU {} is not an image extension", hdu),
            Error::NotATable { hdu } => write!(f, "HDU {} is not a table extension", hdu),
            Error::IndexOutOfRange { index, count } => {
                write!(
                    f,
                    "HDU index out of range: {} (document has {})",
                    index, count
                )
            }
            Error::Decompression {
                hdu: Some(hdu),
                codec,
                reason,
            } => {
                write!(
                    f,
                    "{} decompression failed in HDU {}: {}",
                    codec, hdu, reason
                )
            }
            Error::Decompression {
                hdu: None,
                codec,
                reason,
            } => {
                write!(f, "{} decompression failed: {}", codec, reason)
            }
            Error::Checksum { image, algorithm } => {
                write!(
                    f,
                    "XISF checksum mismatch on image {} ({})",
                    image, algorithm
                )
            }
            Error::InvalidArgument(message) => write!(f, "invalid argument: {}", message),
            Error::Xisf(message) => write!(f, "XISF: {}", message),
            Error::Fits { hdu, reason } => write!(f, "FITS HDU {}: {}", hdu, reason),
            Error::Source { reason } => write!(f, "byte source: {}", reason),
        }
    }
}

impl std::error::Error for Error {}

/// A non-fatal anomaly met while reading. Carried by the result, never
/// logged and never silently dropped.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Warning {
    /// Stable identifier, e.g. `blank_out_of_range`.
    pub code: &'static str,
    /// HDU concerned, if any.
    pub hdu: Option<usize>,
    /// Human-readable description.
    pub message: String,
}

impl Warning {
    /// Builds a warning.
    pub fn new(code: &'static str, hdu: Option<usize>, message: impl Into<String>) -> Self {
        Self {
            code,
            hdu,
            message: message.into(),
        }
    }
}
