use std::collections::BTreeMap;

pub(crate) mod edit;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::compression;
use crate::document::Format;
use crate::cfa::{Cfa, CfaPattern, CfaSource};
use crate::error::{Error, Warning};
use crate::hdu::{Hdu, HduKind};
use crate::header::{Header, Value as HeaderValue};
use crate::image::{Image, OutputType, PixelData, ReadOptions};
use crate::pixels::{self, Mode, Out, Pixels};
use crate::region::{update_header, Selection};
use crate::VALID_BITPIX;

pub(crate) const XISF_SIGNATURE: &[u8; 8] = b"XISF0100";
pub(crate) const XISF_HEADER_PREAMBLE: usize = 16;

#[derive(Debug, Clone)]
pub(crate) struct XisfImage {
    pub(crate) geometry: Vec<usize>,
    pub(crate) sample_format: String,
    pub(crate) color_space: String,
    pub(crate) pixel_storage: String,
    pub(crate) location_method: String,
    pub(crate) location_offset: usize,
    pub(crate) location_size: usize,
    pub(crate) location_encoding: String,
    pub(crate) compression_codec: Option<String>,
    pub(crate) compression_uncompressed_size: usize,
    pub(crate) byte_order: String,
    pub(crate) fits_keywords: BTreeMap<String, HeaderValue>,
    pub(crate) cards: Vec<String>,
    /// For inline/embedded data blocks, the raw decoded bytes captured at
    /// parse time. `None` for attachment blocks (read directly from `bytes`
    /// at decode time).
    pub(crate) inline_payload: Option<Vec<u8>>,
    /// Per-image XISF property tree (id → typed value). Compound properties
    /// (Vector, Matrix, etc.) without a scalar `value` attribute are skipped.
    pub(crate) properties: BTreeMap<String, HeaderValue>,
    /// Optional integrity checksum declared on the data block. The digest
    /// covers the on-disk (compressed if applicable) attachment / inline
    /// payload bytes.
    pub(crate) checksum: Option<XisfChecksum>,
    /// `<ColorFilterArray pattern=… width=… height=…>`: (pattern, width,
    /// height) as written.
    pub(crate) cfa: Option<(String, usize, usize)>,
}

#[derive(Debug, Clone)]
pub(crate) struct XisfChecksum {
    pub(crate) algorithm: String,
    pub(crate) digest: Vec<u8>,
}

