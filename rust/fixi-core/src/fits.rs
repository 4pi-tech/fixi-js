use std::collections::BTreeMap;

use crate::{
    json_f64, warnings_to_json, DecodedImage, HeaderValue, ParsedHdu, Warning, API_VERSION,
    FITS_BLOCK_SIZE, FITS_CARD_SIZE, VALID_BITPIX,
};

pub(crate) fn parse_hdus(bytes: &[u8], strict: bool) -> Result<Vec<ParsedHdu>, String> {
    let mut hdus: Vec<ParsedHdu> = Vec::new();
    let mut offset = 0usize;
    let mut index = 0usize;

    while offset < bytes.len() {
        let header_start = offset;
        let mut header: BTreeMap<String, HeaderValue> = BTreeMap::new();
        let mut cards: Vec<String> = Vec::new();
        let mut history_count = 0usize;
        let mut comment_count = 0usize;

        loop {
            if offset + FITS_CARD_SIZE > bytes.len() {
                return Err(format!(
                    "unexpected EOF while parsing header at HDU {}",
                    index
                ));
            }

            let card_bytes = &bytes[offset..offset + FITS_CARD_SIZE];
            offset += FITS_CARD_SIZE;

            let card = String::from_utf8_lossy(card_bytes).into_owned();
            cards.push(card.clone());

            let keyword = card[0..8].trim().to_string();
            if keyword.is_empty() {
                continue;
            }

            if keyword == "END" {
                break;
            }

            if card.as_bytes().get(8) == Some(&b'=') && card.as_bytes().get(9) == Some(&b' ') {
                if let Some(value) = parse_card_value(&card[10..]) {
                    header.insert(keyword, value);
                }
            } else if keyword == "HISTORY" {
                header.insert(
                    format!("HISTORY__{}", history_count),
                    HeaderValue::String(card[8..].trim().to_string()),
                );
                history_count += 1;
            } else if keyword == "COMMENT" {
                header.insert(
                    format!("COMMENT__{}", comment_count),
                    HeaderValue::String(card[8..].trim().to_string()),
                );
                comment_count += 1;
            }
        }
        let header_len = offset - header_start;
        let header_pad = padding_len(header_len);

        if offset + header_pad > bytes.len() {
            return Err(format!("truncated header padding in HDU {}", index));
        }
        offset += header_pad;

        let bitpix = get_i32(&header, "BITPIX");
        let naxis = get_i32(&header, "NAXIS");
        let axes = collect_axes(&header, naxis);

        let pcount = get_i64(&header, "PCOUNT").unwrap_or(0);
        let gcount = get_i64(&header, "GCOUNT").unwrap_or(1);

        if pcount < 0 {
            return Err(format!("invalid negative PCOUNT in HDU {}", index));
        }
        if gcount < 1 {
            return Err(format!("invalid GCOUNT in HDU {}", index));
        }

        let bytes_per_pixel = bitpix
            .map(|v| (v.unsigned_abs() as usize) / 8)
            .unwrap_or(0);

        let pixel_count = axes_product(&axes)?;

        let mut data_length = if naxis.unwrap_or(0) > 0 && bytes_per_pixel > 0 {
            pixel_count
                .checked_mul(bytes_per_pixel)
                .ok_or_else(|| format!("data length overflow in HDU {}", index))?
        } else {
            0usize
        };

        data_length = data_length
            .checked_add(pcount as usize)
            .ok_or_else(|| format!("data length overflow (PCOUNT) in HDU {}", index))?;

        data_length = data_length
            .checked_mul(gcount as usize)
            .ok_or_else(|| format!("data length overflow (GCOUNT) in HDU {}", index))?;

        let data_offset = offset;
        if data_offset + data_length > bytes.len() {
            return Err(format!(
                "truncated FITS data payload in HDU {} (need {}, have {})",
                index,
                data_length,
                bytes.len().saturating_sub(data_offset)
            ));
        }

        let data_pad = padding_len(data_length);
        let next_offset = data_offset
            .checked_add(data_length)
            .and_then(|v| v.checked_add(data_pad))
            .ok_or_else(|| format!("offset overflow in HDU {}", index))?;

        if next_offset > bytes.len() {
            return Err(format!("truncated data padding in HDU {}", index));
        }

        validate_hdu(index, &header, bitpix, naxis, &axes, strict)?;

        let xtension = get_string(&header, "XTENSION").map(|v| v.to_ascii_uppercase());
        let is_image = is_image_hdu(index, xtension.as_deref(), bitpix, naxis);

        let extname = get_string(&header, "EXTNAME");

        let parsed = ParsedHdu {
            index,
            header,
            cards,
            data_offset,
            data_length,
            extname,
            bitpix,
            naxis,
            axes,
            is_image,
        };

        hdus.push(parsed);
        offset = next_offset;
        index += 1;
    }

    if hdus.is_empty() {
        return Err("no HDUs were found in FITS payload".to_string());
    }

    Ok(hdus)
}

