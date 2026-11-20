//! Editing an XISF image's FITS keywords (spec 11, phase 3).
//!
//! The header is an XML document; the data blocks follow at absolute
//! offsets (`location="attachment:offset:size"`). An edit rewrites only the
//! image's `<FITSKeyword>` elements, in place in the XML text: everything
//! else (properties, other images, whitespace) is kept as written, and an
//! untouched element keeps its exact text. When the new XML still fits
//! before the first data block, nothing else moves; otherwise every block
//! moves by a multiple of the file's block alignment and every attachment
//! location is rewritten. Blocks are never read: they are ranges of the
//! original file in the result.

use quick_xml::events::Event;
use quick_xml::Reader;

use super::{parse_fits_value, ParsedXisf, XISF_HEADER_PREAMBLE};
use crate::edit::{is_locked_keyword, is_managed_keyword, CardEdit, EditableCard, HeaderEditResult, Part};
use crate::error::{Error, Warning};
use crate::header::{format_real, Card, CardKind, Value};

/// One `<FITSKeyword>` of the image, with where it sits in the XML.
struct Keyword {
    name: String,
    value_text: String,
    comment: String,
    /// The element, `<FITSKeyword … />`.
    element: (usize, usize),
    /// The whitespace just before it (empty range when there is none).
    lead: (usize, usize),
}

struct Layout {
    /// The image's start tag (`<Image …>` or `<Image … />`).
    open: (usize, usize),
    self_closing: bool,
    keywords: Vec<Keyword>,
}

fn xisf_error(message: impl Into<String>) -> Error {
    Error::Xisf(message.into())
}

fn attributes(e: &quick_xml::events::BytesStart) -> Result<(String, String, String), Error> {
    let (mut name, mut value, mut comment) = (String::new(), String::new(), String::new());
    for attr in e.attributes() {
        let attr = attr.map_err(|err| xisf_error(format!("invalid FITSKeyword attribute: {}", err)))?;
        let text = attr
            .unescape_value()
            .map_err(|err| xisf_error(format!("invalid FITSKeyword attribute value: {}", err)))?
            .into_owned();
        match attr.key.as_ref() {
            b"name" => name = text,
            b"value" => value = text,
            b"comment" => comment = text,
            _ => {}
        }
    }
    Ok((name, value, comment))
}

/// Finds the image (in document order, as the parser counts them) and its keywords.
fn scan(xml: &str, image_index: usize) -> Result<Layout, Error> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut images = 0usize;
    let mut inside = false; // within any top-level <Image>
    let mut target: Option<Layout> = None;
    let mut depth = 0usize;
    let mut last_text: Option<(usize, usize)> = None;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| xisf_error(format!("XISF XML parse error: {}", e)))?;
        let after = reader.buffer_position() as usize;
        let text = matches!(event, Event::Text(_));
        match event {
            Event::Eof => break,
            Event::Start(ref e) if !inside && e.name().as_ref() == b"Image" => {
                inside = true;
                depth = 0;
                if images == image_index {
                    target = Some(Layout { open: (before, after), self_closing: false, keywords: Vec::new() });
                }
                images += 1;
            }
            Event::Empty(ref e) if !inside && e.name().as_ref() == b"Image" => {
                if images == image_index {
                    return Ok(Layout { open: (before, after), self_closing: true, keywords: Vec::new() });
                }
                images += 1;
            }
            Event::Empty(ref e) if inside && depth == 0 && e.name().as_ref() == b"FITSKeyword" => {
                if let Some(layout) = target.as_mut() {
                    let (name, value_text, comment) = attributes(e)?;
                    let lead = match last_text {
                        Some((s, end)) if end == before && xml[s..end].trim().is_empty() => (s, end),
                        _ => (before, before),
                    };
                    layout.keywords.push(Keyword { name, value_text, comment, element: (before, after), lead });
                }
            }
            Event::Start(_) if inside => depth += 1,
            Event::End(ref e) if inside => {
                if depth == 0 && e.name().as_ref() == b"Image" {
                    inside = false;
                    if let Some(layout) = target.take() {
                        return Ok(layout);
                    }
                } else {
                    depth = depth.saturating_sub(1);
                }
            }
            _ => {}
        }
        last_text = if text { Some((before, after)) } else { None };
    }
    Err(xisf_error(format!("XISF image {} not found in the header", image_index)))
}