impl XisfImage {
    pub(crate) fn channels(&self) -> usize {
        self.geometry.get(2).copied().unwrap_or(1).max(1)
    }
    pub(crate) fn width(&self) -> usize {
        self.geometry.first().copied().unwrap_or(0)
    }
    pub(crate) fn height(&self) -> usize {
        self.geometry.get(1).copied().unwrap_or(0)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedXisf {
    pub(crate) images: Vec<XisfImage>,
    /// File-level XISF property tree (root <xisf>/<Property> elements).
    pub(crate) file_properties: BTreeMap<String, HeaderValue>,
}

impl ParsedXisf {
    #[cfg(test)]
    pub(crate) fn logical_hdu_count(&self) -> usize {
        self.images.iter().map(|img| img.channels()).sum()
    }

    /// For a channel of an RGB (or RGBA) image, the logical index of its
    /// first channel.
    pub(crate) fn rgb_first_channel(&self, logical: usize) -> Option<usize> {
        let (image, channel) = self.resolve_logical_index(logical)?;
        let img = &self.images[image];
        let rgb = matches!(img.color_space.to_ascii_uppercase().as_str(), "RGB" | "RGBA");
        (rgb && img.channels() >= 3).then(|| logical - channel)
    }

    /// Map a flat logical HDU index (one entry per channel) back to the
    /// (image_index, channel_index) pair inside this document.
    pub(crate) fn resolve_logical_index(&self, logical: usize) -> Option<(usize, usize)> {
        let mut cursor = 0usize;
        for (i, image) in self.images.iter().enumerate() {
            let n = image.channels();
            if logical < cursor + n {
                return Some((i, logical - cursor));
            }
            cursor += n;
        }
        None
    }
}

fn channel_label(color_space: &str, channels: usize, channel_index: usize) -> Option<String> {
    let cs = color_space.to_ascii_uppercase();
    if channels == 1 {
        return None;
    }
    let labels: &[&str] = match cs.as_str() {
        "RGB" => &["R", "G", "B"],
        "RGBA" => &["R", "G", "B", "A"],
        "CIELAB" | "L*A*B*" => &["L", "A", "B"],
        "CIEXYZ" | "XYZ" => &["X", "Y", "Z"],
        _ => return Some(format!("CH{}", channel_index)),
    };
    labels.get(channel_index).map(|s| s.to_string())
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

    let (images, file_properties) = parse_document(xml)?;
    if images.is_empty() {
        return Err("XISF header contains no <Image> elements".to_string());
    }

    Ok(ParsedXisf {
        images,
        file_properties,
    })
}

fn parse_document(xml: &str) -> Result<(Vec<XisfImage>, BTreeMap<String, HeaderValue>), String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut images: Vec<XisfImage> = Vec::new();
    let mut file_properties: BTreeMap<String, HeaderValue> = BTreeMap::new();
    let mut current: Option<XisfImage> = None;
    let mut pending_property: Option<PendingProperty> = None;
    let mut property_text: String = String::new();
    // Set when inline data is expected directly inside <Image> or inside a
    // <Data> child of <Image>; carries the text encoding ("base64"/"hex").
    let mut capture_encoding: Option<String> = None;
    // Captured text accumulator for inline/embedded payloads.
    let mut captured_text: String = String::new();
    // True when the active text capture is for a <Data> child element.
    let mut capturing_data_child: bool = false;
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
                    let image = build_image_from_attrs(e)?;
                    if image.location_method == "inline" {
                        capture_encoding = Some(image.location_encoding.clone());
                        captured_text.clear();
                        capturing_data_child = false;
                    } else if image.location_method == "embedded" && !image.location_encoding.is_empty() {
                        capture_encoding = Some(image.location_encoding.clone());
                        captured_text.clear();
                        capturing_data_child = false;
                    } else {
                        capture_encoding = None;
                        captured_text.clear();
                        capturing_data_child = false;
                    }
                    current = Some(image);
                } else if local == "FITSKeyword" {
                    if let Some(image) = current.as_mut() {
                        ingest_fits_keyword(e, image)?;
                    }
                } else if local == "ColorFilterArray" {
                    if let Some(image) = current.as_mut() {
                        image.cfa = Some(cfa_attrs(e));
                    }
                } else if local == "Data" && current.is_some() {
                    // <Data> inside <Image> (embedded form, or PixInsight's
                    // "Data" child). Read encoding attribute if present.
                    if let Some(image) = current.as_ref() {
                        let mut encoding = image.location_encoding.clone();
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"encoding" {
                                if let Ok(v) = attr.unescape_value() {
                                    encoding = v.into_owned();
                                }
                            }
                        }
                        if image.location_method == "embedded" || image.location_method == "inline" {
                            capture_encoding = Some(encoding);
                            captured_text.clear();
                            capturing_data_child = true;
                        }
                    }
                } else if local == "Property" {
                    pending_property = Some(parse_property_attrs(e)?);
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
                } else if local == "ColorFilterArray" {
                    if let Some(image) = current.as_mut() {
                        image.cfa = Some(cfa_attrs(e));
                    }
                } else if local == "Property" {
                    let prop = parse_property_attrs(e)?;
                    if let Some((key, value)) = prop.into_pair_with_text("") {
                        if let Some(image) = current.as_mut() {
                            image.properties.insert(key, value);
                        } else {
                            file_properties.insert(key, value);
                        }
                    }
                }
            }
            Ok(Event::Text(ref t)) => {
                if capture_encoding.is_some() {
                    let raw = t
                        .unescape()
                        .map_err(|err| format!("invalid XML text: {}", err))?;
                    captured_text.push_str(&raw);
                }
                if pending_property.is_some() {
                    let raw = t
                        .unescape()
                        .map_err(|err| format!("invalid XML text: {}", err))?;
                    property_text.push_str(&raw);
                }
            }
            Ok(Event::CData(ref c)) => {
                if capture_encoding.is_some() {
                    let raw = std::str::from_utf8(c.as_ref())
                        .map_err(|err| format!("invalid CDATA: {}", err))?;
                    captured_text.push_str(raw);
                }
                if pending_property.is_some() {
                    let raw = std::str::from_utf8(c.as_ref())
                        .map_err(|err| format!("invalid CDATA: {}", err))?;
                    property_text.push_str(raw);
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let local = std::str::from_utf8(name.as_ref())
                    .map_err(|err| format!("invalid XML tag: {}", err))?;
                if local == "Data" && capturing_data_child {
                    // capture closes; inline_payload is finalised when the
                    // surrounding <Image> closes
                    capturing_data_child = false;
                } else if local == "Property" {
                    if let Some(prop) = pending_property.take() {
                        if let Some((key, value)) = prop.into_pair_with_text(property_text.trim()) {
                            if let Some(image) = current.as_mut() {
                                image.properties.insert(key, value);
                            } else {
                                file_properties.insert(key, value);
                            }
                        }
                        property_text.clear();
                    }
                } else if local == "Image" {
                    if let Some(mut image) = current.take() {
                        if let Some(encoding) = capture_encoding.take() {
                            image.inline_payload = Some(decode_inline_text(
                                &encoding,
                                &captured_text,
                            )?);
                            captured_text.clear();
                        }
                        images.push(image);
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }

    Ok((images, file_properties))
}

#[derive(Debug, Clone)]
struct PendingProperty {
    id: String,
    ty: String,
    value: Option<String>,
}

impl PendingProperty {
    fn into_pair_with_text(self, text: &str) -> Option<(String, HeaderValue)> {
        if self.id.is_empty() {
            return None;
        }
        let raw = self
            .value
            .as_deref()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .or_else(|| if !text.is_empty() { Some(text) } else { None });
        let raw = raw?;
        let value = match self.ty.as_str() {
            "Boolean" => match raw {
                "1" | "true" | "True" | "T" => HeaderValue::Bool(true),
                "0" | "false" | "False" | "F" => HeaderValue::Bool(false),
                other => HeaderValue::String(other.to_string()),
            },
            "Int8" | "Int16" | "Int32" | "Int64" | "UInt8" | "UInt16" | "UInt32" | "UInt64" => {
                raw.parse::<i64>()
                    .map(HeaderValue::Int)
                    .unwrap_or_else(|_| HeaderValue::String(raw.to_string()))
            }
            "Float32" | "Float64" => raw
                .parse::<f64>()
                .map(HeaderValue::Float)
                .unwrap_or_else(|_| HeaderValue::String(raw.to_string())),
            _ => HeaderValue::String(raw.to_string()),
        };
        Some((self.id, value))
    }
}

fn parse_property_attrs(e: &quick_xml::events::BytesStart) -> Result<PendingProperty, String> {
    let mut id = String::new();
    let mut ty = String::new();
    let mut value: Option<String> = None;
    for attr in e.attributes() {
        let attr = attr.map_err(|err| format!("invalid Property attribute: {}", err))?;
        let raw = attr
            .unescape_value()
            .map_err(|err| format!("invalid Property attribute value: {}", err))?
            .into_owned();
        match attr.key.as_ref() {
            b"id" => id = raw,
            b"type" => ty = raw,
            b"value" => value = Some(raw),
            _ => {}
        }
    }
    Ok(PendingProperty { id, ty, value })
}

fn decode_inline_text(encoding: &str, text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let normalised: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let kind = encoding.trim().to_ascii_lowercase();
    match kind.as_str() {
        "" | "base64" => base64::engine::general_purpose::STANDARD
            .decode(normalised.as_bytes())
            .map_err(|err| format!("inline base64 decode failed: {}", err)),
        "hex" => decode_hex(&normalised),
        other => Err(format!("unsupported inline encoding '{}'", other)),
    }
}

fn verify_checksum(image_index: usize, checksum: &XisfChecksum, data: &[u8]) -> Result<(), Error> {
    use sha1::{Digest as Sha1Digest, Sha1};
    use sha2::{Digest as Sha2Digest, Sha256, Sha512};
    use sha3::{Digest as Sha3Digest, Sha3_256, Sha3_512};

    let computed: Vec<u8> = match checksum.algorithm.as_str() {
        "sha-1" | "sha1" => {
            let mut h = Sha1::new();
            <Sha1 as Sha1Digest>::update(&mut h, data);
            h.finalize().to_vec()
        }
        "sha-256" | "sha256" => {
            let mut h = Sha256::new();
            <Sha256 as Sha2Digest>::update(&mut h, data);
            h.finalize().to_vec()
        }
        "sha-512" | "sha512" => {
            let mut h = Sha512::new();
            <Sha512 as Sha2Digest>::update(&mut h, data);
            h.finalize().to_vec()
        }
        "sha3-256" => {
            let mut h = Sha3_256::new();
            <Sha3_256 as Sha3Digest>::update(&mut h, data);
            h.finalize().to_vec()
        }
        "sha3-512" => {
            let mut h = Sha3_512::new();
            <Sha3_512 as Sha3Digest>::update(&mut h, data);
            h.finalize().to_vec()
        }
        other => {
            return Err(Error::Unsupported {
                hdu: None,
                what: format!("XISF checksum algorithm '{}' (image {})", other, image_index),
            });
        }
    };

    if computed != checksum.digest {
        return Err(Error::Checksum {
            image: image_index,
            algorithm: checksum.algorithm.clone(),
        });
    }
    Ok(())
}

fn decode_hex(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 2 != 0 {
        return Err("inline hex payload has odd length".to_string());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    let nibble = |c: u8| -> Result<u8, String> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(format!("invalid hex digit: {}", c as char)),
        }
    };
    for pair in bytes.chunks(2) {
        let hi = nibble(pair[0])?;
        let lo = nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn build_image_from_attrs(e: &quick_xml::events::BytesStart) -> Result<XisfImage, String> {
    let mut geometry: Vec<usize> = Vec::new();
    let mut sample_format = String::new();
    let mut color_space = String::from("Gray");
    let mut pixel_storage = String::from("Planar");
    let mut location_method = String::new();
    let mut location_offset: usize = 0;
    let mut location_size: usize = 0;
    let mut location_encoding = String::new();
    let mut compression_codec: Option<String> = None;
    let mut compression_uncompressed_size: usize = 0;
    let mut byte_order = String::from("little");
    let mut checksum: Option<XisfChecksum> = None;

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
            "pixelStorage" => pixel_storage = value,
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
                } else if location_method == "inline" || location_method == "embedded" {
                    // inline:<encoding> — encoding given as the second component
                    if parts.len() >= 2 {
                        location_encoding = parts[1].to_string();
                    } else if location_method == "embedded" {
                        // embedded: encoding is taken from the <Data encoding="..."/> child
                    }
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
            "checksum" => {
                let parts: Vec<&str> = value.splitn(2, ':').collect();
                if parts.len() == 2 {
                    let algo = parts[0].trim().to_ascii_lowercase();
                    let digest = decode_hex(parts[1].trim()).map_err(|err| {
                        format!("invalid XISF checksum digest '{}': {}", parts[1], err)
                    })?;
                    checksum = Some(XisfChecksum {
                        algorithm: algo,
                        digest,
                    });
                }
            }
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
        pixel_storage,
        location_method,
        location_offset,
        location_size,
        location_encoding,
        compression_codec,
        compression_uncompressed_size,
        byte_order,
        fits_keywords: BTreeMap::new(),
        cards: Vec::new(),
        inline_payload: None,
        properties: BTreeMap::new(),
        checksum,
        cfa: None,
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
    // A FITS string: quotes removed, '' unescaped (as in a FITS header).
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        return HeaderValue::String(raw[1..raw.len() - 1].replace("''", "'"));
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
    logical_index: usize,
    options: &ReadOptions,
) -> Result<Image, Error> {
    let (image_index, channel_index) = parsed
        .resolve_logical_index(logical_index)
        .ok_or_else(|| Error::Xisf(format!("image index out of range: {}", logical_index)))?;
    let image = &parsed.images[image_index];

    if image.geometry.len() < 2 {
        return Err(xisf_error(format!(
            "XISF image {} has unsupported geometry (need >= 2 dims, got {})",
            image_index,
            image.geometry.len()
        )));
    }
    let from_inline = matches!(image.location_method.as_str(), "inline" | "embedded")
        && image.inline_payload.is_some();
    if image.location_method != "attachment" && !from_inline {
        return Err(xisf_error(format!(
            "XISF location method '{}' is not supported (attachment, inline, embedded)",
            image.location_method
        )));
    }

    let info = classify_sample_format(&image.sample_format).map_err(Error::Xisf)?;
    if !VALID_BITPIX.contains(&info.fits_bitpix) {
        return Err(xisf_error(format!("derived BITPIX {} is not valid", info.fits_bitpix)));
    }

    let width = image.width();
    let height = image.height();
    let channels = image.channels();
    if channel_index >= channels {
        return Err(xisf_error(format!(
            "XISF channel index {} out of range (image has {} channels)",
            channel_index, channels
        )));
    }
    let plane_pixels = width
        .checked_mul(height)
        .ok_or_else(|| Error::Xisf("pixel count overflow".to_string()))?;
    let total_pixels = plane_pixels
        .checked_mul(channels)
        .ok_or_else(|| Error::Xisf("pixel count overflow".to_string()))?;

    let raw: &[u8] = if from_inline {
        image.inline_payload.as_deref().unwrap_or(&[])
    } else {
        let payload_end = image
            .location_offset
            .checked_add(image.location_size)
            .ok_or_else(|| Error::Xisf("attachment range overflow".to_string()))?;
        if payload_end > bytes.len() {
            return Err(xisf_error(format!(
                "XISF attachment exceeds file (need {}, have {})",
                payload_end,
                bytes.len()
            )));
        }
        &bytes[image.location_offset..payload_end]
    };

    if let Some(checksum) = &image.checksum {
        verify_checksum(image_index, checksum, raw)?;
    }
    let expected_uncompressed = total_pixels
        .checked_mul(info.bytes_per_sample)
        .ok_or_else(|| Error::Xisf("uncompressed payload overflow".to_string()))?;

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
                other => return Err(xisf_error(format!("unsupported XISF compression codec '{}'", other))),
            };
            &pixel_bytes_owned[..]
        }
    };

    if pixel_bytes.len() < expected_uncompressed {
        return Err(xisf_error(format!(
            "XISF pixel buffer too short: have {}, need {}",
            pixel_bytes.len(),
            expected_uncompressed
        )));
    }

    let little_endian = !image.byte_order.eq_ignore_ascii_case("big");
    let bps = info.bytes_per_sample;
    let storage = image.pixel_storage.to_ascii_lowercase();
    let interleaved = matches!(storage.as_str(), "normal" | "interleaved" | "pixel");

    // Samples of this channel: a contiguous plane (Planar, the default), or
    // every `channels`-th sample (Normal, pixel-interleaved).
    // Region / stride (spec 7). The block is already decoded whole (a
    // compressed block cannot be read in part); only the selected samples
    // are converted.
    let selection = Selection::resolve(logical_index, &[width, height], options.region.as_ref(), options.stride.as_deref())?;
    let n = selection.len();
    let output = options.output;
    let pixels = match (interleaved, selection.is_full()) {
        (true, true) => {
            let samples = pixel_bytes[..total_pixels * bps]
                .chunks_exact(bps)
                .skip(channel_index)
                .step_by(channels);
            decode_samples(samples, &info, little_endian, n, output)
        }
        (false, true) => {
            let start = channel_index * plane_pixels * bps;
            let samples = pixel_bytes[start..start + plane_pixels * bps].chunks_exact(bps);
            decode_samples(samples, &info, little_endian, n, output)
        }
        (true, false) => {
            let at = |i: usize| (i * channels + channel_index) * bps;
            let samples = selection.indices().map(|i| &pixel_bytes[at(i)..at(i) + bps]);
            decode_samples(samples, &info, little_endian, n, output)
        }
        (false, false) => {
            let base = channel_index * plane_pixels;
            let samples = selection.indices().map(|i| &pixel_bytes[(base + i) * bps..(base + i + 1) * bps]);
            decode_samples(samples, &info, little_endian, n, output)
        }
    }
    .map_err(Error::Xisf)?;
    let (image_data, (min, max, nan_count)) = pixels;

    let extname = channel_label(&image.color_space, channels, channel_index);

    let mut header = image.fits_keywords.clone();
    header.insert("SIMPLE".to_string(), HeaderValue::Bool(true));
    let bitpix = match options.output {
        OutputType::F32 => -32,
        OutputType::F64 => -64,
        OutputType::Native => info.fits_bitpix,
    };
    header.insert("BITPIX".to_string(), HeaderValue::Int(bitpix as i64));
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
    if channels > 1 {
        header.insert(
            "FIXI_CHANNEL".to_string(),
            HeaderValue::Int(channel_index as i64),
        );
        header.insert(
            "FIXI_COLORSPACE".to_string(),
            HeaderValue::String(image.color_space.clone()),
        );
        if let Some(label) = &extname {
            header.insert("EXTNAME".to_string(), HeaderValue::String(label.clone()));
        }
    }

    let mut header = Header::new(header, Vec::new());
    update_header(&mut header, &selection);
    let header = header.values().clone();

    let (cfa, cfa_warnings) = xisf_cfa(image, channels, logical_index);

    let mut cards = image.cards.clone();
    cards.insert(0, format!("{:<8}= {:>20}", "BITPIX", -32));
    cards.insert(0, format!("{:<8}= {:>20}", "SIMPLE", "T"));

    // XISF has no BLANK concept: a BLANK FITSKeyword describes an original
    // FITS file, not this sample encoding, so it is never applied here.
    Ok(Image {
        index: logical_index,
        extname,
        format: Format::Xisf,
        naxis: 2,
        shape: selection.out_shape(),
        output: options.output,
        data: image_data,
        scaling: None,
        min,
        max,
        blank_count: 0,
        nan_count,
        header: Header::new(header, cards),
        properties: merged_properties(parsed, image),
        warnings: cfa_warnings,
        compression: None,
        compressed_header: None,
        cfa,
    })
}

