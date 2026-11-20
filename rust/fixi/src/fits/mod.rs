//! FITS parsing (headers, HDU layout) and image decoding.

pub(crate) mod checksum;
pub(crate) mod heap;
pub(crate) mod tiled;

use std::collections::BTreeMap;

use crate::error::{Error, Warning};
use crate::hdu::{Hdu, HduKind};
use crate::header::{self as hdr, Card, Header, Value};
use crate::image::{Image, OutputType, PixelData, ReadOptions, Scaling};
use crate::pixels::{self, Mode, Out, Pixels};
use crate::region::{update_header, Selection};
use crate::document::Format;
use crate::{FITS_BLOCK_SIZE, FITS_CARD_SIZE, VALID_BITPIX};

/// An HDU as parsed from the file, before any data is decoded.
#[derive(Debug, Clone)]
pub(crate) struct ParsedHdu {
    pub(crate) index: usize,
    /// Flat keyword map (first value of each keyword).
    pub(crate) header: BTreeMap<String, Value>,
    /// Raw 80-character lines, `END` included.
    pub(crate) cards: Vec<String>,
    /// Parsed cards, in file order.
    pub(crate) records: Vec<Card>,
    pub(crate) data_offset: usize,
    pub(crate) data_length: usize,
    pub(crate) extname: Option<String>,
    pub(crate) xtension: Option<String>,
    pub(crate) bitpix: Option<i32>,
    pub(crate) naxis: Option<i32>,
    pub(crate) axes: Vec<usize>,
    pub(crate) is_image: bool,
    /// Compression keywords, for a tile-compressed image.
    pub(crate) tiled: Option<tiled::TiledInfo>,
}

impl ParsedHdu {
    /// The header as found in the file.
    pub(crate) fn full_header(&self) -> Header {
        Header::from_cards(self.records.clone(), self.cards.clone())
    }

    pub(crate) fn to_hdu(&self) -> Hdu {
        if let Some(info) = &self.tiled {
            return Hdu {
                index: self.index,
                kind: HduKind::CompressedImage,
                header: self.full_header(),
                extname: self.extname.clone(),
                xtension: self.xtension.clone(),
                bitpix: Some(info.zbitpix),
                naxis: Some(info.znaxis.len() as i32),
                shape: info.znaxis.clone(),
                data_offset: self.data_offset,
                data_len: self.data_length,
                compression: Some(info.public()),
            };
        }
        let kind = if self.is_image {
            HduKind::Image
        } else {
            match self.xtension.as_deref() {
                Some("BINTABLE") => HduKind::BinTable,
                Some("TABLE") => HduKind::AsciiTable,
                _ => HduKind::Other,
            }
        };
        Hdu {
            index: self.index,
            kind,
            header: self.full_header(),
            extname: self.extname.clone(),
            xtension: self.xtension.clone(),
            bitpix: self.bitpix,
            naxis: self.naxis,
            shape: self.axes.clone(),
            data_offset: self.data_offset,
            data_len: self.data_length,
            compression: None,
        }
    }
}

/// Parsed cards, their flat keyword map, and the warnings.
pub(crate) type ParsedHeader = (Vec<Card>, BTreeMap<String, Value>, Vec<Warning>);

/// Parses header lines into cards and their flat keyword map.
pub(crate) fn parse_header(lines: &[&[u8]], hdu: usize, strict: bool) -> Result<ParsedHeader, Error> {
    let (records, warnings) = hdr::parse_cards(lines, hdu, strict)?;
    let values = Header::from_cards(records, Vec::new());
    let map = values.values().clone();
    Ok((values.cards().to_vec(), map, warnings))
}

fn fits_error(hdu: usize, reason: impl Into<String>) -> Error {
    Error::Fits {
        hdu,
        reason: reason.into(),
    }
}

fn overflow(hdu: usize, what: &str) -> Error {
    fits_error(hdu, format!("{} overflow", what))
}

pub(crate) fn parse_hdus(bytes: &[u8], strict: bool) -> Result<(Vec<ParsedHdu>, Vec<Warning>), Error> {
    parse_hdus_with(bytes.len(), strict, |offset, len| Ok(std::borrow::Cow::Borrowed(&bytes[offset..offset + len])))
}

/// Header blocks read at a time when scanning a source.
pub(crate) const SCAN_BLOCKS: usize = 1;

