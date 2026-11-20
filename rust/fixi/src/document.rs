//! Documents: a FITS or XISF file held in memory, parsed once.

use std::borrow::Cow;
use std::sync::OnceLock;

use crate::cfa::{self, Cfa, Debayer};
use crate::edit::{self, CardEdit, ChecksumPolicy, EditableCard, HeaderEditOptions, HeaderEditResult, Part};
use crate::error::{Error, Warning};
use crate::source::{read_range, ByteSource};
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

/// Where a document's bytes are.
enum Storage {
    /// The whole file, in memory ([`Document::from_bytes`]).
    Memory(Vec<u8>),
    /// A random-access source ([`Document::open`]); table data units, once
    /// read, are kept here.
    Lazy {
        source: Box<dyn ByteSource>,
        tables: Vec<OnceLock<Vec<u8>>>,
    },
}

/// Bytes asked for ahead when scanning a header through a source: the
/// header blocks, and often the next HDU's, in one fetch.
const SCAN_PREFETCH: usize = 64 * 1024;

/// Data read per step when checksumming through a source.
const CHECKSUM_CHUNK: usize = 4 * 1024 * 1024;

/// An HDU with its data unit at offset 0 (for decoding a data unit read
/// out of a source).
fn local(hdu: &fits::ParsedHdu) -> fits::ParsedHdu {
    let mut h = hdu.clone();
    h.data_offset = 0;
    h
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
    storage: Storage,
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
        Self::fits(Storage::Memory(bytes), parsed, warnings, options)
    }

    /// Opens a document without loading it whole (spec 7, part 2): headers
    /// are read block by block and data units skipped, then each read
    /// fetches only what it needs (the selected rows of an uncompressed
    /// image, the data unit of a tile-compressed image or of a table; table
    /// data stay loaded once read). An XISF file is read whole, its header
    /// being an XML document; a gzip / bzip2-compressed file is not a
    /// random-access source and must be inflated first.
    pub fn open(source: impl ByteSource + 'static, options: &ParseOptions) -> Result<Self, Error> {
        Self::open_boxed(Box::new(source), options)
    }

    /// [`Document::open`] for a boxed source.
    pub fn open_boxed(source: Box<dyn ByteSource>, options: &ParseOptions) -> Result<Self, Error> {
        let total = usize::try_from(source.len()).map_err(|_| Error::Source {
            reason: format!("{} bytes do not fit this platform's address space", source.len()),
        })?;
        source.prepare(&[(0, total.min(SCAN_PREFETCH) as u64)])?;
        let signature = read_range(&*source, 0, total.min(8) as u64)?;
        if is_xisf(&signature) {
            let all = read_range(&*source, 0, total as u64)?;
            return Self::from_xisf(all, options);
        }
        let (parsed, warnings) = fits::parse_hdus_with(total, options.strict(), |offset, len| {
            source.prepare(&[(offset as u64, (offset + len.max(SCAN_PREFETCH)).min(total) as u64)])?;
            read_range(&*source, offset as u64, (offset + len) as u64).map(Cow::Owned)
        })?;
        let tables = parsed.iter().map(|_| OnceLock::new()).collect();
        Self::fits(Storage::Lazy { source, tables }, parsed, warnings, options)
    }

    fn fits(
        storage: Storage,
        parsed: Vec<fits::ParsedHdu>,
        warnings: Vec<Warning>,
        options: &ParseOptions,
    ) -> Result<Self, Error> {
        let hdus = parsed.iter().map(fits::ParsedHdu::to_hdu).collect();
        let mut doc = Self {
            storage,
            options: options.clone(),
            format: Format::Fits,
            hdus,
            parsed: Parsed::Fits(parsed),
            warnings,
        };
        if options.verify_checksums {
            let found = doc.verify_checksums()?;
            doc.warnings.extend(found);
        }
        Ok(doc)
    }

    /// The data unit of `hdu`: a slice of the file in memory, or read from
    /// the source.
    fn data_unit(&self, hdu: &fits::ParsedHdu) -> Result<Cow<'_, [u8]>, Error> {
        let (start, end) = (hdu.data_offset, hdu.data_offset + hdu.data_length);
        match &self.storage {
            Storage::Memory(bytes) => Ok(Cow::Borrowed(&bytes[start..end])),
            Storage::Lazy { source, .. } => {
                source.prepare(&[(start as u64, end as u64)])?;
                read_range(&**source, start as u64, end as u64).map(Cow::Owned)
            }
        }
    }

    #[cfg(feature = "xisf")]
    fn from_xisf(bytes: Vec<u8>, options: &ParseOptions) -> Result<Self, Error> {
        let parsed = xisf::parse_xisf(&bytes, options.strict()).map_err(Error::Xisf)?;
        let hdus = xisf::logical_hdus(&parsed);
        Ok(Self {
            storage: Storage::Memory(bytes),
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

    /// The whole file, for a document held in memory; `None` for one
    /// opened from a source ([`Document::open`]).
    pub fn bytes(&self) -> Option<&[u8]> {
        match &self.storage {
            Storage::Memory(bytes) => Some(bytes),
            Storage::Lazy { .. } => None,
        }
    }

    /// Whether the document reads from a source rather than memory.
    pub fn is_lazy(&self) -> bool {
        matches!(self.storage, Storage::Lazy { .. })
    }

    /// Checks the `CHECKSUM` (whole HDU) and `DATASUM` (data) keywords of
    /// every FITS HDU that has them: one `checksum_mismatch` /
    /// `datasum_mismatch` warning per failure, none when everything matches
    /// or nothing is declared. XISF documents have none (their block
    /// checksums are checked when a block is read).
    ///
    /// A document opened from a source reads the whole file for this, in
    /// chunks; an error is a source that could not deliver it.
    pub fn verify_checksums(&self) -> Result<Vec<Warning>, Error> {
        self.verify_checksums_of(None)
    }

    fn verify_checksums_of(&self, only: Option<usize>) -> Result<Vec<Warning>, Error> {
        let mut out = Vec::new();
        let Parsed::Fits(hdus) = &self.parsed else {
            return Ok(out);
        };
        for hdu in hdus.iter().filter(|h| only.is_none_or(|i| h.index == i)) {
            let checksum = hdu.header.get("CHECKSUM").and_then(|v| v.as_str());
            let datasum = hdu.header.get("DATASUM").map(|v| v.to_text());
            if checksum.is_none() && datasum.is_none() {
                continue;
            }
            let header_len = (hdu.cards.len() * crate::FITS_CARD_SIZE).div_ceil(crate::FITS_BLOCK_SIZE)
                * crate::FITS_BLOCK_SIZE;
            let data_len = hdu.data_length.div_ceil(crate::FITS_BLOCK_SIZE) * crate::FITS_BLOCK_SIZE;
            let (header_start, data_end) = (hdu.data_offset - header_len, hdu.data_offset + data_len);
            let v = match &self.storage {
                Storage::Memory(bytes) => fits::checksum::verify(
                    &bytes[header_start..hdu.data_offset],
                    &bytes[hdu.data_offset..data_end],
                    checksum,
                    datasum.as_deref(),
                ),
                Storage::Lazy { source, .. } => {
                    let mut dsum = 0u32;
                    let mut at = hdu.data_offset;
                    while at < data_end {
                        let end = (at + CHECKSUM_CHUNK).min(data_end);
                        source.prepare(&[(at as u64, end as u64)])?;
                        dsum = fits::checksum::sum32(&read_range(&**source, at as u64, end as u64)?, dsum);
                        at = end;
                    }
                    source.prepare(&[(header_start as u64, hdu.data_offset as u64)])?;
                    let header = read_range(&**source, header_start as u64, hdu.data_offset as u64)?;
                    fits::checksum::verify_with(&header, dsum, checksum, datasum.as_deref())
                }
            };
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
        Ok(out)
    }

    /// Parse-time warnings.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Decodes the image of HDU `index`. A raw colour frame reports its
    /// [`Image::cfa`]; with [`ReadOptions::debayer`] it comes back as three
    /// planes, R, G, B (spec 10).
    pub fn read_image(&self, index: usize, options: &ReadOptions) -> Result<Image, Error> {
        if options.combine_rgb {
            if let Some(image) = self.read_rgb(index, options)? {
                return Ok(image);
            }
        }
        let Some(method) = options.debayer else {
            let mut image = self.decode_image(index, options)?;
            image.cfa = self.cfa_of(&mut image, options);
            return Ok(image);
        };
        if options.output == OutputType::Native {
            return Err(Error::InvalidArgument(format!(
                "HDU {}: debayering needs f32 or f64 output, not native",
                index
            )));
        }
        if options.stride.is_some() {
            return Err(Error::InvalidArgument(format!(
                "HDU {}: debayering cannot be combined with a stride",
                index
            )));
        }
        let mut options = options.clone();
        if let (Debayer::Superpixel, Some(region)) = (method, options.region.as_mut()) {
            // Whole 2 x 2 cells: round the box outward to even bounds (inward
            // at the edge of an odd-sized frame).
            let header = self.header(index)?;
            for d in 0..region.start.len().min(region.end.len()).min(2) {
                let size = header.get_i64(&format!("NAXIS{}", d + 1)).unwrap_or(0).max(0) as usize;
                region.start[d] -= region.start[d] % 2;
                if region.end[d] != usize::MAX && region.end[d] % 2 == 1 {
                    region.end[d] = if region.end[d] < size { region.end[d] + 1 } else { region.end[d] - 1 };
                }
            }
        }
        let mut image = self.decode_image(index, &options)?;
        image.cfa = self.cfa_of(&mut image, &options);
        if let Some(cfa) = image.cfa.clone() {
            let start = |d: usize| options.region.as_ref().and_then(|r| r.start.get(d).copied()).unwrap_or(0);
            cfa::debayer_image(&mut image, &cfa, start(0), start(1), method)?;
        }
        Ok(image)
    }

    /// The R, G and B channels of an RGB XISF image as one `[w, h, 3]`
    /// image, or None when HDU `index` is not a channel of one.
    fn read_rgb(&self, index: usize, options: &ReadOptions) -> Result<Option<Image>, Error> {
        #[cfg(feature = "xisf")]
        if let Parsed::Xisf(parsed) = &self.parsed {
            let Some(first) = parsed.rgb_first_channel(index) else {
                return Ok(None);
            };
            let mut single = options.clone();
            single.combine_rgb = false;
            single.debayer = None;
            single.cfa_pattern = None;
            let planes = [
                self.decode_image(first, &single)?,
                self.decode_image(first + 1, &single)?,
                self.decode_image(first + 2, &single)?,
            ];
            return combine_rgb(planes).map(Some);
        }
        let _ = (index, options);
        Ok(None)
    }

    /// The CFA of a decoded image: the override, else what the decoder found
    /// (XISF element), else the header.
    fn cfa_of(&self, image: &mut Image, options: &ReadOptions) -> Option<Cfa> {
        if let Some(pattern) = options.cfa_pattern {
            return cfa::overridden(image, pattern);
        }
        if image.cfa.is_some() {
            return image.cfa.clone();
        }
        cfa::detect(image)
    }

    fn decode_image(&self, index: usize, options: &ReadOptions) -> Result<Image, Error> {
        match &self.parsed {
            Parsed::Fits(hdus) => {
                let hdu = hdus.get(index).ok_or(Error::IndexOutOfRange {
                    index,
                    count: hdus.len(),
                })?;
                let strict = self.options.strict();
                if let Some(info) = &hdu.tiled {
                    return match &self.storage {
                        Storage::Memory(bytes) => fits::tiled::decode(bytes, hdu, info, strict, options),
                        // The compressed data unit only (heap included).
                        Storage::Lazy { .. } => {
                            let data = self.data_unit(hdu)?;
                            fits::tiled::decode(&data, &local(hdu), info, strict, options)
                        }
                    };
                }
                if !hdu.is_image {
                    return Err(Error::NotAnImage { hdu: index });
                }
                match &self.storage {
                    Storage::Memory(bytes) => fits::decode_image_hdu(bytes, hdu, strict, options),
                    // Only the bytes of the selected rows.
                    Storage::Lazy { source, .. } => fits::decode_image_with(hdu, strict, options, |sel, size, payload| {
                        let spans = sel.spans(size, payload);
                        let base = hdu.data_offset as u64;
                        let ranges: Vec<(u64, u64)> =
                            spans.iter().map(|&(s, e)| (base + s as u64, base + e as u64)).collect();
                        source.prepare(&ranges)?;
                        let mut buf = vec![0u8; spans.iter().map(|(s, e)| e - s).sum()];
                        let mut at = 0;
                        for &(s, e) in &ranges {
                            let n = (e - s) as usize;
                            source.read_at(s, &mut buf[at..at + n])?;
                            at += n;
                        }
                        Ok(Cow::Owned(if sel.is_full() {
                            buf
                        } else {
                            sel.gather_spans(size, &spans, &buf)
                        }))
                    }),
                }
            }
            #[cfg(feature = "xisf")]
            Parsed::Xisf(parsed) => {
                if index >= self.hdus.len() {
                    return Err(Error::IndexOutOfRange {
                        index,
                        count: self.hdus.len(),
                    });
                }
                let Storage::Memory(bytes) = &self.storage else {
                    unreachable!("XISF documents are held in memory");
                };
                xisf::decode_image(bytes, parsed, index, options)
            }
        }
    }
}

impl Document {
    /// The cards of HDU `index` a user may edit (spec 11): all but the
    /// locked ones (what the data's layout and meaning depend on) and the
    /// checksums. Uncompressed FITS HDUs only, in this phase.
    pub fn editable_cards(&self, index: usize) -> Result<Vec<EditableCard>, Error> {
        #[cfg(feature = "xisf")]
        if let (Parsed::Xisf(parsed), Storage::Memory(bytes)) = (&self.parsed, &self.storage) {
            return xisf::edit::editable_cards(bytes, parsed, index);
        }
        let hdu = self.editable_hdu(index)?;
        Ok(edit::editable(&hdu.records, hdu.tiled.is_some()))
    }

    fn editable_hdu(&self, index: usize) -> Result<&fits::ParsedHdu, Error> {
        let Parsed::Fits(hdus) = &self.parsed else {
            return Err(Error::Unsupported { hdu: Some(index), what: "editing an XISF header".to_string() });
        };
        let hdu = hdus.get(index).ok_or(Error::IndexOutOfRange { index, count: hdus.len() })?;
        Ok(hdu)
    }

    /// HDU `index` with its header rebuilt from `cards` (the full, ordered
    /// list of editable cards wanted), as parts of the new file: the bytes
    /// before the header and from the data on are ranges of this one, never
    /// copied (spec 11).
    pub fn edit_header(&self, index: usize, cards: &[CardEdit], options: &HeaderEditOptions) -> Result<HeaderEditResult, Error> {
        // XISF (phase 3): the image's FITSKeyword elements; no checksums to keep.
        #[cfg(feature = "xisf")]
        if let (Parsed::Xisf(parsed), Storage::Memory(bytes)) = (&self.parsed, &self.storage) {
            let _ = options;
            return xisf::edit::edit_header(bytes, parsed, index, cards);
        }
        let hdu = self.editable_hdu(index)?;
        let header_len = (hdu.cards.len() * crate::FITS_CARD_SIZE).div_ceil(crate::FITS_BLOCK_SIZE) * crate::FITS_BLOCK_SIZE;
        let header_start = hdu.data_offset - header_len;
        let total = match &self.storage {
            Storage::Memory(bytes) => bytes.len() as u64,
            Storage::Lazy { source, .. } => source.len(),
        };
        let mut warnings = Vec::new();

        // The data does not change: its sum is the old DATASUM when there is
        // one, else read once (only when a checksum is wanted).
        // Keep: the checksum cards the HDU had, no more. Always: both.
        let (has_checksum, has_datasum) = (hdu.header.contains_key("CHECKSUM"), hdu.header.contains_key("DATASUM"));
        let (checksum, datasum_card) = match options.checksum {
            ChecksumPolicy::Keep => (has_checksum, has_datasum),
            ChecksumPolicy::Always => (true, true),
            ChecksumPolicy::Remove => (false, false),
        };
        let sums = if checksum || datasum_card {
            let declared = hdu.header.get("DATASUM").and_then(|v| v.to_text().trim().parse::<u32>().ok());
            let datasum = match declared {
                Some(sum) => sum,
                None => self.data_sum(hdu)?,
            };
            Some(edit::Checksums { datasum, checksum, datasum_card })
        } else {
            None
        };
        if hdu.header.contains_key("CHECKSUM") || hdu.header.contains_key("DATASUM") {
            for w in self.verify_checksums_of(Some(index))? {
                warnings.push(Warning::new(
                    "checksum_was_invalid",
                    Some(index),
                    format!("{} (before the edit)", w.message),
                ));
            }
        }

        let rebuilt = edit::rebuild(index, hdu.tiled.is_some(), &hdu.records, cards, sums)?;
        warnings.extend(rebuilt.warnings);
        let new_header = rebuilt.blocks;
        let length = header_start as u64 + new_header.len() as u64 + (total - hdu.data_offset as u64);
        let mut parts = Vec::with_capacity(3);
        if header_start > 0 {
            parts.push(Part::Source { start: 0, end: header_start as u64 });
        }
        parts.push(Part::Bytes(new_header));
        if (hdu.data_offset as u64) < total {
            parts.push(Part::Source { start: hdu.data_offset as u64, end: total });
        }
        Ok(HeaderEditResult { parts, length, cards: rebuilt.cards, warnings })
    }

    /// The ones' complement sum of an HDU's data blocks (padding included).
    fn data_sum(&self, hdu: &fits::ParsedHdu) -> Result<u32, Error> {
        let data_len = hdu.data_length.div_ceil(crate::FITS_BLOCK_SIZE) * crate::FITS_BLOCK_SIZE;
        let (start, end) = (hdu.data_offset, hdu.data_offset + data_len);
        match &self.storage {
            Storage::Memory(bytes) => Ok(fits::checksum::sum32(&bytes[start..end], 0)),
            Storage::Lazy { source, .. } => {
                let mut dsum = 0u32;
                let mut at = start;
                while at < end {
                    let next = (at + CHECKSUM_CHUNK).min(end);
                    source.prepare(&[(at as u64, next as u64)])?;
                    dsum = fits::checksum::sum32(&read_range(&**source, at as u64, next as u64)?, dsum);
                    at = next;
                }
                Ok(dsum)
            }
        }
    }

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
                match &self.storage {
                    Storage::Memory(bytes) => crate::table::Table::open(bytes, hdu),
                    Storage::Lazy { tables, .. } => {
                        // Not a table: answer without reading anything.
                        if crate::table::Table::kind_of(hdu).is_none() {
                            return Err(Error::NotATable { hdu: index });
                        }
                        let cell = &tables[index];
                        if cell.get().is_none() {
                            let data = self.data_unit(hdu)?.into_owned();
                            let _ = cell.set(data);
                        }
                        let data = cell.get().expect("set above");
                        crate::table::Table::open(data, &local(hdu))
                    }
                }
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
            .field("lazy", &self.is_lazy())
            .field("hdus", &self.hdus.len())
            .finish()
    }
}

/// Whether `bytes` start with the XISF 1.0 signature.
pub fn is_xisf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"XISF0100")
}