fn is_commentary(name: &str, value_text: &str) -> bool {
    matches!(name, "HISTORY" | "COMMENT" | "") && value_text.trim().is_empty()
}

/// Kept in place, never edited: what FITS locks, and the checksums a FITS
/// header carried (meaningless in XISF, kept as they were).
fn locked(name: &str) -> bool {
    is_locked_keyword(name) || is_managed_keyword(name)
}

fn editable_from(layout: &Layout) -> Vec<(usize, EditableCard)> {
    let mut out = Vec::new();
    for (i, k) in layout.keywords.iter().enumerate() {
        let name = k.name.trim().to_uppercase();
        if locked(&name) {
            continue;
        }
        let commentary = is_commentary(&name, &k.value_text);
        let position = out.len();
        out.push((
            i,
            EditableCard {
                position,
                keyword: name,
                kind: if commentary { CardKind::Commentary } else { CardKind::Value },
                value: if commentary { None } else { Some(parse_fits_value(k.value_text.trim())) },
                comment: if k.comment.is_empty() { None } else { Some(k.comment.clone()) },
                raw: vec![String::new()],
            },
        ));
    }
    out
}

fn xml_of(bytes: &[u8]) -> Result<&str, Error> {
    let len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    std::str::from_utf8(&bytes[XISF_HEADER_PREAMBLE..XISF_HEADER_PREAMBLE + len])
        .map_err(|e| xisf_error(format!("XISF header is not valid UTF-8: {}", e)))
}

/// The FITS keywords of the image holding logical HDU `logical` a user may edit.
pub(crate) fn editable_cards(bytes: &[u8], parsed: &ParsedXisf, logical: usize) -> Result<Vec<EditableCard>, Error> {
    let (image, _) = parsed
        .resolve_logical_index(logical)
        .ok_or_else(|| xisf_error(format!("XISF logical HDU {} out of range", logical)))?;
    let xml = xml_of(bytes)?;
    let layout = scan(xml, image)?;
    let mut cards: Vec<EditableCard> = editable_from(&layout).into_iter().map(|(_, c)| c).collect();
    for (card, k) in cards.iter_mut().zip(layout.keywords.iter().filter(|k| !locked(&k.name.trim().to_uppercase()))) {
        card.raw = vec![xml[k.element.0..k.element.1].to_string()];
    }
    Ok(cards)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        Value::Int(v) => v.to_string(),
        Value::BigInt(v) => v.clone(),
        Value::Float(v) => format_real(*v),
        Value::Complex(re, im) => format!("({}, {})", format_real(*re), format_real(*im)),
        Value::Bool(v) => (if *v { "T" } else { "F" }).to_string(),
        Value::Undefined => String::new(),
    }
}

fn invalid(hdu: usize, keyword: &str, why: &str) -> Error {
    Error::InvalidArgument(format!("HDU {}: keyword '{}': {}", hdu, keyword, why))
}