/// Parses the HDU structure of a file of `total` bytes, reading only header
/// blocks through `read(offset, len)`; data units are skipped by offset
/// arithmetic (spec 7, part 2).
pub(crate) fn parse_hdus_with<'a>(
    total: usize,
    strict: bool,
    mut read: impl FnMut(usize, usize) -> Result<std::borrow::Cow<'a, [u8]>, Error>,
) -> Result<(Vec<ParsedHdu>, Vec<Warning>), Error> {
    let mut hdus: Vec<ParsedHdu> = Vec::new();
    let mut all_warnings: Vec<Warning> = Vec::new();
    let mut offset = 0usize;
    let mut index = 0usize;

    while offset < total {
        let header_start = offset;
        let mut cards: Vec<String> = Vec::new();
        let mut head: Vec<u8> = Vec::new();

        'blocks: loop {
            if offset + FITS_CARD_SIZE > total {
                return Err(Error::Truncated {
                    hdu: index,
                    needed: offset + FITS_CARD_SIZE - header_start,
                    available: total - header_start,
                });
            }
            // A header block, or the whole cards left in the file.
            let n = (FITS_BLOCK_SIZE * SCAN_BLOCKS).min(total - offset) / FITS_CARD_SIZE * FITS_CARD_SIZE;
            let block = read(offset, n)?;
            for card_bytes in block.as_chunks::<FITS_CARD_SIZE>().0 {
                offset += FITS_CARD_SIZE;
                head.extend_from_slice(card_bytes);
                cards.push(String::from_utf8_lossy(card_bytes).into_owned());
                if card_bytes.starts_with(b"END     ") {
                    break 'blocks;
                }
            }
        }
        let lines: Vec<&[u8]> = head.chunks(FITS_CARD_SIZE).collect();
        let (records, header, warnings) = parse_header(&lines, index, strict)?;
        all_warnings.extend(warnings);
        let header_len = offset - header_start;
        let header_pad = padding_len(header_len);

        if offset + header_pad > total {
            return Err(Error::Truncated {
                hdu: index,
                needed: header_len + header_pad,
                available: total - header_start,
            });
        }
        offset += header_pad;

        let bitpix = get_i32(&header, "BITPIX");
        let naxis = get_i32(&header, "NAXIS");
        let axes = collect_axes(&header, naxis);

        let pcount = get_i64(&header, "PCOUNT").unwrap_or(0);
        let gcount = get_i64(&header, "GCOUNT").unwrap_or(1);

        if pcount < 0 {
            return Err(Error::InvalidKeyword {
                hdu: index,
                key: "PCOUNT".to_string(),
                reason: format!("negative value {}", pcount),
            });
        }
        if gcount < 1 {
            return Err(Error::InvalidKeyword {
                hdu: index,
                key: "GCOUNT".to_string(),
                reason: format!("value {} is below 1", gcount),
            });
        }

        let bytes_per_pixel = bitpix.map(|v| (v.unsigned_abs() as usize) / 8).unwrap_or(0);

        let pixel_count = axes_product(&axes).ok_or_else(|| overflow(index, "axis product"))?;

        let mut data_length = if naxis.unwrap_or(0) > 0 && bytes_per_pixel > 0 {
            pixel_count
                .checked_mul(bytes_per_pixel)
                .ok_or_else(|| overflow(index, "data length"))?
        } else {
            0usize
        };

        data_length = usize::try_from(pcount)
            .ok()
            .and_then(|p| data_length.checked_add(p))
            .ok_or_else(|| overflow(index, "data length (PCOUNT)"))?;

        data_length = usize::try_from(gcount)
            .ok()
            .and_then(|g| data_length.checked_mul(g))
            .ok_or_else(|| overflow(index, "data length (GCOUNT)"))?;

        let data_offset = offset;
        let available = total - data_offset;
        if data_length > available {
            return Err(Error::Truncated {
                hdu: index,
                needed: data_length,
                available,
            });
        }

        let data_pad = padding_len(data_length);
        let next_offset = data_offset
            .checked_add(data_length)
            .and_then(|v| v.checked_add(data_pad))
            .ok_or_else(|| overflow(index, "offset"))?;

        if next_offset > total {
            return Err(Error::Truncated {
                hdu: index,
                needed: data_length + data_pad,
                available,
            });
        }

        validate_hdu(index, &header, bitpix, naxis, &axes, strict)?;

        let xtension = get_string(&header, "XTENSION").map(|v| v.to_ascii_uppercase());
        let is_image = is_image_hdu(index, xtension.as_deref(), bitpix, naxis);

        let extname = get_string(&header, "EXTNAME");

        // A compressed image with unusable compression keywords is an error
        // in strict mode and an ordinary binary table in compat mode.
        let tiled = match tiled::detect(index, xtension.as_deref(), &header) {
            Some(Ok(info)) => Some(info),
            Some(Err(error)) if strict => return Err(error),
            _ => None,
        };

        hdus.push(ParsedHdu {
            index,
            header,
            cards,
            records,
            data_offset,
            data_length,
            extname,
            xtension,
            bitpix,
            naxis,
            axes,
            is_image,
            tiled,
        });
        offset = next_offset;
        index += 1;
    }

    if hdus.is_empty() {
        return Err(Error::InvalidArgument("no HDUs were found in FITS payload".to_string()));
    }

    Ok((hdus, all_warnings))
}

pub(crate) fn decode_image_hdu(
    bytes: &[u8],
    hdu: &ParsedHdu,
    strict: bool,
    options: &ReadOptions,
) -> Result<Image, Error> {
    decode_image_with(hdu, strict, options, |selection, size, payload_len| {
        let whole = &bytes[hdu.data_offset..hdu.data_offset + payload_len];
        Ok(if selection.is_full() {
            std::borrow::Cow::Borrowed(whole)
        } else {
            std::borrow::Cow::Owned(selection.gather(whole, size))
        })
    })
}