pub(crate) fn decode_image_hdu(
    bytes: &[u8],
    hdu: &ParsedHdu,
    strict: bool,
) -> Result<DecodedImage, String> {
    let bitpix = hdu
        .bitpix
        .ok_or_else(|| format!("missing BITPIX in image HDU {}", hdu.index))?;

    if !VALID_BITPIX.contains(&bitpix) {
        return Err(format!("unsupported BITPIX {} in HDU {}", bitpix, hdu.index));
    }

    let naxis = hdu
        .naxis
        .ok_or_else(|| format!("missing NAXIS in image HDU {}", hdu.index))?;

    if naxis < 1 {
        return Err(format!(
            "image HDU {} has invalid NAXIS value {}",
            hdu.index, naxis
        ));
    }

    let mut axes = hdu.axes.clone();
    if axes.len() < 2 {
        axes.push(1);
    }

    let bytes_per_pixel = (bitpix.unsigned_abs() as usize) / 8;
    let pixel_count = axes_product(&hdu.axes)?;
    let payload_len = pixel_count
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| format!("pixel payload overflow in HDU {}", hdu.index))?;

    if payload_len > hdu.data_length {
        return Err(format!(
            "image payload exceeds HDU data section in HDU {}",
            hdu.index
        ));
    }

    let raw = &bytes[hdu.data_offset..hdu.data_offset + payload_len];

    let bzero = get_f64(&hdu.header, "BZERO").unwrap_or(0.0);
    let bscale = get_f64(&hdu.header, "BSCALE").unwrap_or(1.0);

    let mut warnings: Vec<Warning> = Vec::new();
    let blank = resolve_blank(hdu, bitpix, strict, &mut warnings)?;

    let mut decoder = PixelDecoder::new(pixel_count, bzero, bscale);
    // One loop per BITPIX: the BLANK test needs the raw stored integer,
    // before BZERO / BSCALE, and must not go through a float conversion.
    match bitpix {
        8 => decoder.integers(raw, blank, |b: [u8; 1]| b[0] as i64),
        16 => decoder.integers(raw, blank, |b: [u8; 2]| i16::from_be_bytes(b) as i64),
        32 => decoder.integers(raw, blank, |b: [u8; 4]| i32::from_be_bytes(b) as i64),
        64 => decoder.integers(raw, blank, i64::from_be_bytes),
        -32 => decoder.floats(raw, |b: [u8; 4]| f32::from_be_bytes(b) as f64),
        -64 => decoder.floats(raw, f64::from_be_bytes),
        _ => return Err(format!("unsupported BITPIX {} in HDU {}", bitpix, hdu.index)),
    }
    let PixelDecoder {
        image,
        mut dmin,
        mut dmax,
        blank_count,
        nan_count,
        ..
    } = decoder;

    if pixel_count == 0 {
        dmin = 0.0;
        dmax = 0.0;
    } else if dmin > dmax {
        // No finite pixel at all.
        dmin = f64::NAN;
        dmax = f64::NAN;
    }

    let mut header = hdu.header.clone();
    header.insert("FIXI_ORIG_BITPIX".to_string(), HeaderValue::Int(bitpix as i64));
    header.insert("BITPIX".to_string(), HeaderValue::Int(-32));

    let mut meta_json = String::from("{");
    meta_json.push_str(&format!("\"index\":{},", hdu.index));
    meta_json.push_str(&format!(
        "\"extname\":{},",
        match &hdu.extname {
            Some(name) => format!("\"{}\"", escape_json(name)),
            None => "null".to_string(),
        }
    ));
    meta_json.push_str("\"bitpix\":-32,");
    meta_json.push_str(&format!("\"naxis\":{},", naxis));
    meta_json.push_str("\"axes\":[");
    for (i, axis) in axes.iter().enumerate() {
        if i > 0 {
            meta_json.push(',');
        }
        meta_json.push_str(&axis.to_string());
    }
    meta_json.push_str("],");
    meta_json.push_str(&format!(
        "\"dmin\":{},\"dmax\":{},",
        json_f64(dmin),
        json_f64(dmax)
    ));
    meta_json.push_str(&format!(
        "\"blankCount\":{},\"nanCount\":{},",
        blank_count, nan_count
    ));
    meta_json.push_str("\"warnings\":");
    meta_json.push_str(&warnings_to_json(&warnings));
    meta_json.push_str(",\"header\":");
    meta_json.push_str(&header_to_json(&header));
    meta_json.push_str(",\"cards\":[");
    for (i, card) in hdu.cards.iter().enumerate() {
        if i > 0 {
            meta_json.push(',');
        }
        meta_json.push('"');
        meta_json.push_str(&escape_json(card));
        meta_json.push('"');
    }
    meta_json.push_str("]}");

    Ok(DecodedImage { meta_json, image })
}

