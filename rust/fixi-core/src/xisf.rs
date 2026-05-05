use std::collections::BTreeMap;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::compression;
use crate::{DecodedImage, HeaderValue, API_VERSION, VALID_BITPIX};

pub(crate) const XISF_SIGNATURE: &[u8; 8] = b"XISF0100";
pub(crate) const XISF_HEADER_PREAMBLE: usize = 16;

#[derive(Debug, Clone)]
pub(crate) struct XisfImage {
    pub(crate) geometry: Vec<usize>,
    pub(crate) sample_format: String,
    pub(crate) color_space: String,
    pub(crate) location_method: String,
    pub(crate) location_offset: usize,
    pub(crate) location_size: usize,
    pub(crate) compression_codec: Option<String>,
    pub(crate) compression_uncompressed_size: usize,
    pub(crate) byte_order: String,
    pub(crate) fits_keywords: BTreeMap<String, HeaderValue>,
    pub(crate) cards: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedXisf {
    pub(crate) images: Vec<XisfImage>,
}

pub(crate) fn is_xisf(bytes: &[u8]) -> bool {
    bytes.len() >= XISF_SIGNATURE.len() && &bytes[..XISF_SIGNATURE.len()] == XISF_SIGNATURE
}

pub(crate) fn parse_xisf(bytes: &[u8], _strict: bool) -> Result<ParsedXisf, String> {
    if !is_xisf(bytes) {
        return Err("not an XISF payload (signature mismatch)".to_string());
    }
    if bytes.len() < XISF_HEADER_PREAMBLE {
        return Err("truncated XISF preamble".to_string());
    }

    let header_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if header_len == 0 {
        return Err("XISF header length is zero".to_string());
    }

    let header_end = XISF_HEADER_PREAMBLE
        .checked_add(header_len)
        .ok_or_else(|| "XISF header length overflow".to_string())?;
    if header_end > bytes.len() {
        return Err(format!(
            "truncated XISF header (need {}, have {})",
            header_end,
            bytes.len()
        ));
    }

    let xml = std::str::from_utf8(&bytes[XISF_HEADER_PREAMBLE..header_end])
        .map_err(|e| format!("XISF header is not valid UTF-8: {}", e))?;

    let images = parse_images(xml)?;
    if images.is_empty() {
        return Err("XISF header contains no <Image> elements".to_string());
    }

    Ok(ParsedXisf { images })
}

fn parse_images(xml: &str) -> Result<Vec<XisfImage>, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut images: Vec<XisfImage> = Vec::new();
    let mut current: Option<XisfImage> = None;
    let mut buf: Vec<u8> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Err(e) => return Err(format!("XISF XML parse error: {}", e)),
            Ok(Event::Eof) => break,
            Ok(Event::Start(ref e)) => {
                let name = e.name();
                let local = std::str::from_utf8(name.as_ref())
                    .map_err(|err| format!("invalid XML tag: {}", err))?;
                if local == "Image" && current.is_none() {
                    current = Some(build_image_from_attrs(e)?);
                } else if local == "FITSKeyword" {
                    if let Some(image) = current.as_mut() {
                        ingest_fits_keyword(e, image)?;
                    }
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let local = std::str::from_utf8(name.as_ref())
                    .map_err(|err| format!("invalid XML tag: {}", err))?;
                if local == "Image" && current.is_none() {
                    let image = build_image_from_attrs(e)?;
                    images.push(image);
                } else if local == "FITSKeyword" {
                    if let Some(image) = current.as_mut() {
                        ingest_fits_keyword(e, image)?;
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let local = std::str::from_utf8(name.as_ref())
                    .map_err(|err| format!("invalid XML tag: {}", err))?;
                if local == "Image" {
                    if let Some(image) = current.take() {
                        images.push(image);
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(images)
}

fn build_image_from_attrs(e: &quick_xml::events::BytesStart) -> Result<XisfImage, String> {
    let mut geometry: Vec<usize> = Vec::new();
    let mut sample_format = String::new();
    let mut color_space = String::from("Gray");
    let mut location_method = String::new();
    let mut location_offset: usize = 0;
    let mut location_size: usize = 0;
    let mut compression_codec: Option<String> = None;
    let mut compression_uncompressed_size: usize = 0;
    let mut byte_order = String::from("little");

    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("invalid XISF attribute: {}", err))?;
        let key = std::str::from_utf8(attr.key.as_ref())
            .map_err(|err| format!("invalid XISF attribute name: {}", err))?
            .to_string();
        let value = attr
            .unescape_value()
            .map_err(|err| format!("invalid XISF attribute value: {}", err))?
            .into_owned();

        match key.as_str() {
            "geometry" => {
                geometry = value
                    .split(':')
                    .map(|piece| {
                        piece
                            .trim()
                            .parse::<usize>()
                            .map_err(|err| format!("invalid geometry component '{}': {}", piece, err))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
            }
            "sampleFormat" => sample_format = value,
            "colorSpace" => color_space = value,
            "location" => {
                let parts: Vec<&str> = value.split(':').collect();
                if parts.is_empty() {
                    return Err("XISF location attribute is empty".to_string());
                }
                location_method = parts[0].to_string();
                if location_method == "attachment" {
                    if parts.len() < 3 {
                        return Err(format!("XISF attachment location malformed: '{}'", value));
                    }
                    location_offset = parts[1]
                        .parse::<usize>()
                        .map_err(|err| format!("invalid attachment offset '{}': {}", parts[1], err))?;
                    location_size = parts[2]
                        .parse::<usize>()
                        .map_err(|err| format!("invalid attachment size '{}': {}", parts[2], err))?;
                }
            }
            "compression" => {
                let parts: Vec<&str> = value.split(':').collect();
                if !parts.is_empty() {
                    compression_codec = Some(parts[0].to_string());
                }
                if parts.len() >= 2 {
                    compression_uncompressed_size = parts[1]
                        .parse::<usize>()
                        .map_err(|err| {
                            format!("invalid compression uncompressed size '{}': {}", parts[1], err)
                        })?;
                }
            }
            "byteOrder" => byte_order = value,
            _ => {}
        }
    }

    if sample_format.is_empty() {
        return Err("XISF <Image> missing sampleFormat attribute".to_string());
    }
    if location_method.is_empty() {
        return Err("XISF <Image> missing location attribute".to_string());
    }

    Ok(XisfImage {
        geometry,
        sample_format,
        color_space,
        location_method,
        location_offset,
        location_size,
        compression_codec,
        compression_uncompressed_size,
        byte_order,
        fits_keywords: BTreeMap::new(),
        cards: Vec::new(),
    })
}

fn ingest_fits_keyword(e: &quick_xml::events::BytesStart, image: &mut XisfImage) -> Result<(), String> {
    let mut name = String::new();
    let mut value = String::new();
    let mut comment = String::new();

    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("invalid FITSKeyword attribute: {}", err))?;
        let key = std::str::from_utf8(attr.key.as_ref())
            .map_err(|err| format!("invalid FITSKeyword attribute name: {}", err))?;
        let raw = attr
            .unescape_value()
            .map_err(|err| format!("invalid FITSKeyword attribute value: {}", err))?
            .into_owned();
        match key {
            "name" => name = raw,
            "value" => value = raw,
            "comment" => comment = raw,
            _ => {}
        }
    }

    if name.is_empty() {
        return Ok(());
    }

    let key = name.trim().to_uppercase();
    let parsed = parse_fits_value(value.trim());

    image.fits_keywords.insert(key.clone(), parsed);

    let mut card = format!("{:<8}", key);
    let value_str = value.trim();
    if !value_str.is_empty() {
        card.push_str("= ");
        card.push_str(value_str);
    }
    if !comment.is_empty() {
        card.push_str(" / ");
        card.push_str(comment.trim());
    }
    image.cards.push(card);
    Ok(())
}

fn parse_fits_value(raw: &str) -> HeaderValue {
    if raw.is_empty() {
        return HeaderValue::String(String::new());
    }
    if raw.eq_ignore_ascii_case("T") || raw.eq_ignore_ascii_case("true") {
        return HeaderValue::Bool(true);
    }
    if raw.eq_ignore_ascii_case("F") || raw.eq_ignore_ascii_case("false") {
        return HeaderValue::Bool(false);
    }
    if let Ok(v) = raw.parse::<i64>() {
        return HeaderValue::Int(v);
    }
    let normalized = raw.replace('D', "E").replace('d', "E");
    if let Ok(v) = normalized.parse::<f64>() {
        return HeaderValue::Float(v);
    }
    let trimmed = raw.trim_matches('\'').to_string();
    HeaderValue::String(trimmed)
}

#[derive(Debug, Clone, Copy)]
struct SampleFormatInfo {
    bytes_per_sample: usize,
    is_float: bool,
    is_signed: bool,
    fits_bitpix: i32,
}

fn classify_sample_format(name: &str) -> Result<SampleFormatInfo, String> {
    match name {
        "UInt8" => Ok(SampleFormatInfo { bytes_per_sample: 1, is_float: false, is_signed: false, fits_bitpix: 8 }),
        "Int8" => Ok(SampleFormatInfo { bytes_per_sample: 1, is_float: false, is_signed: true, fits_bitpix: 8 }),
        "UInt16" => Ok(SampleFormatInfo { bytes_per_sample: 2, is_float: false, is_signed: false, fits_bitpix: 16 }),
        "Int16" => Ok(SampleFormatInfo { bytes_per_sample: 2, is_float: false, is_signed: true, fits_bitpix: 16 }),
        "UInt32" => Ok(SampleFormatInfo { bytes_per_sample: 4, is_float: false, is_signed: false, fits_bitpix: 32 }),
        "Int32" => Ok(SampleFormatInfo { bytes_per_sample: 4, is_float: false, is_signed: true, fits_bitpix: 32 }),
        "Float32" => Ok(SampleFormatInfo { bytes_per_sample: 4, is_float: true, is_signed: true, fits_bitpix: -32 }),
        "Float64" => Ok(SampleFormatInfo { bytes_per_sample: 8, is_float: true, is_signed: true, fits_bitpix: -64 }),
        other => Err(format!("unsupported XISF sampleFormat '{}'", other)),
    }
}

pub(crate) fn decode_image(
    bytes: &[u8],
    parsed: &ParsedXisf,
    image_index: usize,
) -> Result<DecodedImage, String> {
    let image = parsed
        .images
        .get(image_index)
        .ok_or_else(|| format!("XISF image index out of range: {}", image_index))?;

    if image.geometry.len() < 2 {
        return Err(format!(
            "XISF image {} has unsupported geometry (need >= 2 dims, got {})",
            image_index,
            image.geometry.len()
        ));
    }
    if image.color_space != "Gray" {
        return Err(format!(
            "XISF colorSpace '{}' is not supported in this build (Gray only)",
            image.color_space
        ));
    }
    if image.location_method != "attachment" {
        return Err(format!(
            "XISF location method '{}' is not supported (attachment only)",
            image.location_method
        ));
    }

    let info = classify_sample_format(&image.sample_format)?;
    if !VALID_BITPIX.contains(&info.fits_bitpix) {
        return Err(format!("derived BITPIX {} is not valid", info.fits_bitpix));
    }

    let width = image.geometry[0];
    let height = image.geometry[1];
    let mut channels: usize = 1;
    if image.geometry.len() >= 3 {
        channels = image.geometry[2];
    }
    if channels != 1 {
        return Err(format!(
            "XISF image has {} channels; only single-channel images are supported in v1",
            channels
        ));
    }
    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| "XISF pixel count overflow".to_string())?;

    let payload_end = image
        .location_offset
        .checked_add(image.location_size)
        .ok_or_else(|| "XISF attachment range overflow".to_string())?;
    if payload_end > bytes.len() {
        return Err(format!(
            "XISF attachment exceeds file (need {}, have {})",
            payload_end,
            bytes.len()
        ));
    }

    let raw = &bytes[image.location_offset..payload_end];
    let expected_uncompressed = pixel_count
        .checked_mul(info.bytes_per_sample)
        .ok_or_else(|| "XISF uncompressed payload overflow".to_string())?;

    let pixel_bytes_owned: Vec<u8>;
    let pixel_bytes: &[u8] = match image.compression_codec.as_deref() {
        None => raw,
        Some(codec) => {
            let target = if image.compression_uncompressed_size > 0 {
                image.compression_uncompressed_size
            } else {
                expected_uncompressed
            };
            pixel_bytes_owned = match codec {
                "zlib" => compression::decode_zlib(raw, target)?,
                "lz4" | "lz4hc" => compression::decode_lz4(raw, target)?,
                "zstd" => compression::decode_zstd(raw, target)?,
                other => return Err(format!("unsupported XISF compression codec '{}'", other)),
            };
            &pixel_bytes_owned[..]
        }
    };

    if pixel_bytes.len() < expected_uncompressed {
        return Err(format!(
            "XISF pixel buffer too short: have {}, need {}",
            pixel_bytes.len(),
            expected_uncompressed
        ));
    }

    let little_endian = !image.byte_order.eq_ignore_ascii_case("big");
    let mut image_data: Vec<f32> = Vec::with_capacity(pixel_count);
    let mut dmin = f64::INFINITY;
    let mut dmax = f64::NEG_INFINITY;

    for i in 0..pixel_count {
        let start = i * info.bytes_per_sample;
        let chunk = &pixel_bytes[start..start + info.bytes_per_sample];
        let value = decode_xisf_scalar(&info, chunk, little_endian)?;
        if value < dmin {
            dmin = value;
        }
        if value > dmax {
            dmax = value;
        }
        image_data.push(value as f32);
    }

    if pixel_count == 0 {
        dmin = 0.0;
        dmax = 0.0;
    }

    let mut header = image.fits_keywords.clone();
    header.insert("SIMPLE".to_string(), HeaderValue::Bool(true));
    header.insert("BITPIX".to_string(), HeaderValue::Int(-32));
    header.insert("NAXIS".to_string(), HeaderValue::Int(2));
    header.insert("NAXIS1".to_string(), HeaderValue::Int(width as i64));
    header.insert("NAXIS2".to_string(), HeaderValue::Int(height as i64));
    header.insert(
        "FIXI_ORIG_BITPIX".to_string(),
        HeaderValue::Int(info.fits_bitpix as i64),
    );
    header.insert(
        "FIXI_FORMAT".to_string(),
        HeaderValue::String("xisf".to_string()),
    );
    header.insert(
        "FIXI_SAMPLEFMT".to_string(),
        HeaderValue::String(image.sample_format.clone()),
    );

    let mut cards = image.cards.clone();
    cards.insert(0, format!("{:<8}= {:>20}", "BITPIX", -32));
    cards.insert(0, format!("{:<8}= {:>20}", "SIMPLE", "T"));

    let mut meta_json = String::from("{");
    meta_json.push_str(&format!("\"index\":{},", image_index));
    meta_json.push_str("\"extname\":null,");
    meta_json.push_str("\"bitpix\":-32,");
    meta_json.push_str("\"naxis\":2,");
    meta_json.push_str(&format!("\"axes\":[{},{}],", width, height));
    meta_json.push_str(&format!("\"dmin\":{},\"dmax\":{},", dmin, dmax));
    meta_json.push_str("\"header\":");
    meta_json.push_str(&header_to_json(&header));
    meta_json.push_str(",\"cards\":[");
    for (i, card) in cards.iter().enumerate() {
        if i > 0 {
            meta_json.push(',');
        }
        meta_json.push('"');
        meta_json.push_str(&escape_json(card));
        meta_json.push('"');
    }
    meta_json.push_str("],\"format\":\"xisf\"}");

    Ok(DecodedImage {
        meta_json,
        image: image_data,
    })
}

fn decode_xisf_scalar(info: &SampleFormatInfo, chunk: &[u8], little_endian: bool) -> Result<f64, String> {
    if chunk.len() != info.bytes_per_sample {
        return Err(format!(
            "internal: pixel chunk size mismatch (expected {}, got {})",
            info.bytes_per_sample,
            chunk.len()
        ));
    }
    if info.is_float {
        return Ok(match info.bytes_per_sample {
            4 => {
                let arr: [u8; 4] = chunk.try_into().map_err(|_| "invalid f32 chunk")?;
                let v = if little_endian {
                    f32::from_le_bytes(arr)
                } else {
                    f32::from_be_bytes(arr)
                };
                v as f64
            }
            8 => {
                let arr: [u8; 8] = chunk.try_into().map_err(|_| "invalid f64 chunk")?;
                if little_endian {
                    f64::from_le_bytes(arr)
                } else {
                    f64::from_be_bytes(arr)
                }
            }
            other => return Err(format!("unsupported float sample size: {}", other)),
        });
    }

    Ok(match (info.bytes_per_sample, info.is_signed, little_endian) {
        (1, false, _) => chunk[0] as f64,
        (1, true, _) => i8::from_le_bytes([chunk[0]]) as f64,
        (2, false, true) => u16::from_le_bytes(chunk.try_into().unwrap()) as f64,
        (2, false, false) => u16::from_be_bytes(chunk.try_into().unwrap()) as f64,
        (2, true, true) => i16::from_le_bytes(chunk.try_into().unwrap()) as f64,
        (2, true, false) => i16::from_be_bytes(chunk.try_into().unwrap()) as f64,
        (4, false, true) => u32::from_le_bytes(chunk.try_into().unwrap()) as f64,
        (4, false, false) => u32::from_be_bytes(chunk.try_into().unwrap()) as f64,
        (4, true, true) => i32::from_le_bytes(chunk.try_into().unwrap()) as f64,
        (4, true, false) => i32::from_be_bytes(chunk.try_into().unwrap()) as f64,
        (other, _, _) => return Err(format!("unsupported integer sample size: {}", other)),
    })
}

pub(crate) fn summary_to_json(parsed: &ParsedXisf) -> String {
    let mut out = String::from("{\"api_version\":\"");
    out.push_str(&escape_json(API_VERSION));
    out.push_str("\",\"format\":\"xisf\",\"hdus\":[");
    for (idx, image) in parsed.images.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let info = classify_sample_format(&image.sample_format).ok();
        let bitpix = info.map(|i| i.fits_bitpix);

        let width = image.geometry.first().copied().unwrap_or(0);
        let height = image.geometry.get(1).copied().unwrap_or(0);

        out.push('{');
        out.push_str(&format!("\"index\":{},", idx));
        out.push_str("\"kind\":\"image\",");
        match bitpix {
            Some(v) => out.push_str(&format!("\"bitpix\":{},", v)),
            None => out.push_str("\"bitpix\":null,"),
        }
        out.push_str("\"naxis\":2,");
        out.push_str(&format!("\"axes\":[{},{}],", width, height));
        out.push_str("\"extname\":null,");
        out.push_str(&format!("\"dataOffset\":{},", image.location_offset));
        out.push_str(&format!("\"dataLength\":{},", image.location_size));
        out.push_str(&format!("\"cardCount\":{}", image.cards.len()));
        out.push('}');
    }
    out.push_str("]}");
    out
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

    fn build_minimal_xisf(
        geometry: &str,
        sample_format: &str,
        pixel_bytes: &[u8],
        compression_attr: Option<&str>,
        compressed_payload: Option<&[u8]>,
    ) -> Vec<u8> {
        let payload = compressed_payload.unwrap_or(pixel_bytes);
        let comp_attr = compression_attr
            .map(|c| format!(" compression=\"{}\"", c))
            .unwrap_or_default();

        let make_header = |offset: usize, size: usize| {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\">\
<Image geometry=\"{geom}\" sampleFormat=\"{sf}\" colorSpace=\"Gray\" location=\"attachment:{off}:{sz}\"{comp}>\
<FITSKeyword name=\"OBSERVER\" value=\"'TEST'\" comment=\"unit test\"/>\
</Image></xisf>",
                geom = geometry,
                sf = sample_format,
                off = offset,
                sz = size,
                comp = comp_attr,
            )
        };

        let preamble_len = XISF_HEADER_PREAMBLE;
        let attachment_size = payload.len();
        let mut header_xml = make_header(0, attachment_size);
        for _ in 0..4 {
            let candidate_offset = preamble_len + header_xml.len();
            let next = make_header(candidate_offset, attachment_size);
            if next == header_xml {
                break;
            }
            header_xml = next;
        }

        let header_bytes = header_xml.into_bytes();
        let mut out = Vec::new();
        out.extend_from_slice(XISF_SIGNATURE);
        out.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&header_bytes);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn signature_recognised() {
        let bytes = b"XISF0100\x10\x00\x00\x00\x00\x00\x00\x00<xisf/>";
        assert!(is_xisf(bytes));
        assert!(!is_xisf(b"SIMPLE  =                    T"));
    }

    #[test]
    fn parse_uncompressed_uint16() {
        let pixels: Vec<u16> = vec![100, 200, 300, 400];
        let mut pixel_bytes = Vec::with_capacity(pixels.len() * 2);
        for v in &pixels {
            pixel_bytes.extend_from_slice(&v.to_le_bytes());
        }
        let xisf = build_minimal_xisf("2:2", "UInt16", &pixel_bytes, None, None);
        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        assert_eq!(parsed.images.len(), 1);
        assert_eq!(parsed.images[0].geometry, vec![2, 2]);
        assert_eq!(parsed.images[0].sample_format, "UInt16");
        assert_eq!(parsed.images[0].location_method, "attachment");

        let decoded = decode_image(&xisf, &parsed, 0).expect("decode should succeed");
        assert_eq!(decoded.image.len(), 4);
        assert!((decoded.image[0] - 100.0).abs() < f32::EPSILON);
        assert!((decoded.image[3] - 400.0).abs() < f32::EPSILON);
        assert!(decoded.meta_json.contains("\"format\":\"xisf\""));
        assert!(decoded.meta_json.contains("\"bitpix\":-32"));
    }

    #[test]
    fn parse_zlib_compressed_uint16() {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        let pixels: Vec<u16> = (0u16..16).collect();
        let mut pixel_bytes = Vec::with_capacity(pixels.len() * 2);
        for v in &pixels {
            pixel_bytes.extend_from_slice(&v.to_le_bytes());
        }

        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&pixel_bytes).unwrap();
        let compressed = encoder.finish().unwrap();

        let xisf = build_minimal_xisf(
            "4:4",
            "UInt16",
            &pixel_bytes,
            Some(&format!("zlib:{}", pixel_bytes.len())),
            Some(&compressed),
        );

        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        let decoded = decode_image(&xisf, &parsed, 0).expect("decode should succeed");
        assert_eq!(decoded.image.len(), 16);
        for (i, v) in decoded.image.iter().enumerate() {
            assert!((v - i as f32).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn fits_keywords_become_header() {
        let pixels: Vec<u8> = vec![1, 2, 3, 4];
        let xisf = build_minimal_xisf("2:2", "UInt8", &pixels, None, None);
        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        let decoded = decode_image(&xisf, &parsed, 0).expect("decode should succeed");
        assert!(decoded.meta_json.contains("\"OBSERVER\":\"TEST\""));
    }

    #[test]
    fn rejects_color_image() {
        let pixels = vec![0u8; 12];
        let xisf = build_minimal_xisf("2:2:3", "UInt8", &pixels, None, None);
        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        let err = decode_image(&xisf, &parsed, 0).unwrap_err();
        assert!(err.contains("channels") || err.contains("colorSpace"));
    }
}