/// Decodes an uncompressed image whose selected samples' bytes `fetch`
/// provides: `fetch(selection, sample_size, payload_len)` returns them in
/// output order (the whole payload for a full read).
pub(crate) fn decode_image_with<'b>(
    hdu: &ParsedHdu,
    strict: bool,
    options: &ReadOptions,
    fetch: impl FnOnce(&Selection, usize, usize) -> Result<std::borrow::Cow<'b, [u8]>, Error>,
) -> Result<Image, Error> {
    let bitpix = hdu.bitpix.ok_or_else(|| Error::MissingKeyword {
        hdu: hdu.index,
        key: "BITPIX".to_string(),
    })?;

    if !VALID_BITPIX.contains(&bitpix) {
        return Err(Error::InvalidKeyword {
            hdu: hdu.index,
            key: "BITPIX".to_string(),
            reason: format!("unsupported value {}", bitpix),
        });
    }

    let naxis = hdu.naxis.ok_or_else(|| Error::MissingKeyword {
        hdu: hdu.index,
        key: "NAXIS".to_string(),
    })?;

    if naxis < 1 {
        return Err(Error::InvalidKeyword {
            hdu: hdu.index,
            key: "NAXIS".to_string(),
            reason: format!("image has invalid value {}", naxis),
        });
    }

    // Region / stride (spec 7): only the selected samples' bytes are
    // copied out of the data unit, then decoded exactly like a whole image.
    let selection = Selection::resolve(hdu.index, &hdu.axes, options.region.as_ref(), options.stride.as_deref())?;
    let shape = selection.out_shape();

    let bytes_per_pixel = (bitpix.unsigned_abs() as usize) / 8;
    let pixel_count = axes_product(&hdu.axes).ok_or_else(|| overflow(hdu.index, "axis product"))?;
    let payload_len = pixel_count
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| overflow(hdu.index, "pixel payload"))?;

    if payload_len > hdu.data_length {
        return Err(Error::Truncated {
            hdu: hdu.index,
            needed: payload_len,
            available: hdu.data_length,
        });
    }

    let fetched = fetch(&selection, bytes_per_pixel, payload_len)?;
    let raw: &[u8] = &fetched;

    let bzero = get_f64(&hdu.header, "BZERO").unwrap_or(0.0);
    let bscale = get_f64(&hdu.header, "BSCALE").unwrap_or(1.0);

    let mut warnings: Vec<Warning> = Vec::new();
    let blank = resolve_blank(hdu.index, &hdu.header, bitpix, strict, &mut warnings)?;

    let n = selection.len();
    let unsigned64 = bitpix == 64 && unsigned_convention(bitpix, bzero, bscale, &hdu.cards);
    let (data, stats, scaling) = match options.output {
        OutputType::F32 => {
            let p = physical::<f32>(raw, bitpix, n, blank, bzero, bscale, unsigned64);
            (PixelData::F32(p.data), (p.min, p.max, p.nan_count, p.blank_count), None)
        }
        OutputType::F64 => {
            let p = physical::<f64>(raw, bitpix, n, blank, bzero, bscale, unsigned64);
            (PixelData::F64(p.data), (p.min, p.max, p.nan_count, p.blank_count), None)
        }
        OutputType::Native => {
            let unsigned = unsigned_convention(bitpix, bzero, bscale, &hdu.cards);
            native(raw, bitpix, n, blank, bzero, bscale, unsigned)
        }
    };
    let (min, max, nan_count, blank_count) = stats;

    let mut header = hdu.full_header();
    match options.output {
        OutputType::F32 => {
            // Unchanged since 0.1: what JS9 receives (it never re-applies
            // BZERO / BSCALE, and reads BLANK only for integer data).
            header.insert("FIXI_ORIG_BITPIX", Value::Int(bitpix as i64));
            header.insert("BITPIX", Value::Int(-32));
        }
        OutputType::F64 => {
            header.insert("FIXI_ORIG_BITPIX", Value::Int(bitpix as i64));
            header.insert("BITPIX", Value::Int(-64));
            for key in ["BZERO", "BSCALE", "BLANK"] {
                header.remove(key);
            }
        }
        OutputType::Native => {}
    }
    update_header(&mut header, &selection);

    Ok(Image {
        index: hdu.index,
        extname: hdu.extname.clone(),
        format: Format::Fits,
        naxis: naxis as usize,
        shape,
        output: options.output,
        data,
        scaling,
        min,
        max,
        blank_count,
        nan_count,
        header,
        properties: BTreeMap::new(),
        warnings,
        compression: None,
        compressed_header: None,
        cfa: None,
    })
}

/// Physical values, `BLANK` -> NaN: one loop per BITPIX, dispatched once
/// (spec 9). The BLANK test needs the raw stored integer, before BZERO /
/// BSCALE. `as_chunks` yields fixed-size arrays: no per-pixel bounds checks.
fn physical<E: Out>(
    raw: &[u8],
    bitpix: i32,
    n: usize,
    blank: Option<i64>,
    bzero: f64,
    bscale: f64,
    unsigned64: bool,
) -> Pixels<E> {
    let mode = Mode::new(bzero, bscale, matches!(bitpix, 8 | 16 | 32));
    match bitpix {
        // Unsigned 64-bit convention: stored + 2^63 computed exactly (as
        // cfitsio does), then rounded once. In f64, stored and BZERO would
        // each be rounded first (-2^63 + 1 + 2^63 gave 0).
        64 if unsigned64 => {
            let stored = raw.as_chunks::<8>().0.iter().map(|&c| i64::from_be_bytes(c));
            let values = stored.map(|v| {
                if Some(v) == blank {
                    f64::NAN
                } else {
                    ((v ^ i64::MIN) as u64) as f64
                }
            });
            // Stored integers are never NaN: every NaN is a BLANK pixel.
            let mut p = pixels::floats(values, n, None);
            p.blank_count = p.nan_count;
            p.nan_count = 0;
            p
        }
        8 => pixels::integers(raw.iter().map(|&b| b as i64), n, blank, mode),
        16 => match (mode, blank) {
            (Mode::Offset(offset), None) if offset.abs() <= pixels::I16_OFFSET_LIMIT => {
                pixels::i16_offset(raw.as_chunks::<2>().0, offset as i32)
            }
            _ => pixels::integers(raw.as_chunks::<2>().0.iter().map(|&c| i16::from_be_bytes(c) as i64), n, blank, mode),
        },
        32 => pixels::integers(raw.as_chunks::<4>().0.iter().map(|&c| i32::from_be_bytes(c) as i64), n, blank, mode),
        64 => pixels::integers(raw.as_chunks::<8>().0.iter().map(|&c| i64::from_be_bytes(c)), n, blank, mode),
        -32 if bzero == 0.0 && bscale == 1.0 => {
            pixels::f32s(raw.as_chunks::<4>().0.iter().map(|&c| f32::from_be_bytes(c)), n, true)
        }
        -32 => pixels::floats(raw.as_chunks::<4>().0.iter().map(|&c| f32::from_be_bytes(c) as f64), n, Some((bzero, bscale))),
        _ => pixels::floats(raw.as_chunks::<8>().0.iter().map(|&c| f64::from_be_bytes(c)), n, Some((bzero, bscale))),
    }
}