/// The `BLANK` value to apply to this HDU, if any (FITS 4.0 §4.4.2.5).
///
/// Only integer images have undefined pixels; the value is compared with the
/// raw stored integer. Anything unusable is reported, not applied.
fn resolve_blank(
    hdu: &ParsedHdu,
    bitpix: i32,
    strict: bool,
    warnings: &mut Vec<Warning>,
) -> Result<Option<i64>, String> {
    let value = match hdu.header.get("BLANK") {
        Some(value) => value,
        None => return Ok(None),
    };

    if bitpix < 0 {
        warnings.push(Warning::new(
            "blank_on_float_image",
            format!(
                "HDU {}: BLANK ignored, it only applies to integer images (BITPIX = {})",
                hdu.index, bitpix
            ),
        ));
        return Ok(None);
    }

    let blank = match value {
        HeaderValue::Int(v) => *v,
        other => {
            let shown = header_value_to_json(other);
            if strict {
                return Err(format!(
                    "invalid keyword BLANK in HDU {}: expected an integer, got {}",
                    hdu.index, shown
                ));
            }
            warnings.push(Warning::new(
                "invalid_blank",
                format!(
                    "HDU {}: BLANK ignored, expected an integer, got {}",
                    hdu.index, shown
                ),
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
            format!(
                "HDU {}: BLANK = {} ignored, outside the range of BITPIX = {}",
                hdu.index, blank, bitpix
            ),
        ));
        return Ok(None);
    }

    Ok(Some(blank))
}

/// Accumulates decoded pixels and their statistics. NaN pixels, whether
/// from `BLANK` or already present in float data, are counted and kept out
/// of `dmin` / `dmax`.
struct PixelDecoder {
    image: Vec<f32>,
    dmin: f64,
    dmax: f64,
    blank_count: usize,
    nan_count: usize,
    bzero: f64,
    bscale: f64,
}

impl PixelDecoder {
    fn new(pixel_count: usize, bzero: f64, bscale: f64) -> Self {
        Self {
            image: Vec::with_capacity(pixel_count),
            dmin: f64::INFINITY,
            dmax: f64::NEG_INFINITY,
            blank_count: 0,
            nan_count: 0,
            bzero,
            bscale,
        }
    }

    #[inline]
    fn push_scaled(&mut self, value: f64) {
        let scaled = self.bzero + self.bscale * value;
        let stored = scaled as f32;
        if stored.is_nan() {
            self.nan_count += 1;
        } else if scaled.is_finite() {
            if scaled < self.dmin {
                self.dmin = scaled;
            }
            if scaled > self.dmax {
                self.dmax = scaled;
            }
        }
        self.image.push(stored);
    }

    fn integers<const N: usize>(&mut self, raw: &[u8], blank: Option<i64>, read: impl Fn([u8; N]) -> i64) {
        for chunk in raw.chunks_exact(N) {
            let mut word = [0u8; N];
            word.copy_from_slice(chunk);
            let value = read(word);
            if blank == Some(value) {
                self.blank_count += 1;
                self.nan_count += 1;
                self.image.push(f32::NAN);
            } else {
                self.push_scaled(value as f64);
            }
        }
    }

    fn floats<const N: usize>(&mut self, raw: &[u8], read: impl Fn([u8; N]) -> f64) {
        for chunk in raw.chunks_exact(N) {
            let mut word = [0u8; N];
            word.copy_from_slice(chunk);
            self.push_scaled(read(word));
        }
    }
}

fn parse_card_value(raw: &str) -> Option<HeaderValue> {
    let trimmed = raw.trim_start();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.starts_with('\'') {
        return Some(HeaderValue::String(parse_quoted_string(trimmed)));
    }

    let value_raw = split_value_and_comment(trimmed).trim();
    if value_raw.is_empty() {
        return None;
    }

    if value_raw == "T" {
        return Some(HeaderValue::Bool(true));
    }

    if value_raw == "F" {
        return Some(HeaderValue::Bool(false));
    }

    if let Ok(v) = value_raw.parse::<i64>() {
        return Some(HeaderValue::Int(v));
    }

    let normalized = value_raw.replace('D', "E").replace('d', "E");
    if let Ok(v) = normalized.parse::<f64>() {
        return Some(HeaderValue::Float(v));
    }

    Some(HeaderValue::String(value_raw.to_string()))
}

fn parse_quoted_string(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut i = 1usize;
    let mut out = String::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                out.push('\'');
                i += 2;
                continue;
            }
            break;
        }

        out.push(b as char);
        i += 1;
    }

    out.trim_end().to_string()
}

