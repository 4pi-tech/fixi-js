//! Editing an HDU's header in place (spec 11, phase 1: uncompressed FITS).
//!
//! The caller sends the full, ordered list of the cards a user may edit;
//! fixi rebuilds the header around the locked cards and hands back the file
//! as parts: the new header bytes, and byte ranges of the original for
//! everything else, so the data is never copied.

use crate::error::{Error, Warning};
use crate::fits::checksum;
use crate::header::{is_standard_keyword, Card, CardKind, Value};
use crate::{FITS_BLOCK_SIZE, FITS_CARD_SIZE};

/// What the layout and meaning of the data depend on: never edited.
pub fn is_locked_keyword(keyword: &str) -> bool {
    const PLAIN: [&str; 14] = [
        "SIMPLE", "XTENSION", "BITPIX", "NAXIS", "EXTEND", "PCOUNT", "GCOUNT", "GROUPS", "BZERO", "BSCALE",
        "BLANK", "TFIELDS", "THEAP", "END",
    ];
    const NUMBERED: [&str; 7] = ["NAXIS", "TFORM", "TBCOL", "TSCAL", "TZERO", "TNULL", "TDIM"];
    PLAIN.contains(&keyword)
        || NUMBERED.iter().any(|prefix| {
            keyword
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// For a tile-compressed image (spec 11, phase 2): the compression keywords
/// and the description of the table that carries the compressed tiles,
/// besides [`is_locked_keyword`]. The image's own keywords sit in the same
/// header, verbatim, and stay editable.
pub fn is_compression_keyword(keyword: &str) -> bool {
    const PLAIN: [&str; 19] = [
        "ZIMAGE", "ZCMPTYPE", "ZBITPIX", "ZNAXIS", "ZMASKCMP", "ZSIMPLE", "ZTENSION", "ZEXTEND", "ZBLOCKED",
        "ZPCOUNT", "ZGCOUNT", "ZQUANTIZ", "ZDITHER0", "ZBLANK", "ZSCALE", "ZZERO", "ZHECKSUM", "ZDATASUM", "ZTHEAP",
    ];
    const NUMBERED: [&str; 7] = ["ZNAXIS", "ZTILE", "ZNAME", "ZVAL", "TTYPE", "TUNIT", "TDISP"];
    PLAIN.contains(&keyword)
        || NUMBERED.iter().any(|prefix| {
            keyword
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Locked in this HDU: structural keywords, and for a tile-compressed image
/// its compression keywords too.
pub(crate) fn is_locked_in(keyword: &str, tiled: bool) -> bool {
    is_locked_keyword(keyword) || (tiled && is_compression_keyword(keyword))
}

/// Rewritten by fixi on every edit, never by the caller.
pub fn is_managed_keyword(keyword: &str) -> bool {
    keyword == "CHECKSUM" || keyword == "DATASUM"
}

/// A card the user may edit, as listed by [`crate::Document::editable_cards`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct EditableCard {
    /// Position in the editable list (what [`CardEdit::original`] refers to).
    pub position: usize,
    /// `OBJECT`, `ESO DET DIT` (HIERARCH), `HISTORY`, `""`.
    pub keyword: String,
    /// Value, HIERARCH or commentary.
    pub kind: CardKind,
    /// The value; `None` for commentary cards.
    pub value: Option<Value>,
    /// The comment, or a commentary card's text.
    pub comment: Option<String>,
    /// The card's line(s) in the file (several with `CONTINUE`).
    pub raw: Vec<String>,
}

/// One card of the header asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct CardEdit {
    /// `OBJECT`, `ESO DET DIT` (written as HIERARCH), `HISTORY`, `COMMENT`, `""`.
    pub keyword: String,
    /// `None` for a commentary card.
    pub value: Option<Value>,
    /// The comment after `/`, or a commentary card's text.
    pub comment: Option<String>,
    /// The editable card it comes from, when it is not a new one: unchanged,
    /// it is written with its original line(s), byte for byte.
    pub original: Option<usize>,
}

/// What happens to `CHECKSUM` / `DATASUM`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChecksumPolicy {
    /// Kept (recomputed) when the HDU had them, not added otherwise.
    #[default]
    Keep,
    /// Written whether or not the HDU had them.
    Always,
    /// Dropped.
    Remove,
}

/// Options of [`crate::Document::edit_header`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeaderEditOptions {
    /// `CHECKSUM` / `DATASUM` handling (default: keep).
    pub checksum: ChecksumPolicy,
}

/// One piece of the edited file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// New bytes: the rebuilt header.
    Bytes(Vec<u8>),
    /// A byte range of the original file, unchanged.
    Source {
        /// First byte.
        start: u64,
        /// One past the last byte.
        end: u64,
    },
}

/// The edited file, as parts to concatenate.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderEditResult {
    /// In order; together, the new file.
    pub parts: Vec<Part>,
    /// Total length of the new file.
    pub length: u64,
    /// The new header's cards (`END` left out).
    pub cards: Vec<Card>,
    /// Non-fatal anomalies (a checksum that did not verify before the edit…).
    pub warnings: Vec<Warning>,
}