type Stats = (f64, f64, usize, usize);

/// Whether BZERO / BSCALE are the unsigned (or, for BITPIX 8, signed)
/// integer convention: BSCALE 1 and BZERO -128, 2^15, 2^31 or 2^63.
/// BZERO = 2^63 is compared on the card text: 2^63 is an f64, but so is
/// every integer from 2^63 - 512 up, so the parsed value cannot tell.
pub(crate) fn unsigned_convention(bitpix: i32, bzero: f64, bscale: f64, cards: &[String]) -> bool {
    if bscale != 1.0 {
        return false;
    }
    match bitpix {
        8 => bzero == -128.0,
        16 => bzero == 32768.0,
        32 => bzero == 2147483648.0,
        64 => cards
            .iter()
            .find(|c| c.get(..8).map(str::trim_end) == Some("BZERO") && c.get(8..10) == Some("= "))
            .and_then(|c| c.get(10..))
            .map(|v| {
                let v = v.split('/').next().unwrap_or("").trim();
                let v = v.strip_prefix('+').unwrap_or(v);
                let v = v.strip_suffix(".0").or_else(|| v.strip_suffix('.')).unwrap_or(v);
                v == "9223372036854775808"
            })
            .unwrap_or(false),
        _ => false,
    }
}

/// [`OutputType::Native`]: stored values, with the unsigned conventions
/// applied exactly (a flip of the sign bit).
fn native(
    raw: &[u8],
    bitpix: i32,
    n: usize,
    blank: Option<i64>,
    bzero: f64,
    bscale: f64,
    unsigned: bool,
) -> (PixelData, Stats, Option<Scaling>) {
    match bitpix {
        8 => native_ints(raw.iter().map(|&b| b as i64), bitpix, n, blank, bzero, bscale, unsigned),
        16 => native_ints(raw.as_chunks::<2>().0.iter().map(|&c| i16::from_be_bytes(c) as i64), bitpix, n, blank, bzero, bscale, unsigned),
        32 => native_ints(raw.as_chunks::<4>().0.iter().map(|&c| i32::from_be_bytes(c) as i64), bitpix, n, blank, bzero, bscale, unsigned),
        64 => native_ints(raw.as_chunks::<8>().0.iter().map(|&c| i64::from_be_bytes(c)), bitpix, n, blank, bzero, bscale, unsigned),
        -32 => {
            let p = pixels::native(raw.as_chunks::<4>().0.iter().map(|&c| f32::from_be_bytes(c)), n, |x| x as f64, |_| false);
            let stats = (p.min, p.max, p.nan_count, 0);
            (PixelData::F32(p.data), stats, float_scaling(bzero, bscale))
        }
        _ => {
            let p = pixels::native(raw.as_chunks::<8>().0.iter().map(|&c| f64::from_be_bytes(c)), n, |x| x, |_| false);
            let stats = (p.min, p.max, p.nan_count, 0);
            (PixelData::F64(p.data), stats, float_scaling(bzero, bscale))
        }
    }
}

fn float_scaling(bzero: f64, bscale: f64) -> Option<Scaling> {
    (bzero != 0.0 || bscale != 1.0).then_some(Scaling {
        bzero,
        bscale,
        blank: None,
    })
}

/// Native integers of `bitpix` bits from raw stored values (also used for
/// tile-compressed images).
pub(crate) fn native_ints(
    raw: impl Iterator<Item = i64>,
    bitpix: i32,
    n: usize,
    blank: Option<i64>,
    bzero: f64,
    bscale: f64,
    unsigned: bool,
) -> (PixelData, Stats, Option<Scaling>) {
    // Scaling left to apply, with BLANK as a value of the returned type.
    let scaling = |blank_native: Option<i64>| {
        if unsigned {
            blank_native.map(|b| Scaling {
                bzero: 0.0,
                bscale: 1.0,
                blank: Some(b),
            })
        } else if bzero == 0.0 && bscale == 1.0 && blank.is_none() {
            None
        } else {
            Some(Scaling {
                bzero,
                bscale,
                blank: blank_native,
            })
        }
    };
    macro_rules! ints {
        ($variant:ident, $t:ty, $to_native:expr) => {{
            let to_native = $to_native;
            let b: Option<$t> = blank.map(to_native);
            let p = pixels::native(raw.map(to_native), n, |x: $t| x as f64, |x: $t| Some(x) == b);
            let stats = (p.min, p.max, p.nan_count, p.blank_count);
            // A u64 BLANK above i64::MAX keeps its bits (2's complement).
            (PixelData::$variant(p.data), stats, scaling(b.map(|b| b as i64)))
        }};
    }
    match (bitpix, unsigned) {
        (8, false) => ints!(U8, u8, |r: i64| r as u8),
        (8, true) => ints!(I8, i8, |r: i64| (r as u8 ^ 0x80) as i8),
        (16, false) => ints!(I16, i16, |r: i64| r as i16),
        (16, true) => ints!(U16, u16, |r: i64| r as u16 ^ 0x8000),
        (32, false) => ints!(I32, i32, |r: i64| r as i32),
        (32, true) => ints!(U32, u32, |r: i64| r as u32 ^ 0x8000_0000),
        (_, false) => ints!(I64, i64, |r: i64| r),
        (_, true) => ints!(U64, u64, |r: i64| r as u64 ^ (1 << 63)),
    }
}