fn split_value_and_comment(raw: &str) -> &str {
    if let Some(pos) = raw.find('/') {
        &raw[..pos]
    } else {
        raw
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
    header: &BTreeMap<String, HeaderValue>,
    bitpix: Option<i32>,
    naxis: Option<i32>,
    axes: &[usize],
    strict: bool,
) -> Result<(), String> {
    if !strict {
        return Ok(());
    }

    if index == 0 {
        let simple = header
            .get("SIMPLE")
            .and_then(|value| match value {
                HeaderValue::Bool(flag) => Some(*flag),
                _ => None,
            })
            .unwrap_or(false);

        if !simple {
            return Err("FITS strict mode: primary HDU missing SIMPLE = T".to_string());
        }
    } else if get_string(header, "XTENSION").is_none() {
        return Err(format!(
            "FITS strict mode: extension HDU {} missing XTENSION",
            index
        ));
    }

    let bitpix = bitpix.ok_or_else(|| "FITS strict mode: missing BITPIX".to_string())?;
    if !VALID_BITPIX.contains(&bitpix) {
        return Err(format!("FITS strict mode: invalid BITPIX {}", bitpix));
    }

    let naxis = naxis.ok_or_else(|| "FITS strict mode: missing NAXIS".to_string())?;
    if naxis < 0 {
        return Err(format!("FITS strict mode: invalid NAXIS {}", naxis));
    }

    for axis_index in 1..=naxis as usize {
        let key = format!("NAXIS{}", axis_index);
        let axis =
            get_i64(header, &key).ok_or_else(|| format!("FITS strict mode: missing {}", key))?;

        if axis < 0 {
            return Err(format!("FITS strict mode: invalid {} value {}", key, axis));
        }
    }

    if naxis > 0 && axes.is_empty() {
        return Err("FITS strict mode: missing axis dimensions".to_string());
    }

    Ok(())
}

fn collect_axes(header: &BTreeMap<String, HeaderValue>, naxis: Option<i32>) -> Vec<usize> {
    let mut axes = Vec::new();
    let n = naxis.unwrap_or(0).max(0) as usize;

    for i in 1..=n {
        let key = format!("NAXIS{}", i);
        let axis = get_i64(header, &key).unwrap_or(0);
        axes.push(axis.max(0) as usize);
    }

    axes
}

fn axes_product(axes: &[usize]) -> Result<usize, String> {
    axes.iter().try_fold(1usize, |acc, axis| {
        acc.checked_mul(*axis)
            .ok_or_else(|| "axis product overflow".to_string())
    })
}

fn padding_len(length: usize) -> usize {
    (FITS_BLOCK_SIZE - (length % FITS_BLOCK_SIZE)) % FITS_BLOCK_SIZE
}

fn get_i64(header: &BTreeMap<String, HeaderValue>, key: &str) -> Option<i64> {
    header.get(key).and_then(|value| match value {
        HeaderValue::Int(v) => Some(*v),
        HeaderValue::Float(v) => Some(*v as i64),
        HeaderValue::String(v) => v.trim().parse::<i64>().ok(),
        HeaderValue::Bool(v) => Some(if *v { 1 } else { 0 }),
    })
}

fn get_i32(header: &BTreeMap<String, HeaderValue>, key: &str) -> Option<i32> {
    get_i64(header, key).and_then(|value| i32::try_from(value).ok())
}

fn get_f64(header: &BTreeMap<String, HeaderValue>, key: &str) -> Option<f64> {
    header.get(key).and_then(|value| match value {
        HeaderValue::Int(v) => Some(*v as f64),
        HeaderValue::Float(v) => Some(*v),
        HeaderValue::String(v) => {
            let normalized = v.trim().replace('D', "E").replace('d', "E");
            normalized.parse::<f64>().ok()
        }
        HeaderValue::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
    })
}

fn get_string(header: &BTreeMap<String, HeaderValue>, key: &str) -> Option<String> {
    header.get(key).map(|value| match value {
        HeaderValue::String(v) => v.trim().to_string(),
        HeaderValue::Int(v) => v.to_string(),
        HeaderValue::Float(v) => v.to_string(),
        HeaderValue::Bool(v) => {
            if *v {
                "T".to_string()
            } else {
                "F".to_string()
            }
        }
    })
}

fn header_value_to_json(value: &HeaderValue) -> String {
    match value {
        HeaderValue::Bool(flag) => {
            if *flag {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        HeaderValue::Int(v) => v.to_string(),
        HeaderValue::Float(v) => {
            if v.is_finite() {
                v.to_string()
            } else {
                "null".to_string()
            }
        }
        HeaderValue::String(v) => format!("\"{}\"", escape_json(v)),
    }
}

fn header_to_json(header: &BTreeMap<String, HeaderValue>) -> String {
    let mut out = String::from("{");
    let mut first = true;

    for (key, value) in header {
        if !first {
            out.push(',');
        }
        first = false;

        out.push('"');
        out.push_str(&escape_json(key));
        out.push_str("\":");
        out.push_str(&header_value_to_json(value));
    }

    out.push('}');
    out
}

pub(crate) fn summary_to_json(hdus: &[ParsedHdu]) -> String {
    let mut out = String::from("{\"api_version\":\"");
    out.push_str(&escape_json(API_VERSION));
    out.push_str("\",\"hdus\":[");

    for (idx, hdu) in hdus.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }

        let kind = if hdu.is_image {
            "image".to_string()
        } else {
            get_string(&hdu.header, "XTENSION")
                .unwrap_or_else(|| "other".to_string())
                .to_ascii_lowercase()
        };

        out.push_str("{");
        out.push_str(&format!("\"index\":{},", hdu.index));
        out.push_str(&format!("\"kind\":\"{}\",", escape_json(&kind)));

        match hdu.bitpix {
            Some(v) => out.push_str(&format!("\"bitpix\":{},", v)),
            None => out.push_str("\"bitpix\":null,"),
        }

        match hdu.naxis {
            Some(v) => out.push_str(&format!("\"naxis\":{},", v)),
            None => out.push_str("\"naxis\":null,"),
        }

        out.push_str("\"axes\":[");
        for (i, axis) in hdu.axes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&axis.to_string());
        }
        out.push_str("],");

        match &hdu.extname {
            Some(name) => out.push_str(&format!("\"extname\":\"{}\",", escape_json(name))),
            None => out.push_str("\"extname\":null,"),
        }

        out.push_str(&format!("\"dataOffset\":{},", hdu.data_offset));
        out.push_str(&format!("\"dataLength\":{},", hdu.data_length));
        out.push_str(&format!("\"cardCount\":{}", hdu.cards.len()));
        out.push('}');
    }

    out.push_str("]}");
    out
}