fn xisf_error(message: String) -> Error {
    Error::Xisf(message.trim_start_matches("XISF ").to_string())
}

/// Decodes XISF samples (XISF has no scaling) in the representation asked
/// for: f32 / f64, or the sample format itself for Native.
fn decode_samples<'a>(
    samples: impl Iterator<Item = &'a [u8]>,
    info: &SampleFormatInfo,
    le: bool,
    n: usize,
    output: OutputType,
) -> Result<(PixelData, (f64, f64, usize)), String> {
    fn stats<T>(p: &Pixels<T>) -> (f64, f64, usize) {
        (p.min, p.max, p.nan_count)
    }
    match output {
        OutputType::F32 => physical_samples::<f32>(samples, info, le, n).map(|p| {
            let s = stats(&p);
            (PixelData::F32(p.data), s)
        }),
        OutputType::F64 => physical_samples::<f64>(samples, info, le, n).map(|p| {
            let s = stats(&p);
            (PixelData::F64(p.data), s)
        }),
        OutputType::Native => native_samples(samples, info, le, n),
    }
}

/// One loop per sample format, dispatched once (spec 9).
fn physical_samples<'a, E: Out>(
    samples: impl Iterator<Item = &'a [u8]>,
    info: &SampleFormatInfo,
    le: bool,
    n: usize,
) -> Result<Pixels<E>, String> {
    // Integers of at most 32 bits, no scaling: exact, no BLANK.
    let id = Mode::Offset(0);
    let a2 = |c: &[u8]| [c[0], c[1]];
    let a4 = |c: &[u8]| [c[0], c[1], c[2], c[3]];
    let a8 = |c: &[u8]| [c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]];
    match (info.bytes_per_sample, info.is_float, info.is_signed, le) {
        (1, false, false, _) => Ok(pixels::integers(samples.map(|c| c[0] as i64), n, None, id)),
        (1, false, true, _) => Ok(pixels::integers(samples.map(|c| c[0] as i8 as i64), n, None, id)),
        (2, false, false, true) => Ok(pixels::integers(samples.map(|c| u16::from_le_bytes(a2(c)) as i64), n, None, id)),
        (2, false, false, false) => Ok(pixels::integers(samples.map(|c| u16::from_be_bytes(a2(c)) as i64), n, None, id)),
        (2, false, true, true) => Ok(pixels::integers(samples.map(|c| i16::from_le_bytes(a2(c)) as i64), n, None, id)),
        (2, false, true, false) => Ok(pixels::integers(samples.map(|c| i16::from_be_bytes(a2(c)) as i64), n, None, id)),
        (4, false, false, true) => Ok(pixels::integers(samples.map(|c| u32::from_le_bytes(a4(c)) as i64), n, None, id)),
        (4, false, false, false) => Ok(pixels::integers(samples.map(|c| u32::from_be_bytes(a4(c)) as i64), n, None, id)),
        (4, false, true, true) => Ok(pixels::integers(samples.map(|c| i32::from_le_bytes(a4(c)) as i64), n, None, id)),
        (4, false, true, false) => Ok(pixels::integers(samples.map(|c| i32::from_be_bytes(a4(c)) as i64), n, None, id)),
        (4, true, _, true) => Ok(pixels::f32s(samples.map(|c| f32::from_le_bytes(a4(c))), n, false)),
        (4, true, _, false) => Ok(pixels::f32s(samples.map(|c| f32::from_be_bytes(a4(c))), n, false)),
        (8, true, _, true) => Ok(pixels::floats(samples.map(|c| f64::from_le_bytes(a8(c))), n, None)),
        (8, true, _, false) => Ok(pixels::floats(samples.map(|c| f64::from_be_bytes(a8(c))), n, None)),
        (size, float, _, _) => Err(unsupported(size, float)),
    }
}