/// Stacks three single-channel images (same shape and type) into one colour
/// image, R, G, B planes in turn; the header is the first channel's, made 3-D.
#[cfg(feature = "xisf")]
fn combine_rgb(planes: [Image; 3]) -> Result<Image, Error> {
    use crate::header::Value;
    use crate::image::PixelData;
    let [r, g, b] = planes;
    if g.shape != r.shape || b.shape != r.shape || g.data.dtype() != r.data.dtype() || b.data.dtype() != r.data.dtype() {
        return Err(Error::InvalidArgument(format!("HDU {}: RGB channels differ in shape or type", r.index)));
    }
    macro_rules! stack {
        ($($variant:ident),*) => {
            match (r.data, g.data, b.data) {
                $((PixelData::$variant(mut x), PixelData::$variant(y), PixelData::$variant(z)) => {
                    x.extend(y);
                    x.extend(z);
                    PixelData::$variant(x)
                })*
                _ => unreachable!("dtypes checked above"),
            }
        };
    }
    let finite_min = |a: f64, b: f64| if a.is_nan() { b } else if b.is_nan() { a } else { a.min(b) };
    let finite_max = |a: f64, b: f64| if a.is_nan() { b } else if b.is_nan() { a } else { a.max(b) };
    let mut out = Image {
        index: r.index,
        extname: None,
        format: r.format,
        naxis: 3,
        shape: vec![r.shape[0], r.shape[1], 3],
        output: r.output,
        data: PixelData::U8(Vec::new()),
        scaling: r.scaling,
        min: finite_min(finite_min(r.min, g.min), b.min),
        max: finite_max(finite_max(r.max, g.max), b.max),
        blank_count: r.blank_count + g.blank_count + b.blank_count,
        nan_count: r.nan_count + g.nan_count + b.nan_count,
        header: r.header,
        properties: r.properties,
        warnings: [r.warnings, g.warnings, b.warnings].concat(),
        compression: r.compression,
        compressed_header: r.compressed_header,
        cfa: None,
    };
    out.data = stack!(U8, I8, I16, U16, I32, U32, I64, U64, F32, F64);
    let h = &mut out.header;
    h.insert("NAXIS", Value::Int(3));
    h.insert("NAXIS3", Value::Int(3));
    h.insert("CTYPE3", Value::String("RGB".into()));
    h.insert("FIXI_COLORSPACE", Value::String("RGB".into()));
    h.remove("FIXI_CHANNEL");
    h.remove("EXTNAME");
    Ok(out)
}