/// The `BLANK` value to apply to this HDU, if any (FITS 4.0 §4.4.2.5).
///
/// Only integer images have undefined pixels; the value is compared with the
/// raw stored integer. Anything unusable is reported, not applied.
pub(crate) fn resolve_blank(
    index: usize,
    header: &BTreeMap<String, Value>,
    bitpix: i32,
    strict: bool,
    warnings: &mut Vec<Warning>,
) -> Result<Option<i64>, Error> {
    let value = match header.get("BLANK") {
        Some(value) => value,
        None => return Ok(None),
    };
    let at = Some(index);

    if bitpix < 0 {
        warnings.push(Warning::new(
            "blank_on_float_image",
            at,
            format!(
                "HDU {}: BLANK ignored, it only applies to integer images (BITPIX = {})",
                index, bitpix
            ),
        ));
        return Ok(None);
    }

    let blank = match value {
        Value::Int(v) => *v,
        other => {
            let shown = match other {
                Value::String(s) => format!("'{}'", s),
                v => v.to_text(),
            };
            if strict {
                return Err(Error::InvalidKeyword {
                    hdu: index,
                    key: "BLANK".to_string(),
                    reason: format!("expected an integer, got {}", shown),
                });
            }
            warnings.push(Warning::new(
                "invalid_blank",
                at,
                format!("HDU {}: BLANK ignored, expected an integer, got {}", index, shown),
            ));
            return Ok(None);
        }
    };

    let (lo, hi) = match bitpix {
        8 => (0, u8::MAX as i64),
        16 => (i16::MIN as i64, i16::MAX as i64),
        32 => (i32::MIN as i64, i32::MAX as i64),
        _ => (i64::MIN, i64::MAX),
    };
    if blank < lo || blank > hi {
        warnings.push(Warning::new(
            "blank_out_of_range",
            at,
            format!(
                "HDU {}: BLANK = {} ignored, outside the range of BITPIX = {}",
                index, blank, bitpix
            ),
        ));
        return Ok(None);
    }

    Ok(Some(blank))
}

fn is_image_hdu(index: usize, xtension: Option<&str>, bitpix: Option<i32>, naxis: Option<i32>) -> bool {
    if !bitpix.map(|b| VALID_BITPIX.contains(&b)).unwrap_or(false) {
        return false;
    }
    if naxis.unwrap_or(0) <= 0 {
        return false;
    }

    if index == 0 {
        return true;
    }

    matches!(xtension, Some("IMAGE"))
}

fn validate_hdu(
    index: usize,
    header: &BTreeMap<String, Value>,
    bitpix: Option<i32>,
    naxis: Option<i32>,
    axes: &[usize],
    strict: bool,
) -> Result<(), Error> {
    if !strict {
        return Ok(());
    }

    let missing = |key: &str| Error::MissingKeyword {
        hdu: index,
        key: key.to_string(),
    };
    let invalid = |key: &str, reason: String| Error::InvalidKeyword {
        hdu: index,
        key: key.to_string(),
        reason,
    };

    if index == 0 {
        let simple = matches!(header.get("SIMPLE"), Some(Value::Bool(true)));
        if !simple {
            return Err(invalid("SIMPLE", "primary HDU must have SIMPLE = T".to_string()));
        }
    } else if get_string(header, "XTENSION").is_none() {
        return Err(missing("XTENSION"));
    }

    let bitpix = bitpix.ok_or_else(|| missing("BITPIX"))?;
    if !VALID_BITPIX.contains(&bitpix) {
        return Err(invalid("BITPIX", format!("invalid value {}", bitpix)));
    }

    let naxis = naxis.ok_or_else(|| missing("NAXIS"))?;
    if naxis < 0 {
        return Err(invalid("NAXIS", format!("invalid value {}", naxis)));
    }

    for axis_index in 1..=naxis as usize {
        let key = format!("NAXIS{}", axis_index);
        let axis = get_i64(header, &key).ok_or_else(|| missing(&key))?;
        if axis < 0 {
            return Err(invalid(&key, format!("invalid value {}", axis)));
        }
    }

    if naxis > 0 && axes.is_empty() {
        return Err(missing("NAXIS1"));
    }

    Ok(())
}

fn collect_axes(header: &BTreeMap<String, Value>, naxis: Option<i32>) -> Vec<usize> {
    // NAXIS is at most 999 by the standard; never trust it for allocation.
    let n = naxis.unwrap_or(0).clamp(0, 999) as usize;
    (1..=n)
        .map(|i| {
            let axis = get_i64(header, &format!("NAXIS{}", i)).unwrap_or(0);
            usize::try_from(axis.max(0)).unwrap_or(usize::MAX)
        })
        .collect()
}

fn axes_product(axes: &[usize]) -> Option<usize> {
    axes.iter().try_fold(1usize, |acc, axis| acc.checked_mul(*axis))
}

fn padding_len(length: usize) -> usize {
    (FITS_BLOCK_SIZE - (length % FITS_BLOCK_SIZE)) % FITS_BLOCK_SIZE
}

fn get_i64(header: &BTreeMap<String, Value>, key: &str) -> Option<i64> {
    header.get(key).and_then(Value::as_i64)
}

fn get_i32(header: &BTreeMap<String, Value>, key: &str) -> Option<i32> {
    get_i64(header, key).and_then(|value| i32::try_from(value).ok())
}

fn get_f64(header: &BTreeMap<String, Value>, key: &str) -> Option<f64> {
    header.get(key).and_then(Value::as_f64)
}