fn unsupported(size: usize, float: bool) -> String {
    format!("unsupported {} sample size: {}", if float { "float" } else { "integer" }, size)
}

/// The samples in their own type ([`OutputType::Native`]).
fn native_samples<'a>(
    samples: impl Iterator<Item = &'a [u8]>,
    info: &SampleFormatInfo,
    le: bool,
    n: usize,
) -> Result<(PixelData, (f64, f64, usize)), String> {
    macro_rules! typed {
        ($variant:ident, $t:ty, $read:expr) => {{
            let p = pixels::native(samples.map($read), n, |x: $t| x as f64, |_| false);
            Ok((PixelData::$variant(p.data), (p.min, p.max, p.nan_count)))
        }};
    }
    let a2 = |c: &[u8]| [c[0], c[1]];
    let a4 = |c: &[u8]| [c[0], c[1], c[2], c[3]];
    let a8 = |c: &[u8]| [c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]];
    match (info.bytes_per_sample, info.is_float, info.is_signed, le) {
        (1, false, false, _) => typed!(U8, u8, |c: &[u8]| c[0]),
        (1, false, true, _) => typed!(I8, i8, |c: &[u8]| c[0] as i8),
        (2, false, false, true) => typed!(U16, u16, |c: &[u8]| u16::from_le_bytes(a2(c))),
        (2, false, false, false) => typed!(U16, u16, |c: &[u8]| u16::from_be_bytes(a2(c))),
        (2, false, true, true) => typed!(I16, i16, |c: &[u8]| i16::from_le_bytes(a2(c))),
        (2, false, true, false) => typed!(I16, i16, |c: &[u8]| i16::from_be_bytes(a2(c))),
        (4, false, false, true) => typed!(U32, u32, |c: &[u8]| u32::from_le_bytes(a4(c))),
        (4, false, false, false) => typed!(U32, u32, |c: &[u8]| u32::from_be_bytes(a4(c))),
        (4, false, true, true) => typed!(I32, i32, |c: &[u8]| i32::from_le_bytes(a4(c))),
        (4, false, true, false) => typed!(I32, i32, |c: &[u8]| i32::from_be_bytes(a4(c))),
        (4, true, _, true) => typed!(F32, f32, |c: &[u8]| f32::from_le_bytes(a4(c))),
        (4, true, _, false) => typed!(F32, f32, |c: &[u8]| f32::from_be_bytes(a4(c))),
        (8, true, _, true) => typed!(F64, f64, |c: &[u8]| f64::from_le_bytes(a8(c))),
        (8, true, _, false) => typed!(F64, f64, |c: &[u8]| f64::from_be_bytes(a8(c))),
        (size, float, _, _) => Err(unsupported(size, float)),
    }
}