fn invalid(hdu: usize, keyword: &str, why: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!("HDU {}: keyword '{}': {}", hdu, keyword, why))
}

/// The editable cards among an HDU's parsed cards.
pub(crate) fn editable(records: &[Card], tiled: bool) -> Vec<EditableCard> {
    records
        .iter()
        .filter(|c| c.kind != CardKind::End && !is_locked_in(&c.keyword, tiled) && !is_managed_keyword(&c.keyword))
        .enumerate()
        .map(|(position, c)| EditableCard {
            position,
            keyword: c.keyword.clone(),
            kind: c.kind,
            value: c.value.clone(),
            comment: c.comment.clone(),
            raw: c.raw.clone(),
        })
        .collect()
}

/// Commentary text longer than a card is split over several.
const COMMENTARY_WIDTH: usize = FITS_CARD_SIZE - 8;

fn is_commentary_keyword(keyword: &str) -> bool {
    matches!(keyword, "COMMENT" | "HISTORY" | "")
}

/// The card(s) for one edit, with its warnings.
fn card_for(hdu: usize, tiled: bool, edit: &CardEdit, originals: &[EditableCard], warnings: &mut Vec<Warning>) -> Result<Vec<Card>, Error> {
    let keyword = edit.keyword.trim();
    if is_locked_keyword(keyword) {
        return Err(invalid(hdu, keyword, "describes the data and cannot be edited"));
    }
    if tiled && is_compression_keyword(keyword) {
        return Err(invalid(hdu, keyword, "describes the compression and cannot be edited"));
    }
    if is_managed_keyword(keyword) {
        return Err(invalid(hdu, keyword, "is rewritten by fixi (checksums)"));
    }
    if !keyword.is_ascii() || keyword.contains('=') || keyword.chars().any(|c| c.is_ascii_control()) {
        return Err(invalid(hdu, keyword, "has characters a FITS keyword cannot hold"));
    }

    // Unchanged: the original line(s), byte for byte.
    if let Some(original) = edit.original.and_then(|p| originals.get(p)) {
        let same_comment = original.comment.as_deref().unwrap_or("").trim() == edit.comment.as_deref().unwrap_or("").trim();
        if original.keyword == keyword && original.value == edit.value && same_comment {
            let mut card = Card {
                keyword: original.keyword.clone(),
                kind: original.kind,
                value: original.value.clone(),
                comment: original.comment.clone(),
                raw: original.raw.clone(),
            };
            card.raw.iter_mut().for_each(|l| *l = format!("{:<80}", l));
            return Ok(vec![card]);
        }
    }

    match &edit.value {
        None => {
            // Commentary: HISTORY, COMMENT, a blank keyword, or any keyword
            // written without a value.
            if !is_commentary_keyword(keyword) && !is_standard_keyword(keyword) {
                return Err(invalid(hdu, keyword, "a card without a value needs a keyword of at most 8 characters"));
            }
            let text = edit.comment.as_deref().unwrap_or("");
            if !text.is_ascii() {
                return Err(invalid(hdu, keyword, "the text must be ASCII"));
            }
            let chars: Vec<char> = text.chars().collect();
            if chars.len() <= COMMENTARY_WIDTH {
                return Ok(vec![Card::commentary(keyword, text)]);
            }
            warnings.push(Warning::new(
                "commentary_split",
                Some(hdu),
                format!("HDU {}: a {} text of {} characters was split over several cards", hdu, if keyword.is_empty() { "blank" } else { keyword }, chars.len()),
            ));
            Ok(chars
                .chunks(COMMENTARY_WIDTH)
                .map(|piece| Card::commentary(keyword, &piece.iter().collect::<String>()))
                .collect())
        }
        Some(value) => {
            if keyword.is_empty() || is_commentary_keyword(keyword) {
                return Err(invalid(hdu, keyword, "a commentary keyword holds text, not a value"));
            }
            match value {
                Value::Float(v) if !v.is_finite() => return Err(invalid(hdu, keyword, "a value must be a finite number")),
                Value::Complex(re, im) if !re.is_finite() || !im.is_finite() => {
                    return Err(invalid(hdu, keyword, "a value must be a finite number"))
                }
                Value::String(s) if !s.is_ascii() => return Err(invalid(hdu, keyword, "a string value must be ASCII")),
                _ => {}
            }
            if edit.comment.as_deref().is_some_and(|c| !c.is_ascii()) {
                return Err(invalid(hdu, keyword, "the comment must be ASCII"));
            }
            let card = Card::new(keyword, value.clone(), edit.comment.as_deref().filter(|c| !c.trim().is_empty()));
            if card.raw.iter().any(|l| l.len() > FITS_CARD_SIZE) {
                return Err(invalid(hdu, keyword, "does not fit in a card (keyword too long for HIERARCH)"));
            }
            Ok(vec![card])
        }
    }
}

