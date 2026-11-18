//! Header-data units.

use crate::header::Header;

/// What an HDU holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub enum HduKind {
    /// An image with data (primary array, `IMAGE` extension, XISF channel).
    Image,
    /// A tile-compressed image: `XTENSION = 'BINTABLE'` with `ZIMAGE = T`
    /// (fpack, `*.fits.fz`). Read with `read_image` like any image.
    CompressedImage,
    /// `XTENSION = 'BINTABLE'`.
    BinTable,
    /// `XTENSION = 'TABLE'`.
    AsciiTable,
    /// Anything else, including an empty primary HDU.
    Other,
}

/// One HDU. For XISF, one logical HDU per image channel.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Hdu {
    /// Position in the document, from 0.
    pub index: usize,
    /// What the HDU holds.
    pub kind: HduKind,
    /// Header keywords and cards.
    pub header: Header,
    /// `EXTNAME`, or the channel label for multi-channel XISF images.
    pub extname: Option<String>,
    /// `XTENSION`, upper-cased; `None` for a primary HDU and for XISF.
    pub xtension: Option<String>,
    /// `BITPIX` (for XISF, the FITS equivalent of the sample format; for a
    /// compressed image, `ZBITPIX`).
    pub bitpix: Option<i32>,
    /// `NAXIS`.
    pub naxis: Option<i32>,
    /// `NAXIS1..n` (`ZNAXISn` for a compressed image), empty when there is
    /// no data.
    pub shape: Vec<usize>,
    /// Byte offset of the data section in the document.
    pub data_offset: usize,
    /// Byte length of the data section.
    pub data_len: usize,
    /// Tile compression parameters, for [`HduKind::CompressedImage`].
    pub compression: Option<Compression>,
}

/// How a tile-compressed image is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Compression {
    /// `ZCMPTYPE`, e.g. `RICE_1`.
    pub codec: String,
    /// Tile size along each axis (`ZTILEn`).
    pub tile: Vec<usize>,
    /// `ZQUANTIZ` for quantized floating-point images, `None` otherwise.
    pub quantize: Option<String>,
}

impl Hdu {
    /// Lower-case kind name as used in summaries: `image`, the lower-cased
    /// `XTENSION`, or `other`.
    pub fn kind_name(&self) -> String {
        match self.kind {
            HduKind::Image => "image".to_string(),
            HduKind::CompressedImage => "compressed-image".to_string(),
            _ => self
                .xtension
                .as_deref()
                .map(|x| x.to_ascii_lowercase())
                .unwrap_or_else(|| "other".to_string()),
        }
    }
}