/// The element for one edit (the original's text when nothing changed).
fn element_for(hdu: usize, edit: &CardEdit, originals: &[(usize, EditableCard)], layout: &Layout, xml: &str) -> Result<String, Error> {
    let keyword = edit.keyword.trim().to_uppercase();
    if is_locked_keyword(&keyword) {
        return Err(invalid(hdu, &keyword, "describes the data and cannot be edited"));
    }
    if is_managed_keyword(&keyword) {
        return Err(invalid(hdu, &keyword, "is a checksum keyword and cannot be edited"));
    }
    if !keyword.is_ascii() || keyword.chars().any(|c| c.is_ascii_control() || c == '=') {
        return Err(invalid(hdu, &keyword, "has characters a FITS keyword cannot hold"));
    }
    if let Some((i, original)) = edit.original.and_then(|p| originals.get(p)) {
        let same_comment = original.comment.as_deref().unwrap_or("").trim() == edit.comment.as_deref().unwrap_or("").trim();
        if original.keyword == keyword && original.value == edit.value && same_comment {
            let k = &layout.keywords[*i];
            return Ok(xml[k.element.0..k.element.1].to_string());
        }
    }
    let comment = edit.comment.as_deref().unwrap_or("");
    if !comment.is_ascii() {
        return Err(invalid(hdu, &keyword, "the comment must be ASCII"));
    }
    let value = match &edit.value {
        None => {
            if !matches!(keyword.as_str(), "HISTORY" | "COMMENT" | "") {
                return Err(invalid(hdu, &keyword, "only HISTORY, COMMENT or a blank keyword hold text without a value"));
            }
            String::new()
        }
        Some(v) => {
            if matches!(keyword.as_str(), "HISTORY" | "COMMENT" | "") {
                return Err(invalid(hdu, &keyword, "a commentary keyword holds text, not a value"));
            }
            match v {
                Value::Float(f) if !f.is_finite() => return Err(invalid(hdu, &keyword, "a value must be a finite number")),
                Value::String(s) if !s.is_ascii() => return Err(invalid(hdu, &keyword, "a string value must be ASCII")),
                _ => {}
            }
            value_text(v)
        }
    };
    Ok(format!(
        "<FITSKeyword name=\"{}\" value=\"{}\" comment=\"{}\"/>",
        escape(&keyword),
        escape(&value),
        escape(comment)
    ))
}

/// Every `attachment:OFFSET:` in the XML: (position of the offset digits, offset).
fn attachments(xml: &str) -> Vec<(usize, usize, u64)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = xml[from..].find("attachment:") {
        let start = from + i + "attachment:".len();
        let digits = xml[start..].bytes().take_while(u8::is_ascii_digit).count();
        if let Ok(offset) = xml[start..start + digits].parse::<u64>() {
            out.push((start, start + digits, offset));
        }
        from = start + digits;
    }
    out
}