/// The new header: the locked cards that open the header, then the edits in
/// order, each locked card further down kept after the editable card it
/// followed; the checksum cards; `END`. Returns the cards and, when a
/// checksum is to be written, the line holding `CHECKSUM`.
pub(crate) struct Rebuilt {
    pub(crate) cards: Vec<Card>,
    pub(crate) blocks: Vec<u8>,
    pub(crate) warnings: Vec<Warning>,
}

/// What to write of the checksum cards, and the data sum they rest on.
pub(crate) struct Checksums {
    pub(crate) datasum: u32,
    pub(crate) checksum: bool,
    pub(crate) datasum_card: bool,
}

pub(crate) fn rebuild(
    hdu: usize,
    tiled: bool,
    records: &[Card],
    edits: &[CardEdit],
    sums: Option<Checksums>,
) -> Result<Rebuilt, Error> {
    let originals = editable(records, tiled);
    let mut warnings = Vec::new();

    // ZHECKSUM is the checksum of the uncompressed image's header, which an
    // edit changes and which is not rebuilt here: kept while nothing
    // changed, dropped (with a warning) otherwise. ZDATASUM stays: the
    // pixels do not change.
    let unchanged = edits.len() == originals.len()
        && edits.iter().enumerate().all(|(i, e)| {
            let o = &originals[i];
            e.original == Some(i)
                && e.keyword.trim() == o.keyword
                && e.value == o.value
                && e.comment.as_deref().unwrap_or("").trim() == o.comment.as_deref().unwrap_or("").trim()
        });
    let drop_zhecksum = tiled && !unchanged && records.iter().any(|c| c.keyword == "ZHECKSUM");
    if drop_zhecksum {
        warnings.push(Warning::new(
            "zhecksum_dropped",
            Some(hdu),
            format!("HDU {}: ZHECKSUM (the uncompressed image's header checksum) no longer applies and was removed", hdu),
        ));
    }

    // Kept checksum cards stay where they were: the file's own lines (order,
    // comments, a DATASUM's padding), only the CHECKSUM's sixteen characters
    // rewritten (computed last). A CHECKSUM line not in that fixed form, or a
    // DATASUM with another value, is written anew in its place.
    let fixed = |c: &Card| c.raw.len() == 1 && c.raw[0].len() >= 28 && &c.raw[0][10..11] == "'" && &c.raw[0][27..28] == "'";
    let managed = |card: &Card| -> Option<Card> {
        let sums = sums.as_ref()?;
        match card.keyword.as_str() {
            "CHECKSUM" if sums.checksum => Some(if fixed(card) {
                let line = format!("{:<80}", card.raw[0]);
                Card { raw: vec![format!("{}{}{}", &line[..11], "0".repeat(16), &line[27..])], ..card.clone() }
            } else {
                Card::new("CHECKSUM", Value::String("0".repeat(16)), Some("HDU checksum"))
            }),
            "DATASUM" if sums.datasum_card => {
                let same = card.value.as_ref().is_some_and(|v| v.to_text().trim().parse::<u32>().ok() == Some(sums.datasum));
                Some(if same { card.clone() } else { Card::new("DATASUM", Value::String(sums.datasum.to_string()), Some("data unit checksum")) })
            }
            _ => None,
        }
    };

    // Locked (and kept checksum) cards, each with the number of editable
    // cards before it.
    let mut prefix = Vec::new();
    let mut anchored: Vec<(usize, Card)> = Vec::new();
    let mut seen_editable = 0usize;
    let mut in_prefix = true;
    for card in records.iter().filter(|c| c.kind != CardKind::End) {
        let kept = if is_managed_keyword(&card.keyword) {
            match managed(card) {
                Some(c) => c,
                None => continue,
            }
        } else if drop_zhecksum && card.keyword == "ZHECKSUM" {
            continue;
        } else if is_locked_in(&card.keyword, tiled) {
            card.clone()
        } else {
            in_prefix = false;
            seen_editable += 1;
            continue;
        };
        if in_prefix {
            prefix.push(kept);
        } else {
            anchored.push((seen_editable, kept));
        }
    }

    let mut out: Vec<Card> = prefix;
    let mut next_anchored = 0usize;
    // A locked card further down follows the editable card it followed in
    // the file (anchor a: after editable a - 1), or, that one gone, comes
    // before the one it preceded (editable a).
    let mut flush = |out: &mut Vec<Card>, upto: usize| {
        while next_anchored < anchored.len() && anchored[next_anchored].0 <= upto {
            out.push(anchored[next_anchored].1.clone());
            next_anchored += 1;
        }
    };
    for edit in edits {
        if let Some(p) = edit.original {
            flush(&mut out, p);
        }
        out.extend(card_for(hdu, tiled, edit, &originals, &mut warnings)?);
        if let Some(p) = edit.original {
            flush(&mut out, p + 1);
        }
    }
    flush(&mut out, usize::MAX);

    // Checksum cards asked for that the HDU did not have: last.
    if let Some(sums) = &sums {
        if sums.datasum_card && !out.iter().any(|c| c.keyword == "DATASUM") {
            out.push(Card::new("DATASUM", Value::String(sums.datasum.to_string()), Some("data unit checksum")));
        }
        if sums.checksum && !out.iter().any(|c| c.keyword == "CHECKSUM") {
            out.push(Card::new("CHECKSUM", Value::String("0".repeat(16)), Some("HDU checksum")));
        }
    }
    let checksum_at = sums.as_ref().filter(|s| s.checksum).and_then(|_| out.iter().position(|c| c.keyword == "CHECKSUM"));
    let datasum = sums.as_ref().map(|s| s.datasum);
    let lines: Vec<String> = out.iter().flat_map(|c| c.raw.iter().map(|l| format!("{:<80}", l))).collect();
    let checksum_line = checksum_at.map(|card| out[..card].iter().map(|c| c.raw.len()).sum::<usize>());
    let mut blocks: Vec<u8> = lines.concat().into_bytes();
    blocks.extend_from_slice(format!("{:<80}", "END").as_bytes());
    blocks.resize(blocks.len().div_ceil(FITS_BLOCK_SIZE) * FITS_BLOCK_SIZE, b' ');
    if let (Some(line), Some(dsum)) = (checksum_line, datasum) {
        let code = checksum::encode(!checksum::sum32(&blocks, dsum));
        let at = line * FITS_CARD_SIZE + 11;
        blocks[at..at + 16].copy_from_slice(code.as_bytes());
    }
    Ok(Rebuilt { cards: out, blocks, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_and_managed_keywords() {
        for k in ["SIMPLE", "BITPIX", "NAXIS", "NAXIS2", "NAXIS999", "BZERO", "TFORM12", "TDIM3", "END"] {
            assert!(is_locked_keyword(k), "{k}");
        }
        for k in ["OBJECT", "NAXISX", "TFORM", "TTYPE1", "ZEROPT", "HISTORY", "ESO DET DIT"] {
            assert!(!is_locked_keyword(k), "{k}");
        }
        assert!(is_managed_keyword("CHECKSUM") && is_managed_keyword("DATASUM"));
    }
}