fn get_string(header: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    header.get(key).map(Value::to_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(line: &str) -> Vec<u8> {
        let mut out = line.as_bytes().to_vec();
        out.resize(FITS_CARD_SIZE, b' ');
        out
    }

    /// One-HDU image; `extra` cards go after the NAXISn cards, `data` is the
    /// big-endian payload.
    fn make_fits(bitpix: i32, width: usize, height: usize, extra: &[&str], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(card("SIMPLE  =                    T"));
        out.extend(card(&format!("BITPIX  = {:>20}", bitpix)));
        out.extend(card("NAXIS   =                    2"));
        out.extend(card(&format!("NAXIS1  = {:>20}", width)));
        out.extend(card(&format!("NAXIS2  = {:>20}", height)));
        for line in extra {
            out.extend(card(line));
        }
        out.extend(card("END"));
        out.resize(out.len() + padding_len(out.len()), b' ');
        out.extend_from_slice(data);
        out.resize(out.len() + padding_len(data.len()), 0);
        out
    }

    fn decode(fits: &[u8], strict: bool) -> Result<Image, Error> {
        let (hdus, _) = parse_hdus(fits, strict)?;
        decode_image_hdu(fits, &hdus[0], strict, &ReadOptions::default())
    }

    fn codes(image: &Image) -> Vec<&'static str> {
        image.warnings.iter().map(|w| w.code).collect()
    }

    fn nan_indexes(image: &[f32]) -> Vec<usize> {
        image.iter().enumerate().filter(|(_, v)| v.is_nan()).map(|(i, _)| i).collect()
    }

    fn i16_payload(values: &[i16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    #[test]
    fn blank_i16_three_pixels_become_nan() {
        let mut values: Vec<i16> = (0..100).map(|i| i as i16 * 10 + 5).collect();
        for &i in &[3usize, 50, 99] {
            values[i] = -32768;
        }
        let fits = make_fits(16, 10, 10, &["BLANK   =               -32768"], &i16_payload(&values));
        let decoded = decode(&fits, true).expect("decode");
        assert_eq!(nan_indexes(&decoded.data.f32()), vec![3, 50, 99]);
        assert_eq!((decoded.blank_count, decoded.nan_count), (3, 3));
        // min / max from the 97 others: 5 (i = 0) and 985 (i = 98).
        assert_eq!((decoded.min, decoded.max), (5.0, 985.0));
        assert!(decoded.warnings.is_empty());
    }

    #[test]
    fn blank_is_compared_on_the_raw_value_not_the_scaled_one() {
        // Unsigned 16-bit convention: raw -32768 is 0 after BZERO = 32768.
        let values: Vec<i16> = vec![-32768, -32767, 0, 32767];
        let fits = make_fits(
            16,
            4,
            1,
            &["BZERO   =                32768", "BSCALE  =                    1", "BLANK   =               -32768"],
            &i16_payload(&values),
        );
        let decoded = decode(&fits, true).expect("decode");
        assert!(decoded.data.f32()[0].is_nan());
        assert_eq!(&decoded.data.f32()[1..], &[1.0, 32768.0, 65535.0]);

        // A BLANK equal to the *scaled* value of a pixel must not match it.
        let fits = make_fits(
            16,
            4,
            1,
            &["BZERO   =                32768", "BLANK   =                    1"],
            &i16_payload(&values),
        );
        let decoded = decode(&fits, true).expect("decode");
        assert!(nan_indexes(&decoded.data.f32()).is_empty());
    }

    #[test]
    fn blank_on_every_integer_bitpix() {
        let cases: Vec<(i32, Vec<u8>, &str)> = vec![
            (8, vec![1, 255, 3, 4], "BLANK   =                  255"),
            (32, [1i32, 2, i32::MIN, 4].iter().flat_map(|v| v.to_be_bytes()).collect(), "BLANK   =          -2147483648"),
            (64, [1i64, 2, 3, i64::MAX].iter().flat_map(|v| v.to_be_bytes()).collect(), "BLANK   =  9223372036854775807"),
        ];
        let expected = [1usize, 2, 3];
        for ((bitpix, data, blank), at) in cases.into_iter().zip(expected) {
            let fits = make_fits(bitpix, 4, 1, &[blank], &data);
            let decoded = decode(&fits, true).expect("decode");
            assert_eq!(nan_indexes(&decoded.data.f32()), vec![at], "BITPIX {bitpix}");
            assert_eq!(decoded.blank_count, 1, "BITPIX {bitpix}");
        }
    }

    #[test]
    fn blank_on_float_image_is_ignored_with_a_warning() {
        let data: Vec<u8> = [1.0f32, f32::NAN, 3.0, 4.0].iter().flat_map(|v| v.to_be_bytes()).collect();
        let fits = make_fits(-32, 4, 1, &["BLANK   =                    3"], &data);
        let decoded = decode(&fits, true).expect("decode");
        // The NaN already in the data is kept; BLANK adds none.
        assert_eq!(nan_indexes(&decoded.data.f32()), vec![1]);
        assert_eq!((decoded.blank_count, decoded.nan_count), (0, 1));
        assert_eq!(codes(&decoded), vec!["blank_on_float_image"]);
        assert_eq!(decoded.warnings[0].hdu, Some(0));
        assert_eq!((decoded.min, decoded.max), (1.0, 4.0));
    }

    #[test]
    fn non_integer_blank_is_an_error_in_strict_and_a_warning_in_compat() {
        let values: Vec<i16> = vec![1, 2, 3, 4];
        for blank in ["BLANK   = 'abc'", "BLANK   =                 -1.5"] {
            let fits = make_fits(16, 4, 1, &[blank], &i16_payload(&values));
            let error = decode(&fits, true).expect_err("strict must reject");
            assert!(matches!(&error, Error::InvalidKeyword { hdu: 0, key, .. } if key == "BLANK"), "{error}");
            assert!(error.to_string().contains("BLANK") && error.to_string().contains("HDU 0"));

            let decoded = decode(&fits, false).expect("compat decodes");
            assert!(nan_indexes(&decoded.data.f32()).is_empty());
            assert_eq!(codes(&decoded), vec!["invalid_blank"]);
        }
    }

    #[test]
    fn out_of_range_blank_is_ignored_with_a_warning() {
        let values: Vec<i16> = vec![1, 2, 3, 4];
        let fits = make_fits(16, 4, 1, &["BLANK   =                70000"], &i16_payload(&values));
        let decoded = decode(&fits, true).expect("decode");
        assert!(nan_indexes(&decoded.data.f32()).is_empty());
        assert_eq!(codes(&decoded), vec!["blank_out_of_range"]);

        let fits = make_fits(8, 4, 1, &["BLANK   =                   -1"], &[1, 2, 3, 4]);
        let decoded = decode(&fits, true).expect("decode");
        assert_eq!(codes(&decoded), vec!["blank_out_of_range"]);
    }

    #[test]
    fn all_blank_image_has_nan_bounds() {
        let values: Vec<i16> = vec![-1; 4];
        let fits = make_fits(16, 2, 2, &["BLANK   =                   -1"], &i16_payload(&values));
        let decoded = decode(&fits, true).expect("decode");
        assert!(decoded.min.is_nan() && decoded.max.is_nan());
        assert_eq!((decoded.blank_count, decoded.nan_count), (4, 4));
    }

    #[test]
    fn all_nan_float_image_has_nan_bounds() {
        let data: Vec<u8> = [f32::NAN; 4].iter().flat_map(|v| v.to_be_bytes()).collect();
        let fits = make_fits(-32, 2, 2, &[], &data);
        let decoded = decode(&fits, true).expect("decode");
        assert!(decoded.min.is_nan() && decoded.max.is_nan());
        assert_eq!(decoded.nan_count, 4);
    }

    #[test]
    fn parse_summary_and_decode_simple_i16() {
        let fits = make_fits(16, 2, 2, &[], &i16_payload(&[1, 2, 3, 4]));
        let (hdus, _) = parse_hdus(&fits, true).expect("parse");
        assert_eq!(hdus.len(), 1);
        assert_eq!((hdus[0].bitpix, hdus[0].naxis), (Some(16), Some(2)));
        assert_eq!(hdus[0].axes, vec![2, 2]);
        assert!(hdus[0].is_image);
        assert_eq!(hdus[0].to_hdu().kind, HduKind::Image);

        let image = decode(&fits, true).expect("decode");
        assert_eq!(image.header.get("BITPIX"), Some(&Value::Int(-32)));
        assert_eq!(image.header.get("FIXI_ORIG_BITPIX"), Some(&Value::Int(16)));
        assert_eq!(image.data.f32(), vec![1.0, 2.0, 3.0, 4.0]);
    }

    // ---------------------------------------------------------- spec 3

    fn read(fits: &[u8], output: OutputType) -> Image {
        let (hdus, _) = parse_hdus(fits, true).expect("parse");
        decode_image_hdu(fits, &hdus[0], true, &ReadOptions::output(output)).expect("decode")
    }

    fn be<T, const N: usize>(values: &[T], f: impl Fn(&T) -> [u8; N]) -> Vec<u8> {
        values.iter().flat_map(f).collect()
    }

    #[test]
    fn every_bitpix_in_every_output_type() {
        // (BITPIX, payload, exact physical values)
        let i32s = [i32::MAX, i32::MIN, (1 << 24) + 1, -7];
        let i64s = [i64::MAX, i64::MIN, (1 << 53) + 1, 3];
        let f32s = [f32::from_bits(1), f32::MAX, -1.5, 0.1];
        let f64s = [f64::from_bits(1), 0.1 + 1e-15, -1e300, 2.5];
        let cases: Vec<(i32, Vec<u8>, Vec<f64>)> = vec![
            (8, vec![0, 255, 7, 128], vec![0.0, 255.0, 7.0, 128.0]),
            (16, be(&[i16::MIN, i16::MAX, -1, 0], |v| v.to_be_bytes()), vec![-32768.0, 32767.0, -1.0, 0.0]),
            (32, be(&i32s, |v| v.to_be_bytes()), i32s.iter().map(|&v| v as f64).collect()),
            (64, be(&i64s, |v| v.to_be_bytes()), i64s.iter().map(|&v| v as f64).collect()),
            (-32, be(&f32s, |v| v.to_be_bytes()), f32s.iter().map(|&v| v as f64).collect()),
            (-64, be(&f64s, |v| v.to_be_bytes()), f64s.to_vec()),
        ];
        for (bitpix, data, physical) in cases {
            let fits = make_fits(bitpix, 4, 1, &[], &data);

            let f32_image = read(&fits, OutputType::F32);
            let want32: Vec<f32> = physical.iter().map(|&v| v as f32).collect();
            assert_eq!(f32_image.data.f32(), &want32[..], "BITPIX {bitpix} F32");
            assert_eq!(f32_image.header.get("BITPIX"), Some(&Value::Int(-32)));

            let f64_image = read(&fits, OutputType::F64);
            assert_eq!(f64_image.data.as_f64().unwrap(), &physical[..], "BITPIX {bitpix} F64");
            assert_eq!(f64_image.header.get("BITPIX"), Some(&Value::Int(-64)));
            assert_eq!(f64_image.header.get("FIXI_ORIG_BITPIX"), Some(&Value::Int(bitpix as i64)));

            let native = read(&fits, OutputType::Native);
            assert_eq!(native.scaling, None, "BITPIX {bitpix}");
            assert_eq!(native.header.get("BITPIX"), Some(&Value::Int(bitpix as i64)));
            let expected = match bitpix {
                8 => PixelData::U8(data.clone()),
                16 => PixelData::I16(vec![i16::MIN, i16::MAX, -1, 0]),
                32 => PixelData::I32(i32s.to_vec()),
                64 => PixelData::I64(i64s.to_vec()),
                -32 => PixelData::F32(f32s.to_vec()),
                _ => PixelData::F64(f64s.to_vec()),
            };
            assert_eq!(native.data, expected, "BITPIX {bitpix} Native");
        }
    }

    #[test]
    fn f64_keeps_what_f32_rounds() {
        let v: f64 = 0.1 + 1e-15;
        let fits = make_fits(-64, 1, 1, &[], &v.to_be_bytes());
        assert_eq!(read(&fits, OutputType::F64).data.as_f64().unwrap()[0], v);
        assert_eq!(read(&fits, OutputType::F32).data.f32()[0], v as f32);
        assert_ne!(read(&fits, OutputType::F32).data.f32()[0] as f64, v);

        // 2^24 + 1 survives f64 and Native, not f32.
        let fits = make_fits(32, 1, 1, &[], &((1i32 << 24) + 1).to_be_bytes());
        assert_eq!(read(&fits, OutputType::F64).data.as_f64().unwrap()[0], 16_777_217.0);
        assert_eq!(read(&fits, OutputType::Native).data, PixelData::I32(vec![16_777_217]));
        assert_eq!(read(&fits, OutputType::F32).data.f32()[0], 16_777_216.0);
    }

    #[test]
    fn unsigned_conventions_round_trip_exactly() {
        // BITPIX 8, BZERO -128: signed bytes.
        let fits = make_fits(8, 3, 1, &["BZERO   =                 -128"], &[0, 128, 255]);
        let image = read(&fits, OutputType::Native);
        assert_eq!(image.data, PixelData::I8(vec![-128, 0, 127]));
        assert_eq!(image.scaling, None);
        assert_eq!((image.min, image.max), (-128.0, 127.0));
        assert_eq!(read(&fits, OutputType::F64).data.as_f64().unwrap(), &[-128.0, 0.0, 127.0]);

        // BITPIX 16, BZERO 32768: u16.
        let fits = make_fits(16, 3, 1, &["BZERO   =                32768"], &be(&[i16::MIN, 0, i16::MAX], |v| v.to_be_bytes()));
        assert_eq!(read(&fits, OutputType::Native).data, PixelData::U16(vec![0, 32768, 65535]));

        // BITPIX 32, BZERO 2^31: u32.
        let fits = make_fits(32, 3, 1, &["BZERO   =           2147483648"], &be(&[i32::MIN, 0, i32::MAX], |v| v.to_be_bytes()));
        assert_eq!(read(&fits, OutputType::Native).data, PixelData::U32(vec![0, 1 << 31, u32::MAX]));

        // BITPIX 64, BZERO 2^63: u64, exact where f64 is not.
        let raw = [i64::MIN, 0, i64::MAX, i64::MAX - 1];
        let fits = make_fits(64, 4, 1, &["BZERO   =  9223372036854775808"], &be(&raw, |v| v.to_be_bytes()));
        let image = read(&fits, OutputType::Native);
        assert_eq!(image.data, PixelData::U64(vec![0, 1 << 63, u64::MAX, u64::MAX - 1]));
        assert_eq!(image.scaling, None);

        // 2^63 - 1 parses to the same f64 as 2^63 but is not the convention.
        let fits = make_fits(64, 4, 1, &["BZERO   =  9223372036854775807"], &be(&raw, |v| v.to_be_bytes()));
        let image = read(&fits, OutputType::Native);
        assert_eq!(image.data, PixelData::I64(raw.to_vec()));
        assert!(image.scaling.is_some());

        // BSCALE != 1: not the convention either.
        let fits = make_fits(16, 1, 1, &["BZERO   =                32768", "BSCALE  =                    2"], &[0, 1]);
        let image = read(&fits, OutputType::Native);
        assert_eq!(image.data, PixelData::I16(vec![1]));
        assert_eq!(image.scaling.unwrap().bscale, 2.0);
    }

    #[test]
    fn native_leaves_blank_in_place_and_reports_it() {
        let values: Vec<i16> = vec![5, -32768, 7];
        let fits = make_fits(16, 3, 1, &["BZERO   =                32768", "BLANK   =               -32768"], &i16_payload(&values));
        let image = read(&fits, OutputType::Native);
        assert_eq!(image.data, PixelData::U16(vec![32773, 0, 32775]));
        assert_eq!(image.blank_count, 1);
        assert_eq!(image.nan_count, 0);
        // BLANK as a value of the returned type: raw -32768 is u16 0.
        assert_eq!(image.scaling, Some(Scaling { bzero: 0.0, bscale: 1.0, blank: Some(0) }));
        assert_eq!((image.min, image.max), (32773.0, 32775.0));

        let fits = make_fits(16, 3, 1, &["BZERO   =                   10", "BLANK   =                    7"], &i16_payload(&values));
        let image = read(&fits, OutputType::Native);
        assert_eq!(image.data, PixelData::I16(values.clone()));
        assert_eq!(image.scaling, Some(Scaling { bzero: 10.0, bscale: 1.0, blank: Some(7) }));

        // F64: BLANK -> NaN, and BZERO / BSCALE / BLANK leave the header.
        let image = read(&fits, OutputType::F64);
        let data = image.data.as_f64().unwrap();
        assert_eq!((data[0], data[1]), (15.0, -32758.0));
        assert!(data[2].is_nan());
        for key in ["BZERO", "BSCALE", "BLANK"] {
            assert!(image.header.get(key).is_none(), "{key}");
        }
        // F32 keeps the header JS9 has always received.
        assert_eq!(read(&fits, OutputType::F32).header.get("BZERO"), Some(&Value::Int(10)));
    }
}