fn block_alignment(xml: &str, first: u64) -> u64 {
    if let Some(i) = xml.find("XISF:BlockAlignmentSize") {
        let tail = &xml[i..xml.len().min(i + 200)];
        if let Some(v) = tail.find("value=\"") {
            let digits: String = tail[v + 7..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>() {
                if n > 0 {
                    return n;
                }
            }
        }
    }
    if first % 4096 == 0 { 4096 } else { 16 }
}

fn shifted(xml: &str, delta: u64) -> String {
    if delta == 0 {
        return xml.to_string();
    }
    let mut out = String::with_capacity(xml.len() + 64);
    let mut at = 0;
    for (start, end, offset) in attachments(xml) {
        out.push_str(&xml[at..start]);
        out.push_str(&(offset + delta).to_string());
        at = end;
    }
    out.push_str(&xml[at..]);
    out
}

/// The file with the image's FITS keywords rebuilt from `edits` (the full,
/// ordered list of editable keywords wanted), as parts.
pub(crate) fn edit_header(bytes: &[u8], parsed: &ParsedXisf, logical: usize, edits: &[CardEdit]) -> Result<HeaderEditResult, Error> {
    let (image, _) = parsed
        .resolve_logical_index(logical)
        .ok_or_else(|| xisf_error(format!("XISF logical HDU {} out of range", logical)))?;
    let xml = xml_of(bytes)?;
    let layout = scan(xml, image)?;
    let originals = editable_from(&layout);

    // Locked keywords stay where they were relative to the editable ones
    // (the FITS rule: after the editable keyword they followed).
    let mut anchored: Vec<(usize, usize)> = Vec::new(); // (editable before it, keyword index)
    let mut seen = 0usize;
    for (i, k) in layout.keywords.iter().enumerate() {
        if locked(&k.name.trim().to_uppercase()) {
            anchored.push((seen, i));
        } else {
            seen += 1;
        }
    }
    let unit = |i: usize| -> String {
        let k = &layout.keywords[i];
        format!("{}{}", &xml[k.lead.0..k.lead.1], &xml[k.element.0..k.element.1])
    };
    // New keywords take the indentation of the image's last keyword.
    let indent = layout.keywords.last().map(|k| xml[k.lead.0..k.lead.1].to_string()).unwrap_or_default();
    let mut units: Vec<String> = Vec::new();
    let mut next = 0usize;
    let mut flush = |units: &mut Vec<String>, upto: usize| {
        while next < anchored.len() && anchored[next].0 <= upto {
            units.push(unit(anchored[next].1));
            next += 1;
        }
    };
    for edit in edits {
        if let Some(p) = edit.original {
            flush(&mut units, p);
        }
        let element = element_for(logical, edit, &originals, &layout, xml)?;
        let lead = edit
            .original
            .and_then(|p| originals.get(p))
            .map(|(i, _)| xml[layout.keywords[*i].lead.0..layout.keywords[*i].lead.1].to_string())
            .unwrap_or_else(|| indent.clone());
        units.push(format!("{}{}", lead, element));
        if let Some(p) = edit.original {
            flush(&mut units, p + 1);
        }
    }
    flush(&mut units, usize::MAX);
    let body: String = units.concat();

    // Splice it into the XML.
    let new_xml = if let (Some(first), Some(last)) = (layout.keywords.first(), layout.keywords.last()) {
        let (start, end) = (first.lead.0, last.element.1);
        // Anything else between the first and last keyword stays, after them.
        let mut others = String::new();
        let mut at = start;
        for k in &layout.keywords {
            others.push_str(&xml[at..k.lead.0]);
            at = k.element.1;
        }
        others.push_str(&xml[at..end]);
        format!("{}{}{}{}", &xml[..start], body, others, &xml[end..])
    } else if layout.self_closing {
        let tag = &xml[layout.open.0..layout.open.1];
        let opened = format!("{}>", tag.trim_end_matches("/>").trim_end());
        format!("{}{}{}</Image>{}", &xml[..layout.open.0], opened, body, &xml[layout.open.1..])
    } else {
        format!("{}{}{}", &xml[..layout.open.1], body, &xml[layout.open.1..])
    };

    let total = bytes.len() as u64;
    let cards = parsed_cards(&new_xml, image);
    if new_xml == xml {
        return Ok(HeaderEditResult { parts: vec![Part::Source { start: 0, end: total }], length: total, cards, warnings: Vec::new() });
    }

    // Data blocks: still where they were when the new XML fits before the
    // first; else every one moves by whole alignment steps.
    let old_header_end = (XISF_HEADER_PREAMBLE + xml.len()) as u64;
    let first = attachments(xml).iter().map(|a| a.2).min().unwrap_or(old_header_end).max(old_header_end);
    let align = block_alignment(xml, first);
    let mut delta = 0u64;
    let mut final_xml = new_xml.clone();
    for _ in 0..8 {
        final_xml = shifted(&new_xml, delta);
        let needed = (XISF_HEADER_PREAMBLE + final_xml.len()) as u64;
        if needed <= first + delta {
            break;
        }
        delta = (needed - first).div_ceil(align) * align;
    }
    let new_first = first + delta;
    let mut prefix = Vec::with_capacity(new_first as usize);
    prefix.extend_from_slice(&bytes[..8]);
    prefix.extend_from_slice(&(final_xml.len() as u32).to_le_bytes());
    prefix.extend_from_slice(&bytes[12..16]);
    prefix.extend_from_slice(final_xml.as_bytes());
    prefix.resize(new_first as usize, 0);
    let mut parts = vec![Part::Bytes(prefix)];
    if first < total {
        parts.push(Part::Source { start: first, end: total });
    }
    let mut warnings = Vec::new();
    if delta > 0 {
        warnings.push(Warning::new(
            "xisf_blocks_moved",
            Some(logical),
            format!("HDU {}: the header grew past the first data block: the blocks moved by {} bytes", logical, delta),
        ));
    }
    Ok(HeaderEditResult { parts, length: new_first + (total - first), cards, warnings })
}

/// The image's keywords after the edit, as cards (for the caller's display).
fn parsed_cards(xml: &str, image: usize) -> Vec<Card> {
    let Ok(layout) = scan(xml, image) else { return Vec::new() };
    layout
        .keywords
        .iter()
        .map(|k| {
            let name = k.name.trim().to_uppercase();
            if is_commentary(&name, &k.value_text) {
                Card::commentary(&name, &k.comment)
            } else {
                Card::new(&name, parse_fits_value(k.value_text.trim()), if k.comment.is_empty() { None } else { Some(&k.comment) })
            }
        })
        .collect()
}
