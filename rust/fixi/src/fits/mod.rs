//! FITS parsing (headers, HDU layout) and image decoding.

pub(crate) mod heap;
pub(crate) mod tiled;

use std::collections::BTreeMap;

use crate::error::{Error, Warning};
use crate::hdu::{Hdu, HduKind};
use crate::header::{Header, Value};
use crate::image::{Image, PixelStats};
use crate::document::Format;
use crate::{FITS_BLOCK_SIZE, FITS_CARD_SIZE, VALID_BITPIX};

/// An HDU as parsed from the file, before any data is decoded.
#[derive(Debug, Clone)]
pub(crate) struct ParsedHdu {
    pub(crate) index: usize,
    pub(crate) header: BTreeMap<String, Value>,
    pub(crate) cards: Vec<String>,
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
    pub(crate) fn to_hdu(&self) -> Hdu {
        if let Some(info) = &self.tiled {
            return Hdu {
                index: self.index,
                kind: HduKind::CompressedImage,
                header: Header::new(self.header.clone(), self.cards.clone()),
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
            header: Header::new(self.header.clone(), self.cards.clone()),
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

/// Header values from cards. `HISTORY` and `COMMENT` cards are kept under
/// numbered keys (`HISTORY__0`, ...).
#[derive(Default)]
pub(crate) struct HeaderBuilder {
    pub(crate) values: BTreeMap<String, Value>,
    history: usize,
    comment: usize,
}

impl HeaderBuilder {
    /// Adds one card. Keyword, indicator and value areas are decoded
    /// separately: a lossy decode can widen invalid bytes, so offsets into a
    /// decoded card are not card columns.
    pub(crate) fn push(&mut self, card: &[u8]) {
        let area = |from: usize, to: usize| String::from_utf8_lossy(card.get(from..to.min(card.len())).unwrap_or(&[])).into_owned();
        let keyword = area(0, 8).trim().to_string();
        if keyword.is_empty() || keyword == "END" {
            return;
        }
        if card.get(8) == Some(&b'=') && card.get(9) == Some(&b' ') {
            if let Some(value) = parse_card_value(&area(10, card.len())) {
                self.values.insert(keyword, value);
            }
        } else if keyword == "HISTORY" {
            self.values.insert(
                format!("HISTORY__{}", self.history),
                Value::String(area(8, card.len()).trim().to_string()),
            );
            self.history += 1;
        } else if keyword == "COMMENT" {
            self.values.insert(
                format!("COMMENT__{}", self.comment),
                Value::String(area(8, card.len()).trim().to_string()),
            );
            self.comment += 1;
        }
    }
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

pub(crate) fn parse_hdus(bytes: &[u8], strict: bool) -> Result<Vec<ParsedHdu>, Error> {
    let mut hdus: Vec<ParsedHdu> = Vec::new();
    let mut offset = 0usize;
    let mut index = 0usize;

    while offset < bytes.len() {
        let header_start = offset;
        let mut builder = HeaderBuilder::default();
        let mut cards: Vec<String> = Vec::new();

        loop {
            if offset + FITS_CARD_SIZE > bytes.len() {
                return Err(Error::Truncated {
                    hdu: index,
                    needed: offset + FITS_CARD_SIZE - header_start,
                    available: bytes.len() - header_start,
                });
            }

            let card_bytes = &bytes[offset..offset + FITS_CARD_SIZE];
            offset += FITS_CARD_SIZE;
            cards.push(String::from_utf8_lossy(card_bytes).into_owned());
            if card_bytes.starts_with(b"END     ") {
                break;
            }
            builder.push(card_bytes);
        }
        let header = builder.values;
        let header_len = offset - header_start;
        let header_pad = padding_len(header_len);

        if offset + header_pad > bytes.len() {
            return Err(Error::Truncated {
                hdu: index,
                needed: header_len + header_pad,
                available: bytes.len() - header_start,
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
        let available = bytes.len() - data_offset;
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

        if next_offset > bytes.len() {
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

    Ok(hdus)
}

pub(crate) fn decode_image_hdu(bytes: &[u8], hdu: &ParsedHdu, strict: bool) -> Result<Image, Error> {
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

    let mut shape = hdu.axes.clone();
    if shape.len() < 2 {
        shape.push(1);
    }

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

    let raw = &bytes[hdu.data_offset..hdu.data_offset + payload_len];

    let bzero = get_f64(&hdu.header, "BZERO").unwrap_or(0.0);
    let bscale = get_f64(&hdu.header, "BSCALE").unwrap_or(1.0);

    let mut warnings: Vec<Warning> = Vec::new();
    let blank = resolve_blank(hdu.index, &hdu.header, bitpix, strict, &mut warnings)?;

    let mut decoder = PixelDecoder::new(pixel_count, bzero, bscale);
    // One loop per BITPIX: the BLANK test needs the raw stored integer,
    // before BZERO / BSCALE, and must not go through a float conversion.
    match bitpix {
        8 => decoder.integers(raw, blank, |b: [u8; 1]| b[0] as i64),
        16 => decoder.integers(raw, blank, |b: [u8; 2]| i16::from_be_bytes(b) as i64),
        32 => decoder.integers(raw, blank, |b: [u8; 4]| i32::from_be_bytes(b) as i64),
        64 => decoder.integers(raw, blank, i64::from_be_bytes),
        -32 => decoder.floats(raw, |b: [u8; 4]| f32::from_be_bytes(b) as f64),
        _ => decoder.floats(raw, f64::from_be_bytes),
    }
    let (min, max) = decoder.stats.bounds(pixel_count);

    let mut header = Header::new(hdu.header.clone(), hdu.cards.clone());
    header.insert("FIXI_ORIG_BITPIX", Value::Int(bitpix as i64));
    header.insert("BITPIX", Value::Int(-32));

    Ok(Image {
        index: hdu.index,
        extname: hdu.extname.clone(),
        format: Format::Fits,
        naxis: naxis as usize,
        shape,
        data: decoder.image,
        min,
        max,
        blank_count: decoder.blank_count,
        nan_count: decoder.stats.nan_count,
        header,
        properties: BTreeMap::new(),
        warnings,
        compression: None,
        compressed_header: None,
    })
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

/// Accumulates decoded pixels and their statistics. NaN pixels, whether
/// from `BLANK` or already present in float data, are counted and kept out
/// of the min / max.
struct PixelDecoder {
    image: Vec<f32>,
    stats: PixelStats,
    blank_count: usize,
    bzero: f64,
    bscale: f64,
}

impl PixelDecoder {
    fn new(pixel_count: usize, bzero: f64, bscale: f64) -> Self {
        Self {
            image: Vec::with_capacity(pixel_count),
            stats: PixelStats::new(),
            blank_count: 0,
            bzero,
            bscale,
        }
    }

    fn integers<const N: usize>(&mut self, raw: &[u8], blank: Option<i64>, read: impl Fn([u8; N]) -> i64) {
        for chunk in raw.chunks_exact(N) {
            let mut word = [0u8; N];
            word.copy_from_slice(chunk);
            let value = read(word);
            if blank == Some(value) {
                self.blank_count += 1;
                self.stats.nan_count += 1;
                self.image.push(f32::NAN);
            } else {
                let stored = self.stats.record(self.bzero + self.bscale * value as f64);
                self.image.push(stored);
            }
        }
    }

    fn floats<const N: usize>(&mut self, raw: &[u8], read: impl Fn([u8; N]) -> f64) {
        for chunk in raw.chunks_exact(N) {
            let mut word = [0u8; N];
            word.copy_from_slice(chunk);
            let stored = self.stats.record(self.bzero + self.bscale * read(word));
            self.image.push(stored);
        }
    }
}

fn parse_card_value(raw: &str) -> Option<Value> {
    let trimmed = raw.trim_start();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.starts_with('\'') {
        return Some(Value::String(parse_quoted_string(trimmed)));
    }

    let value_raw = split_value_and_comment(trimmed).trim();
    if value_raw.is_empty() {
        return None;
    }

    if value_raw == "T" {
        return Some(Value::Bool(true));
    }

    if value_raw == "F" {
        return Some(Value::Bool(false));
    }

    if let Ok(v) = value_raw.parse::<i64>() {
        return Some(Value::Int(v));
    }

    let normalized = value_raw.replace(['D', 'd'], "E");
    if let Ok(v) = normalized.parse::<f64>() {
        return Some(Value::Float(v));
    }

    Some(Value::String(value_raw.to_string()))
}

fn parse_quoted_string(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().skip(1).peekable();

    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                out.push('\'');
                chars.next();
                continue;
            }
            break;
        }
        out.push(c);
    }

    out.trim_end().to_string()
}

fn split_value_and_comment(raw: &str) -> &str {
    match raw.find('/') {
        Some(pos) => &raw[..pos],
        None => raw,
    }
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
        let hdus = parse_hdus(fits, strict)?;
        decode_image_hdu(fits, &hdus[0], strict)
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
        assert_eq!(nan_indexes(&decoded.data), vec![3, 50, 99]);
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
        assert!(decoded.data[0].is_nan());
        assert_eq!(&decoded.data[1..], &[1.0, 32768.0, 65535.0]);

        // A BLANK equal to the *scaled* value of a pixel must not match it.
        let fits = make_fits(
            16,
            4,
            1,
            &["BZERO   =                32768", "BLANK   =                    1"],
            &i16_payload(&values),
        );
        let decoded = decode(&fits, true).expect("decode");
        assert!(nan_indexes(&decoded.data).is_empty());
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
            assert_eq!(nan_indexes(&decoded.data), vec![at], "BITPIX {bitpix}");
            assert_eq!(decoded.blank_count, 1, "BITPIX {bitpix}");
        }
    }

    #[test]
    fn blank_on_float_image_is_ignored_with_a_warning() {
        let data: Vec<u8> = [1.0f32, f32::NAN, 3.0, 4.0].iter().flat_map(|v| v.to_be_bytes()).collect();
        let fits = make_fits(-32, 4, 1, &["BLANK   =                    3"], &data);
        let decoded = decode(&fits, true).expect("decode");
        // The NaN already in the data is kept; BLANK adds none.
        assert_eq!(nan_indexes(&decoded.data), vec![1]);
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
            assert!(nan_indexes(&decoded.data).is_empty());
            assert_eq!(codes(&decoded), vec!["invalid_blank"]);
        }
    }

    #[test]
    fn out_of_range_blank_is_ignored_with_a_warning() {
        let values: Vec<i16> = vec![1, 2, 3, 4];
        let fits = make_fits(16, 4, 1, &["BLANK   =                70000"], &i16_payload(&values));
        let decoded = decode(&fits, true).expect("decode");
        assert!(nan_indexes(&decoded.data).is_empty());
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
        let hdus = parse_hdus(&fits, true).expect("parse");
        assert_eq!(hdus.len(), 1);
        assert_eq!((hdus[0].bitpix, hdus[0].naxis), (Some(16), Some(2)));
        assert_eq!(hdus[0].axes, vec![2, 2]);
        assert!(hdus[0].is_image);
        assert_eq!(hdus[0].to_hdu().kind, HduKind::Image);

        let image = decode(&fits, true).expect("decode");
        assert_eq!(image.header.get("BITPIX"), Some(&Value::Int(-32)));
        assert_eq!(image.header.get("FIXI_ORIG_BITPIX"), Some(&Value::Int(16)));
        assert_eq!(image.data, vec![1.0, 2.0, 3.0, 4.0]);
    }
}
