//! Documents: a FITS or XISF file held in memory, parsed once.

use crate::error::{Error, Warning};
use crate::fits;
use crate::hdu::Hdu;
use crate::header::Header;
use crate::image::{Image, OutputType, ReadOptions};
use crate::region::Region;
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
    /// Check `CHECKSUM` / `DATASUM` of every FITS HDU at parse time (a pass
    /// over the whole file); mismatches become warnings. Default `false`;
    /// see [`Document::verify_checksums`].
    pub verify_checksums: bool,
}

impl ParseOptions {
    /// Options in the given compliance mode.
    pub fn new(compliance: Compliance) -> Self {
        Self {
            compliance,
            verify_checksums: false,
        }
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
        let (parsed, warnings) = fits::parse_hdus(&bytes, options.strict())?;
        let hdus = parsed.iter().map(fits::ParsedHdu::to_hdu).collect();
        let mut doc = Self {
            bytes,
            options: options.clone(),
            format: Format::Fits,
            hdus,
            parsed: Parsed::Fits(parsed),
            warnings,
        };
        if options.verify_checksums {
            let found = doc.verify_checksums();
            doc.warnings.extend(found);
        }
        Ok(doc)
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

    /// Checks the `CHECKSUM` (whole HDU) and `DATASUM` (data) keywords of
    /// every FITS HDU that has them: one `checksum_mismatch` /
    /// `datasum_mismatch` warning per failure, none when everything matches
    /// or nothing is declared. XISF documents have none (their block
    /// checksums are checked when a block is read).
    pub fn verify_checksums(&self) -> Vec<Warning> {
        let mut out = Vec::new();
        let Parsed::Fits(hdus) = &self.parsed else {
            return out;
        };
        for hdu in hdus {
            let checksum = hdu.header.get("CHECKSUM").and_then(|v| v.as_str());
            let datasum = hdu.header.get("DATASUM").map(|v| v.to_text());
            if checksum.is_none() && datasum.is_none() {
                continue;
            }
            let header_len = (hdu.cards.len() * crate::FITS_CARD_SIZE).div_ceil(crate::FITS_BLOCK_SIZE)
                * crate::FITS_BLOCK_SIZE;
            let data_len = hdu.data_length.div_ceil(crate::FITS_BLOCK_SIZE) * crate::FITS_BLOCK_SIZE;
            let header = &self.bytes[hdu.data_offset - header_len..hdu.data_offset];
            let data = &self.bytes[hdu.data_offset..hdu.data_offset + data_len];
            let v = fits::checksum::verify(header, data, checksum, datasum.as_deref());
            let at = Some(hdu.index);
            if v.checksum == Some(false) {
                out.push(Warning::new(
                    "checksum_mismatch",
                    at,
                    format!("HDU {}: CHECKSUM does not match the HDU's contents", hdu.index),
                ));
            }
            if v.datasum == Some(false) {
                out.push(Warning::new(
                    "datasum_mismatch",
                    at,
                    format!("HDU {}: DATASUM does not match the data", hdu.index),
                ));
            }
        }
        out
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

impl Document {
    /// The header of HDU `index`, cards in file order. For a tile-compressed
    /// image, the header of the image it holds (as cfitsio presents it); the
    /// header of the compressed table itself is [`Hdu::header`].
    pub fn header(&self, index: usize) -> Result<Header, Error> {
        match &self.parsed {
            Parsed::Fits(hdus) => {
                let hdu = hdus.get(index).ok_or(Error::IndexOutOfRange {
                    index,
                    count: hdus.len(),
                })?;
                match &hdu.tiled {
                    Some(info) => {
                        let (records, _, cards) = fits::tiled::image_header(hdu, info)?;
                        Ok(Header::from_cards(records, cards))
                    }
                    None => Ok(hdu.full_header()),
                }
            }
            #[cfg(feature = "xisf")]
            Parsed::Xisf(_) => self
                .hdus
                .get(index)
                .map(|h| h.header.clone())
                .ok_or(Error::IndexOutOfRange {
                    index,
                    count: self.hdus.len(),
                }),
        }
    }

    /// The table of HDU `index` (`BINTABLE` or ASCII `TABLE`): its columns,
    /// and typed access to its rows.
    pub fn read_table(&self, index: usize) -> Result<crate::table::Table<'_>, Error> {
        match &self.parsed {
            Parsed::Fits(hdus) => {
                let hdu = hdus.get(index).ok_or(Error::IndexOutOfRange {
                    index,
                    count: hdus.len(),
                })?;
                crate::table::Table::open(&self.bytes, hdu)
            }
            #[cfg(feature = "xisf")]
            Parsed::Xisf(_) => Err(Error::NotATable { hdu: index }),
        }
    }

    /// A preview of HDU `index` at most `max_side` pixels on its longer
    /// side: the same stride on both axes (nearest sample, no averaging),
    /// plane 0 of a cube. Only the needed bytes (or tiles) are decoded.
    pub fn read_thumbnail(&self, index: usize, max_side: usize) -> Result<Image, Error> {
        self.read_thumbnail_as(index, max_side, OutputType::F32)
    }

    /// [`Document::read_thumbnail`] in the representation `output`.
    pub fn read_thumbnail_as(&self, index: usize, max_side: usize, output: OutputType) -> Result<Image, Error> {
        if max_side == 0 {
            return Err(Error::InvalidArgument("thumbnail size must be positive".to_string()));
        }
        let hdu = self.hdus.get(index).ok_or(Error::IndexOutOfRange {
            index,
            count: self.hdus.len(),
        })?;
        let shape = &hdu.shape;
        let longer = shape.iter().take(2).copied().max().unwrap_or(1);
        let step = longer.div_ceil(max_side).max(1);
        let mut options = ReadOptions::output(output).with_stride(vec![step, step]);
        if shape.len() > 2 {
            let start = vec![0; shape.len()];
            let mut end = vec![1; shape.len()];
            end[0] = usize::MAX;
            end[1] = usize::MAX;
            options = options.with_region(Region::new(start, end));
        }
        self.read_image(index, &options)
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