fn escape_json(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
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

    fn decode(fits: &[u8], strict: bool) -> Result<DecodedImage, String> {
        let hdus = parse_hdus(fits, strict)?;
        decode_image_hdu(fits, &hdus[0], strict)
    }

    fn meta(decoded: &DecodedImage) -> String {
        decoded.meta_json.clone()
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
        assert_eq!(nan_indexes(&decoded.image), vec![3, 50, 99]);
        let m = meta(&decoded);
        assert!(m.contains("\"blankCount\":3"), "{m}");
        assert!(m.contains("\"nanCount\":3"), "{m}");
        // dmin / dmax from the 97 others: 5 (i = 0) and 985 (i = 98).
        assert!(m.contains("\"dmin\":5,\"dmax\":985,"), "{m}");
        assert!(m.contains("\"warnings\":[]"), "{m}");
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
        assert!(decoded.image[0].is_nan());
        assert_eq!(&decoded.image[1..], &[1.0, 32768.0, 65535.0]);

        // A BLANK equal to the *scaled* value of a pixel must not match it.
        let fits = make_fits(
            16,
            4,
            1,
            &["BZERO   =                32768", "BLANK   =                    1"],
            &i16_payload(&values),
        );
        let decoded = decode(&fits, true).expect("decode");
        assert!(nan_indexes(&decoded.image).is_empty());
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
            assert_eq!(nan_indexes(&decoded.image), vec![at], "BITPIX {bitpix}");
            assert!(meta(&decoded).contains("\"blankCount\":1"), "BITPIX {bitpix}");
        }
    }

    #[test]
    fn blank_on_float_image_is_ignored_with_a_warning() {
        let data: Vec<u8> = [1.0f32, f32::NAN, 3.0, 4.0].iter().flat_map(|v| v.to_be_bytes()).collect();
        let fits = make_fits(-32, 4, 1, &["BLANK   =                    3"], &data);
        let decoded = decode(&fits, true).expect("decode");
        // The NaN already in the data is kept; BLANK adds none.
        assert_eq!(nan_indexes(&decoded.image), vec![1]);
        let m = meta(&decoded);
        assert!(m.contains("\"blankCount\":0,\"nanCount\":1"), "{m}");
        assert!(m.contains("\"code\":\"blank_on_float_image\""), "{m}");
        assert!(m.contains("\"dmin\":1,\"dmax\":4,"), "{m}");
    }

    #[test]
    fn non_integer_blank_is_an_error_in_strict_and_a_warning_in_compat() {
        let values: Vec<i16> = vec![1, 2, 3, 4];
        for blank in ["BLANK   = 'abc'", "BLANK   =                 -1.5"] {
            let fits = make_fits(16, 4, 1, &[blank], &i16_payload(&values));
            let error = decode(&fits, true).expect_err("strict must reject");
            assert!(error.contains("BLANK") && error.contains("HDU 0"), "{error}");

            let decoded = decode(&fits, false).expect("compat decodes");
            assert!(nan_indexes(&decoded.image).is_empty());
            assert!(meta(&decoded).contains("\"code\":\"invalid_blank\""));
        }
    }

    #[test]
    fn out_of_range_blank_is_ignored_with_a_warning() {
        let values: Vec<i16> = vec![1, 2, 3, 4];
        let fits = make_fits(16, 4, 1, &["BLANK   =                70000"], &i16_payload(&values));
        let decoded = decode(&fits, true).expect("decode");
        assert!(nan_indexes(&decoded.image).is_empty());
        assert!(meta(&decoded).contains("\"code\":\"blank_out_of_range\""));

        let fits = make_fits(8, 4, 1, &["BLANK   =                   -1"], &[1, 2, 3, 4]);
        let decoded = decode(&fits, true).expect("decode");
        assert!(meta(&decoded).contains("\"code\":\"blank_out_of_range\""));
    }

    #[test]
    fn all_blank_image_serialises_null_bounds() {
        let values: Vec<i16> = vec![-1; 4];
        let fits = make_fits(16, 2, 2, &["BLANK   =                   -1"], &i16_payload(&values));
        let decoded = decode(&fits, true).expect("decode");
        let m = meta(&decoded);
        assert!(m.contains("\"dmin\":null,\"dmax\":null,"), "{m}");
        assert!(m.contains("\"blankCount\":4,\"nanCount\":4"), "{m}");
        assert!(!m.contains("NaN") && !m.contains("inf"), "{m}");
    }

    #[test]
    fn all_nan_float_image_serialises_null_bounds() {
        let data: Vec<u8> = [f32::NAN; 4].iter().flat_map(|v| v.to_be_bytes()).collect();
        let fits = make_fits(-32, 2, 2, &[], &data);
        let m = meta(&decode(&fits, true).expect("decode"));
        assert!(m.contains("\"dmin\":null,\"dmax\":null,"), "{m}");
        assert!(m.contains("\"nanCount\":4"), "{m}");
    }
}