/// One logical HDU per channel of every image.
pub(crate) fn logical_hdus(parsed: &ParsedXisf) -> Vec<Hdu> {
    let mut out = Vec::new();
    for image in parsed.images.iter() {
        let bitpix = classify_sample_format(&image.sample_format).ok().map(|i| i.fits_bitpix);
        let channels = image.channels();
        for channel_index in 0..channels {
            out.push(Hdu {
                index: out.len(),
                kind: HduKind::Image,
                header: Header::new(image.fits_keywords.clone(), image.cards.clone()),
                extname: channel_label(&image.color_space, channels, channel_index),
                xtension: None,
                bitpix,
                naxis: Some(2),
                shape: vec![image.width(), image.height()],
                data_offset: image.location_offset,
                data_len: image.location_size,
                compression: None,
            });
        }
    }
    out
}

/// Merge file-level properties under image-level ones (image-level wins on
/// id collision).
fn merged_properties(parsed: &ParsedXisf, image: &XisfImage) -> BTreeMap<String, HeaderValue> {
    let mut out = parsed.file_properties.clone();
    for (k, v) in image.properties.iter() {
        out.insert(k.clone(), v.clone());
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `"\"KEY\":value"` as the WASM meta JSON would contain it: checks the
    /// extname, the format, the header, then the properties.
    fn meta_has(image: &Image, expected: &str) -> bool {
        let (key, value) = expected.split_once("\":").expect("\"key\":value");
        let key = key.trim_matches('"');
        let key = if key == "bitpix" { "BITPIX" } else { key };
        let value = value.trim_matches('"');
        match key {
            "extname" => image.extname.as_deref() == Some(value),
            "format" => (value == "xisf") == (image.format == Format::Xisf),
            _ => image
                .header
                .get(key)
                .or_else(|| image.properties.get(key))
                .map(|v| v.to_text() == value)
                .unwrap_or(false),
        }
    }

    pub(crate) struct ImageSpec<'a> {
        pub(crate) geometry: &'a str,
        pub(crate) sample_format: &'a str,
        pub(crate) color_space: &'a str,
        pub(crate) compression_attr: Option<&'a str>,
        pub(crate) raw_pixels: &'a [u8],
        pub(crate) payload: Option<&'a [u8]>,
        pub(crate) extra_attrs: &'a str,
        pub(crate) fits_keywords: &'a [(&'a str, &'a str, &'a str)],
        pub(crate) inner_xml: &'a str,
    }

    impl<'a> ImageSpec<'a> {
        pub(crate) fn gray(geometry: &'a str, sample_format: &'a str, raw_pixels: &'a [u8]) -> Self {
            Self {
                geometry,
                sample_format,
                color_space: "Gray",
                compression_attr: None,
                raw_pixels,
                payload: None,
                extra_attrs: "",
                fits_keywords: &[],
                inner_xml: "",
            }
        }
    }

    fn build_minimal_xisf(
        geometry: &str,
        sample_format: &str,
        pixel_bytes: &[u8],
        compression_attr: Option<&str>,
        compressed_payload: Option<&[u8]>,
    ) -> Vec<u8> {
        let kw = [("OBSERVER", "'TEST'", "unit test")];
        let mut spec = ImageSpec::gray(geometry, sample_format, pixel_bytes);
        spec.compression_attr = compression_attr;
        spec.payload = compressed_payload;
        spec.fits_keywords = &kw;
        build_xisf(&[spec])
    }

    pub(crate) fn build_xisf(specs: &[ImageSpec]) -> Vec<u8> {
        let render_image = |spec: &ImageSpec, offset: usize, size: usize| {
            let comp = spec
                .compression_attr
                .map(|c| format!(" compression=\"{}\"", c))
                .unwrap_or_default();
            let kw_xml: String = spec
                .fits_keywords
                .iter()
                .map(|(n, v, c)| {
                    format!(
                        "<FITSKeyword name=\"{}\" value=\"{}\" comment=\"{}\"/>",
                        n, v, c
                    )
                })
                .collect();
            format!(
                "<Image geometry=\"{geom}\" sampleFormat=\"{sf}\" colorSpace=\"{cs}\" location=\"attachment:{off}:{sz}\"{comp}{extra}>{kw}{inner}</Image>",
                geom = spec.geometry,
                sf = spec.sample_format,
                cs = spec.color_space,
                off = offset,
                sz = size,
                comp = comp,
                extra = spec.extra_attrs,
                kw = kw_xml,
                inner = spec.inner_xml,
            )
        };

        let make_header = |offsets: &[usize]| -> String {
            let mut body = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\">",
            );
            for (i, spec) in specs.iter().enumerate() {
                let payload = spec.payload.unwrap_or(spec.raw_pixels);
                body.push_str(&render_image(spec, offsets[i], payload.len()));
            }
            body.push_str("</xisf>");
            body
        };

        let preamble_len = XISF_HEADER_PREAMBLE;
        let mut offsets: Vec<usize> = vec![0; specs.len()];
        let mut header_xml = make_header(&offsets);
        for _ in 0..6 {
            let header_len = header_xml.len();
            let mut cursor = preamble_len + header_len;
            for (i, spec) in specs.iter().enumerate() {
                offsets[i] = cursor;
                let payload = spec.payload.unwrap_or(spec.raw_pixels);
                cursor += payload.len();
            }
            let next = make_header(&offsets);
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
        for spec in specs {
            let payload = spec.payload.unwrap_or(spec.raw_pixels);
            out.extend_from_slice(payload);
        }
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

        let decoded = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert_eq!(decoded.data.f32().len(), 4);
        assert!((decoded.data.f32()[0] - 100.0).abs() < f32::EPSILON);
        assert!((decoded.data.f32()[3] - 400.0).abs() < f32::EPSILON);
        assert!(meta_has(&decoded, "\"format\":\"xisf\""));
        assert!(meta_has(&decoded, "\"bitpix\":-32"));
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
        let decoded = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert_eq!(decoded.data.f32().len(), 16);
        for (i, v) in decoded.data.f32().iter().enumerate() {
            assert!((v - i as f32).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn fits_keywords_become_header() {
        let pixels: Vec<u8> = vec![1, 2, 3, 4];
        let xisf = build_minimal_xisf("2:2", "UInt8", &pixels, None, None);
        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        let decoded = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert!(meta_has(&decoded, "\"OBSERVER\":\"TEST\""));
    }

    #[test]
    fn decodes_planar_rgb_into_three_logical_hdus() {
        // 2x2 RGB, planar (channel-major): R0 R1 R2 R3, G0..G3, B0..B3
        let pixels: Vec<u8> = vec![
            10, 11, 12, 13, // R plane
            20, 21, 22, 23, // G plane
            30, 31, 32, 33, // B plane
        ];
        let mut spec = ImageSpec::gray("2:2:3", "UInt8", &pixels);
        spec.color_space = "RGB";
        spec.extra_attrs = " pixelStorage=\"Planar\"";
        let xisf = build_xisf(&[spec]);

        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        assert_eq!(parsed.images.len(), 1);
        assert_eq!(parsed.images[0].channels(), 3);
        assert_eq!(parsed.logical_hdu_count(), 3);

        let summary = format!("{:?}", logical_hdus(&parsed));
        assert!(summary.contains("extname: Some(\"R\")"));
        assert!(summary.contains("extname: Some(\"G\")"));
        assert!(summary.contains("extname: Some(\"B\")"));

        let r = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("R");
        let g = decode_image(&xisf, &parsed, 1, &ReadOptions::default()).expect("G");
        let b = decode_image(&xisf, &parsed, 2, &ReadOptions::default()).expect("B");
        assert_eq!(r.data.f32().len(), 4);
        assert!((r.data.f32()[0] - 10.0).abs() < f32::EPSILON);
        assert!((g.data.f32()[0] - 20.0).abs() < f32::EPSILON);
        assert!((b.data.f32()[3] - 33.0).abs() < f32::EPSILON);

        assert!(meta_has(&r, "\"extname\":\"R\""));
        assert!(meta_has(&g, "\"FIXI_CHANNEL\":1"));
        assert!(meta_has(&b, "\"FIXI_COLORSPACE\":\"RGB\""));
    }

    fn build_inline_xisf(geometry: &str, sample_format: &str, payload_b64: &str, embedded: bool) -> Vec<u8> {
        let xml = if embedded {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\"><Image geometry=\"{geom}\" sampleFormat=\"{sf}\" colorSpace=\"Gray\" location=\"embedded\"><Data encoding=\"base64\">{data}</Data></Image></xisf>",
                geom = geometry,
                sf = sample_format,
                data = payload_b64,
            )
        } else {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\"><Image geometry=\"{geom}\" sampleFormat=\"{sf}\" colorSpace=\"Gray\" location=\"inline:base64\">{data}</Image></xisf>",
                geom = geometry,
                sf = sample_format,
                data = payload_b64,
            )
        };
        let header_bytes = xml.into_bytes();
        let mut out = Vec::new();
        out.extend_from_slice(XISF_SIGNATURE);
        out.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&header_bytes);
        out
    }

    fn build_xisf_with_raw_xml(xml: &str, payload: &[u8]) -> Vec<u8> {
        let header_bytes = xml.as_bytes();
        let mut out = Vec::new();
        out.extend_from_slice(XISF_SIGNATURE);
        out.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(header_bytes);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn verifies_sha1_checksum_on_attachment() {
        use sha1::{Digest, Sha1};
        let pixels: Vec<u8> = vec![10, 20, 30, 40];
        let mut hasher = Sha1::new();
        hasher.update(&pixels);
        let digest = hasher.finalize();
        let hex_digest: String = digest.iter().map(|b| format!("{:02x}", b)).collect();

        let head = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\"><Image geometry=\"2:2\" sampleFormat=\"UInt8\" colorSpace=\"Gray\" location=\"attachment:OFFSET:4\" checksum=\"sha-1:{digest}\"/></xisf>",
            digest = hex_digest,
        );
        let preamble = XISF_HEADER_PREAMBLE;
        let mut offset = preamble + head.len();
        let mut xml = head.replace("OFFSET", &offset.to_string());
        for _ in 0..4 {
            let new_off = preamble + xml.len();
            if new_off == offset {
                break;
            }
            offset = new_off;
            xml = head.replace("OFFSET", &offset.to_string());
        }
        let bytes = build_xisf_with_raw_xml(&xml, &pixels);
        let parsed = parse_xisf(&bytes, true).expect("parse should succeed");
        assert!(parsed.images[0].checksum.is_some());
        let decoded = decode_image(&bytes, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert_eq!(decoded.data.f32().len(), 4);
    }

    #[test]
    fn rejects_bad_sha256_checksum() {
        let pixels: Vec<u8> = vec![10, 20, 30, 40];
        // wrong sha-256 (all zeros)
        let head = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\"><Image geometry=\"2:2\" sampleFormat=\"UInt8\" colorSpace=\"Gray\" location=\"attachment:OFFSET:4\" checksum=\"sha-256:0000000000000000000000000000000000000000000000000000000000000000\"/></xisf>";
        let preamble = XISF_HEADER_PREAMBLE;
        let mut offset = preamble + head.len();
        let mut xml = head.replace("OFFSET", &offset.to_string());
        for _ in 0..4 {
            let new_off = preamble + xml.len();
            if new_off == offset {
                break;
            }
            offset = new_off;
            xml = head.replace("OFFSET", &offset.to_string());
        }
        let bytes = build_xisf_with_raw_xml(&xml, &pixels);
        let parsed = parse_xisf(&bytes, true).expect("parse should succeed");
        let err = decode_image(&bytes, &parsed, 0, &ReadOptions::default()).unwrap_err();
        assert!(matches!(err, Error::Checksum { image: 0, .. }), "{err}");
    }

    #[test]
    fn captures_file_and_image_properties() {
        // attachment offset is preamble (16) + len(xml header)
        let pixels: Vec<u8> = vec![1, 2, 3, 4];
        // craft XML with both a file-level Property and an image Property
        // (also a self-closing scalar Property and a string Property with text)
        let head_a = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\">\
<Property id=\"XISF:CreatorApplication\" type=\"String\" value=\"PixInsight 1.8\"/>\
<Image geometry=\"2:2\" sampleFormat=\"UInt8\" colorSpace=\"Gray\" location=\"attachment:OFFSET:4\">\
<Property id=\"Observation:Time:Start\" type=\"TimePoint\" value=\"2019-12-11T18:36:09.490\"/>\
<Property id=\"Instrument:Camera:Name\" type=\"String\">FLI Camera Plugin 2.0</Property>\
<Property id=\"Instrument:Telescope:Aperture\" type=\"Float32\" value=\"0.5\"/>\
</Image></xisf>";
        // resolve the offset by templating
        let preamble = XISF_HEADER_PREAMBLE;
        let mut offset = preamble + head_a.len();
        let mut xml = head_a.replace("OFFSET", &offset.to_string());
        for _ in 0..4 {
            let new_offset = preamble + xml.len();
            if new_offset == offset {
                break;
            }
            offset = new_offset;
            xml = head_a.replace("OFFSET", &offset.to_string());
        }
        let bytes = build_xisf_with_raw_xml(&xml, &pixels);
        let parsed = parse_xisf(&bytes, true).expect("parse should succeed");
        assert_eq!(parsed.images.len(), 1);

        // file-level property captured
        assert!(parsed.file_properties.contains_key("XISF:CreatorApplication"));

        // image-level properties captured
        let img_props = &parsed.images[0].properties;
        assert!(img_props.contains_key("Observation:Time:Start"));
        assert!(img_props.contains_key("Instrument:Camera:Name"));
        assert!(img_props.contains_key("Instrument:Telescope:Aperture"));

        // properties surface in the meta JSON
        let decoded = decode_image(&bytes, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert!(meta_has(&decoded, "\"XISF:CreatorApplication\":\"PixInsight 1.8\""));
        assert!(meta_has(&decoded, "\"Observation:Time:Start\":\"2019-12-11T18:36:09.490\""));
        assert!(meta_has(&decoded, "\"Instrument:Camera:Name\":\"FLI Camera Plugin 2.0\""));
        assert!(meta_has(&decoded, "\"Instrument:Telescope:Aperture\":0.5"));
    }

    #[test]
    fn decodes_inline_base64_payload() {
        use base64::Engine;
        let pixels: Vec<u8> = vec![5, 6, 7, 8, 9, 10, 11, 12, 13];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pixels);
        let xisf = build_inline_xisf("3:3", "UInt8", &b64, false);
        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        assert_eq!(parsed.images.len(), 1);
        assert_eq!(parsed.images[0].location_method, "inline");
        let decoded = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert_eq!(decoded.data.f32().len(), 9);
        assert!((decoded.data.f32()[0] - 5.0).abs() < f32::EPSILON);
        assert!((decoded.data.f32()[8] - 13.0).abs() < f32::EPSILON);
    }

    #[test]
    fn decodes_embedded_data_child() {
        use base64::Engine;
        let pixels: Vec<u8> = vec![1, 2, 3, 4];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pixels);
        let xisf = build_inline_xisf("2:2", "UInt8", &b64, true);
        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        assert_eq!(parsed.images[0].location_method, "embedded");
        let decoded = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");
        assert!((decoded.data.f32()[0] - 1.0).abs() < f32::EPSILON);
        assert!((decoded.data.f32()[3] - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn decodes_pixel_interleaved_rgb() {
        // 2x2 RGB, pixel-interleaved: R0G0B0 R1G1B1 R2G2B2 R3G3B3
        let pixels: Vec<u8> = vec![
            10, 20, 30, 11, 21, 31, 12, 22, 32, 13, 23, 33,
        ];
        let mut spec = ImageSpec::gray("2:2:3", "UInt8", &pixels);
        spec.color_space = "RGB";
        spec.extra_attrs = " pixelStorage=\"Normal\"";
        let xisf = build_xisf(&[spec]);

        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        let r = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("R");
        let g = decode_image(&xisf, &parsed, 1, &ReadOptions::default()).expect("G");
        let b = decode_image(&xisf, &parsed, 2, &ReadOptions::default()).expect("B");
        assert!((r.data.f32()[0] - 10.0).abs() < f32::EPSILON);
        assert!((g.data.f32()[1] - 21.0).abs() < f32::EPSILON);
        assert!((b.data.f32()[3] - 33.0).abs() < f32::EPSILON);
    }

    /// Regions and strides in both storage layouts select the same pixels
    /// as slicing the full channel (spec 7).
    #[test]
    fn regions_in_planar_and_interleaved_storage() {
        // 5 x 4 RGB, UInt16 little-endian; channel c, pixel (x, y) holds
        // 1000 c + 10 y + x.
        let (w, h) = (5usize, 4usize);
        let value = |c: usize, x: usize, y: usize| (1000 * c + 10 * y + x) as u16;
        for storage in ["Planar", "Normal"] {
            let mut pixels = Vec::new();
            if storage == "Planar" {
                for c in 0..3 {
                    for y in 0..h {
                        for x in 0..w {
                            pixels.extend(value(c, x, y).to_le_bytes());
                        }
                    }
                }
            } else {
                for y in 0..h {
                    for x in 0..w {
                        for c in 0..3 {
                            pixels.extend(value(c, x, y).to_le_bytes());
                        }
                    }
                }
            }
            let mut spec = ImageSpec::gray("5:4:3", "UInt16", &pixels);
            spec.color_space = "RGB";
            let attrs = format!(" pixelStorage=\"{}\"", storage);
            spec.extra_attrs = &attrs;
            let xisf = build_xisf(&[spec]);
            let parsed = parse_xisf(&xisf, true).expect("parse");
            for c in 0..3 {
                let options = ReadOptions::output(OutputType::Native)
                    .with_region(crate::Region::new(vec![1, 1], vec![5, 4]))
                    .with_stride(vec![2, 1]);
                let image = decode_image(&xisf, &parsed, c, &options).expect("region");
                let want: Vec<u16> = (1..4).flat_map(|y| [1, 3].map(move |x| value(c, x, y))).collect();
                assert_eq!(image.data, PixelData::U16(want), "{storage} channel {c}");
                assert_eq!(image.shape, vec![2, 3]);
                assert_eq!(image.header.get("NAXIS1"), Some(&HeaderValue::Int(2)));
                assert_eq!((image.min, image.max), (value(c, 1, 1) as f64, value(c, 3, 3) as f64));
            }
        }
    }

    #[test]
    fn parses_multi_image_xisf() {
        let pixels_a: Vec<u8> = vec![10, 20, 30, 40];
        let pixels_b: Vec<u8> = vec![1, 2, 3, 4, 5, 6, 7, 8, 9];
        let specs = [
            ImageSpec::gray("2:2", "UInt8", &pixels_a),
            ImageSpec::gray("3:3", "UInt8", &pixels_b),
        ];
        let xisf = build_xisf(&specs);

        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        assert_eq!(parsed.images.len(), 2);
        assert_eq!(parsed.images[0].geometry, vec![2, 2]);
        assert_eq!(parsed.images[1].geometry, vec![3, 3]);

        assert_eq!(logical_hdus(&parsed).iter().map(|h| h.index).collect::<Vec<_>>(), vec![0, 1]);

        let first = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode #0");
        assert_eq!(first.data.f32().len(), 4);
        assert!((first.data.f32()[0] - 10.0).abs() < f32::EPSILON);

        let second = decode_image(&xisf, &parsed, 1, &ReadOptions::default()).expect("decode #1");
        assert_eq!(second.data.f32().len(), 9);
        assert!((second.data.f32()[0] - 1.0).abs() < f32::EPSILON);
        assert!((second.data.f32()[8] - 9.0).abs() < f32::EPSILON);

        // out-of-range request fails predictably
        let err = decode_image(&xisf, &parsed, 2, &ReadOptions::default()).unwrap_err();
        assert!(err.to_string().contains("out of range"), "{err}");
    }

    #[test]
    fn wcs_keywords_pass_through_to_header() {
        let pixels = vec![0u8; 4];
        let kw = [
            ("CTYPE1", "'RA---TAN'", "WCS axis 1"),
            ("CTYPE2", "'DEC--TAN'", "WCS axis 2"),
            ("CRVAL1", "150.0", "RA at reference"),
            ("CRVAL2", "-30.5", "Dec at reference"),
            ("CRPIX1", "1.0", "reference pixel"),
            ("CRPIX2", "1.0", "reference pixel"),
            ("CDELT1", "-0.0002777", "deg/pixel"),
            ("CDELT2", "0.0002777", "deg/pixel"),
            ("EQUINOX", "2000.0", "epoch"),
        ];
        let mut spec = ImageSpec::gray("2:2", "UInt8", &pixels);
        spec.fits_keywords = &kw;
        let xisf = build_xisf(&[spec]);

        let parsed = parse_xisf(&xisf, true).expect("parse should succeed");
        let decoded = decode_image(&xisf, &parsed, 0, &ReadOptions::default()).expect("decode should succeed");

        // Confirm WCS-relevant keywords survive into the synthesised header
        assert!(meta_has(&decoded, "\"CTYPE1\":\"RA---TAN\""));
        assert!(meta_has(&decoded, "\"CTYPE2\":\"DEC--TAN\""));
        assert!(meta_has(&decoded, "\"CRVAL1\":150"));
        assert!(meta_has(&decoded, "\"CRVAL2\":-30.5"));
        assert!(meta_has(&decoded, "\"CRPIX1\":1"));
        assert!(meta_has(&decoded, "\"EQUINOX\":2000"));
    }
}

/// (pattern, width, height) of a `<ColorFilterArray>` element.
fn cfa_attrs(e: &quick_xml::events::BytesStart<'_>) -> (String, usize, usize) {
    let (mut pattern, mut width, mut height) = (String::new(), 0, 0);
    for attr in e.attributes().flatten() {
        let Ok(value) = attr.unescape_value() else { continue };
        match attr.key.as_ref() {
            b"pattern" => pattern = value.trim().to_string(),
            b"width" => width = value.trim().parse().unwrap_or(0),
            b"height" => height = value.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    (pattern, width, height)
}

/// The CFA of a single-channel XISF image, from its `<ColorFilterArray>`
/// element (a `BAYERPAT` FITSKeyword is picked up later, like in FITS).
fn xisf_cfa(image: &XisfImage, channels: usize, index: usize) -> (Option<Cfa>, Vec<Warning>) {
    let Some((pattern, width, height)) = &image.cfa else {
        return (None, Vec::new());
    };
    let warn = |code: &'static str, why: String| (None, vec![Warning::new(code, Some(index), why)]);
    if channels != 1 {
        return warn("cfa-ignored", format!("image {}: ColorFilterArray on a {}-channel image, ignored", index, channels));
    }
    match pattern.parse::<CfaPattern>() {
        Ok(p) if *width == 2 && *height == 2 => (
            Some(Cfa { pattern: p, x_offset: 0, y_offset: 0, row_order: None, source: CfaSource::Xisf }),
            Vec::new(),
        ),
        _ => warn(
            "cfa-unsupported",
            format!(
                "image {}: ColorFilterArray '{}' ({} x {}) is not a 2 x 2 RGB Bayer pattern, not debayered",
                index, pattern, width, height
            ),
        ),
    }
}
