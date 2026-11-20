//! Header keywords: an ordered card model (spec 4).
//!
//! A [`Header`] keeps every card of an HDU in file order ([`Header::cards`]),
//! with `CONTINUE` long strings joined, `HIERARCH` keywords recognised and
//! comments kept. Next to it, a flat keyword map ([`Header::values`]) gives
//! the first value of each keyword, with `HISTORY` / `COMMENT` text under
//! `HISTORY__<n>` / `COMMENT__<n>`: the shape JS9 has always received.

use std::collections::BTreeMap;

use crate::error::{Error, Warning};

/// A keyword value.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(untagged))]
pub enum Value {
    /// `T` / `F`.
    Bool(bool),
    /// Integer.
    Int(i64),
    /// Integer that does not fit `i64` (e.g. `BZERO = 9223372036854775808`),
    /// as its exact decimal text.
    BigInt(String),
    /// Real number (`D` exponents accepted).
    Float(f64),
    /// Complex number, `(re, im)`.
    Complex(f64, f64),
    /// Character string: quotes removed, `''` unescaped, trailing blanks
    /// trimmed, `CONTINUE` pieces joined.
    String(String),
    /// `KEY =` with no value.
    Undefined,
}

impl Value {
    /// Integer view: floats are truncated, numeric strings parsed, booleans 0 / 1.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Float(v) => Some(*v as i64),
            Value::String(v) => v.trim().parse::<i64>().ok(),
            Value::Bool(v) => Some(i64::from(*v)),
            Value::BigInt(_) | Value::Complex(..) | Value::Undefined => None,
        }
    }

    /// Real view: numeric strings parsed (Fortran `D` exponents accepted).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            Value::BigInt(v) => v.parse::<f64>().ok(),
            Value::String(v) => v.trim().replace(['D', 'd'], "E").parse::<f64>().ok(),
            Value::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
            Value::Complex(..) | Value::Undefined => None,
        }
    }

    /// Logical view: `T` / `F` only.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// String view: the text of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(v) => Some(v),
            _ => None,
        }
    }

    /// The value as it would read in a card, without quotes.
    pub fn to_text(&self) -> String {
        match self {
            Value::String(v) => v.trim().to_string(),
            Value::Int(v) => v.to_string(),
            Value::BigInt(v) => v.clone(),
            Value::Float(v) => v.to_string(),
            Value::Complex(re, im) => format!("({}, {})", re, im),
            Value::Bool(v) => (if *v { "T" } else { "F" }).to_string(),
            Value::Undefined => String::new(),
        }
    }

    /// Lower-case type name: `logical`, `integer`, `biginteger`, `real`,
    /// `complex`, `string`, `undefined`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Bool(_) => "logical",
            Value::Int(_) => "integer",
            Value::BigInt(_) => "biginteger",
            Value::Float(_) => "real",
            Value::Complex(..) => "complex",
            Value::String(_) => "string",
            Value::Undefined => "undefined",
        }
    }
}

/// What a card is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum CardKind {
    /// `KEYWORD = value / comment`.
    Value,
    /// `COMMENT`, `HISTORY`, a blank keyword, or any card without `= ` in
    /// columns 9-10. The text is in [`Card::comment`].
    Commentary,
    /// `HIERARCH A B C = value / comment` (ESO convention).
    Hierarch,
    /// `END`.
    End,
}

/// One header card, possibly spanning several 80-character lines
/// (`CONTINUE`).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Card {
    /// `NAXIS1`, `ESO DET CHIP NAME` for `HIERARCH`, `HISTORY`, `""` for a
    /// blank keyword.
    pub keyword: String,
    /// What the card is.
    pub kind: CardKind,
    /// The value, for value and `HIERARCH` cards.
    pub value: Option<Value>,
    /// The comment (after `/`), or the text of a commentary card.
    pub comment: Option<String>,
    /// The 80-character line(s), several when `CONTINUE` was used.
    pub raw: Vec<String>,
}

impl Card {
    /// A value card, formatted in FITS fixed format. A keyword longer than 8
    /// characters, or with characters outside `A-Z 0-9 - _`, becomes a
    /// `HIERARCH` card; a long string is split over `CONTINUE` cards.
    pub fn new(keyword: &str, value: Value, comment: Option<&str>) -> Card {
        let hierarch = !is_standard_keyword(keyword);
        let raw = format_card(keyword, &value, comment, hierarch);
        Card {
            keyword: keyword.to_string(),
            kind: if hierarch { CardKind::Hierarch } else { CardKind::Value },
            value: Some(value),
            comment: comment.map(str::to_string),
            raw,
        }
    }

    /// A commentary card (`HISTORY`, `COMMENT`, ...) holding `text`.
    pub fn commentary(keyword: &str, text: &str) -> Card {
        let line = pad80(&format!("{:<8}{}", keyword, text));
        Card {
            keyword: keyword.to_string(),
            kind: CardKind::Commentary,
            value: None,
            comment: Some(text.trim().to_string()),
            raw: vec![line],
        }
    }

    /// Whether this card holds a value (value or `HIERARCH` card).
    pub fn has_value(&self) -> bool {
        matches!(self.kind, CardKind::Value | CardKind::Hierarch)
    }
}

/// Keywords of an HDU: ordered cards, the flat keyword map, and the raw
/// cards of the file.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Header {
    cards: Vec<Card>,
    values: BTreeMap<String, Value>,
    raw: Vec<String>,
}

impl Header {
    /// Builds a header from a keyword map and raw cards (XISF keywords,
    /// synthetic headers). The ordered cards are generated from the map.
    pub fn new(values: BTreeMap<String, Value>, raw: Vec<String>) -> Self {
        let cards = values.iter().map(|(k, v)| synth_card(k, v)).collect();
        Self { cards, values, raw }
    }

    /// Builds a header from parsed cards (`END` included or not) and the
    /// raw lines they came from. The flat map is derived from the cards.
    pub fn from_cards(cards: Vec<Card>, raw: Vec<String>) -> Self {
        let values = flat_values(&cards);
        Self { cards, values, raw }
    }

    /// Parses card lines (shorter lines are padded to 80 characters) up to
    /// `END`, in compat mode: invalid keywords and non-ASCII characters are
    /// kept (the latter as `?`) and reported in the warnings.
    pub fn parse(lines: &[&str]) -> (Header, Vec<Warning>) {
        let padded: Vec<String> = lines.iter().map(|l| pad80(l)).collect();
        let bytes: Vec<&[u8]> = padded.iter().map(|l| l.as_bytes()).collect();
        // Compat mode never fails.
        let (cards, warnings) = parse_cards(&bytes, 0, false).unwrap_or_default();
        let raw = cards.iter().flat_map(|c| c.raw.iter().cloned()).collect();
        (Header::from_cards(cards, raw), warnings)
    }

    /// First value of a keyword (cfitsio behaviour), case-insensitive.
    /// `HIERARCH` keywords are looked up by their normalised name
    /// (`"ESO DET CHIP NAME"`). An undefined value (`KEY =`) is `None`;
    /// see [`Header::get_all`].
    pub fn get(&self, key: &str) -> Option<&Value> {
        if let Some(v) = self.values.get(key) {
            return Some(v);
        }
        self.values
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    /// Every value card of a keyword, in file order (case-insensitive).
    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Card> + 'a {
        self.cards
            .iter()
            .filter(move |c| c.has_value() && c.keyword.eq_ignore_ascii_case(key))
    }

    /// Integer value of a keyword (see [`Value::as_i64`]).
    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(Value::as_i64)
    }

    /// Real value of a keyword (see [`Value::as_f64`]).
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    /// String value of a keyword.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    /// Logical value of a keyword.
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(Value::as_bool)
    }

    /// `HISTORY` texts, in file order.
    pub fn history(&self) -> impl Iterator<Item = &str> {
        self.commentary("HISTORY")
    }

    /// `COMMENT` texts, in file order.
    pub fn comments(&self) -> impl Iterator<Item = &str> {
        self.commentary("COMMENT")
    }

    fn commentary<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.cards
            .iter()
            .filter(move |c| c.kind == CardKind::Commentary && c.keyword == key)
            .map(|c| c.comment.as_deref().unwrap_or(""))
    }

    /// Cards in file order (`END` last when the header was parsed).
    pub fn iter(&self) -> impl Iterator<Item = &Card> {
        self.cards.iter()
    }

    /// Cards in file order.
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    /// Sets a keyword: the first card of that keyword gets the new value
    /// (comment kept), or a card is added before `END`. Returns the previous
    /// value in the flat map.
    pub fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        let key = key.into();
        match self.cards.iter_mut().find(|c| c.has_value() && c.keyword == key) {
            Some(card) => {
                *card = Card::new(&key, value.clone(), card.comment.as_deref());
            }
            None => {
                let at = self
                    .cards
                    .iter()
                    .position(|c| c.kind == CardKind::End)
                    .unwrap_or(self.cards.len());
                self.cards.insert(at, Card::new(&key, value.clone(), None));
            }
        }
        self.values.insert(key, value)
    }

    /// Removes every value card of a keyword. Returns the previous value in
    /// the flat map.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.cards.retain(|c| !(c.has_value() && c.keyword == key));
        self.values.remove(key)
    }

    /// The flat keyword map: first value of each keyword, `HISTORY__<n>` /
    /// `COMMENT__<n>` for commentary text. This is the JS9 `header` object.
    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    /// The header's original 80-character lines, in file order, `END`
    /// included. They are not updated by [`Header::insert`] /
    /// [`Header::remove`]; [`Header::to_blocks`] renders the current cards.
    pub fn raw_cards(&self) -> &[String] {
        &self.raw
    }

    /// The current cards as FITS header blocks: lines concatenated, `END`
    /// added if missing, padded with blanks to a multiple of 2880 bytes.
    pub fn to_blocks(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity((self.cards.len() + 1) * 80);
        for card in &self.cards {
            for line in &card.raw {
                out.extend_from_slice(pad80(line).as_bytes());
            }
        }
        if !self.cards.iter().any(|c| c.kind == CardKind::End) {
            out.extend_from_slice(pad80("END").as_bytes());
        }
        let rem = out.len() % crate::FITS_BLOCK_SIZE;
        if rem != 0 {
            out.resize(out.len() + crate::FITS_BLOCK_SIZE - rem, b' ');
        }
        out
    }

    /// Number of keywords in the flat map.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the flat map is empty.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Whether a keyword fits in columns 1-8 with only `A-Z 0-9 - _`.
pub fn is_standard_keyword(key: &str) -> bool {
    key.len() <= 8
        && key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn pad80(line: &str) -> String {
    let mut s: String = line.chars().take(80).collect();
    while s.len() < 80 {
        s.push(' ');
    }
    s
}

fn synth_card(key: &str, value: &Value) -> Card {
    for prefix in ["HISTORY__", "COMMENT__"] {
        if let Some(n) = key.strip_prefix(prefix) {
            if n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() {
                let text = value.to_text();
                return Card::commentary(&prefix[..7], &text);
            }
        }
    }
    Card::new(key, value.clone(), None)
}

/// The flat map: first value of each keyword (undefined values left out),
/// commentary text of `HISTORY` / `COMMENT` under numbered keys.
fn flat_values(cards: &[Card]) -> BTreeMap<String, Value> {
    let mut values = BTreeMap::new();
    let (mut history, mut comment) = (0usize, 0usize);
    for card in cards {
        match card.kind {
            CardKind::Value | CardKind::Hierarch => {
                if let Some(v) = &card.value {
                    if *v != Value::Undefined && !values.contains_key(&card.keyword) {
                        values.insert(card.keyword.clone(), v.clone());
                    }
                }
            }
            CardKind::Commentary => {
                let text = card.comment.clone().unwrap_or_default();
                if card.keyword == "HISTORY" {
                    values.insert(format!("HISTORY__{}", history), Value::String(text));
                    history += 1;
                } else if card.keyword == "COMMENT" {
                    values.insert(format!("COMMENT__{}", comment), Value::String(text));
                    comment += 1;
                }
            }
            CardKind::End => {}
        }
    }
    values
}

// ---------------------------------------------------------------- parsing

/// Parses the cards of one header (`END` included, if present). Strict mode
/// rejects invalid keyword characters and non-ASCII bytes; compat mode
/// warns, and replaces non-ASCII bytes with `?`.
pub(crate) fn parse_cards(lines: &[&[u8]], hdu: usize, strict: bool) -> Result<(Vec<Card>, Vec<Warning>), Error> {
    let mut cards: Vec<Card> = Vec::with_capacity(lines.len());
    let mut warnings = Vec::new();
    // Index in `cards` of a value card whose string ends with `&`.
    let mut open: Option<usize> = None;
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let at = Some(hdu);

    for (n, bytes) in lines.iter().enumerate() {
        let line = ascii_line(bytes, hdu, n, strict, &mut warnings)?;
        let keyword_area = line.get(..8).unwrap_or(&line);

        if keyword_area == "END     " || (line.len() < 8 && line.trim_end() == "END") {
            cards.push(Card {
                keyword: "END".into(),
                kind: CardKind::End,
                value: None,
                comment: None,
                raw: vec![line],
            });
            break;
        }

        // CONTINUE piece of an open long string.
        if keyword_area == "CONTINUE" && line.get(8..10) != Some("= ") {
            let body = line.get(8..).unwrap_or("");
            if let (Some(i), Some((piece, comment))) = (open, quoted(body.trim_start())) {
                let card = &mut cards[i];
                if let Some(Value::String(s)) = &mut card.value {
                    let (joined, more) = join_piece(s, &piece);
                    *s = joined;
                    card.comment = comment;
                    card.raw.push(line);
                    open = if more { Some(i) } else { None };
                    if !more {
                        trim_string(card);
                    }
                    continue;
                }
            }
            warnings.push(Warning::new(
                "orphan_continue",
                at,
                format!("HDU {}: card {} is a CONTINUE card without a string to continue", hdu, n + 1),
            ));
            close(&mut cards, &mut open);
            cards.push(Card {
                keyword: "CONTINUE".into(),
                kind: CardKind::Commentary,
                value: None,
                comment: Some(body.trim().to_string()),
                raw: vec![line],
            });
            continue;
        }
        close(&mut cards, &mut open);

        let card = if line.starts_with("HIERARCH ") {
            match hierarch(&line) {
                Some(card) => card,
                None => commentary(&line),
            }
        } else {
            check_keyword(keyword_area.trim_end(), hdu, n, strict, &mut warnings)?;
            if line.get(8..10) == Some("= ") {
                let keyword = keyword_area.trim_end().to_string();
                let (value, comment) = parse_value(line.get(10..).unwrap_or(""));
                Card {
                    keyword,
                    kind: CardKind::Value,
                    value: Some(value),
                    comment,
                    raw: vec![line],
                }
            } else {
                commentary(&line)
            }
        };

        if card.has_value() {
            if let Some(first) = seen.get(&card.keyword) {
                warnings.push(Warning::new(
                    "duplicate_keyword",
                    at,
                    format!(
                        "HDU {}: {} appears again on card {} (first on card {}); the first value is used",
                        hdu,
                        card.keyword,
                        n + 1,
                        first + 1
                    ),
                ));
            } else {
                seen.insert(card.keyword.clone(), n);
            }
            if let Some(Value::String(s)) = &card.value {
                if s.trim_end().ends_with('&') {
                    open = Some(cards.len());
                }
            }
        }
        cards.push(card);
    }
    close(&mut cards, &mut open);
    Ok((cards, warnings))
}

/// No more `CONTINUE`: the open string keeps its `&` and gets trimmed.
fn close(cards: &mut [Card], open: &mut Option<usize>) {
    if let Some(i) = open.take() {
        trim_string(&mut cards[i]);
    }
}

fn trim_string(card: &mut Card) {
    if let Some(Value::String(s)) = &mut card.value {
        let t = s.trim_end().len();
        s.truncate(t);
    }
}

/// Appends a `CONTINUE` piece to a string ending with `&` (the `&` is
/// dropped, blanks before it kept). Returns the joined string and whether the
/// piece itself ends with `&`.
fn join_piece(current: &str, piece: &str) -> (String, bool) {
    let base = current.trim_end();
    let base = base.strip_suffix('&').unwrap_or(base);
    let mut joined = base.to_string();
    joined.push_str(piece);
    let more = piece.trim_end().ends_with('&');
    (joined, more)
}

/// The card as ASCII text (at most 80 characters).
fn ascii_line(bytes: &[u8], hdu: usize, n: usize, strict: bool, warnings: &mut Vec<Warning>) -> Result<String, Error> {
    let bytes = &bytes[..bytes.len().min(crate::FITS_CARD_SIZE)];
    if let Some(pos) = bytes.iter().position(|&b| !(0x20..=0x7e).contains(&b)) {
        let reason = format!(
            "card {} has a byte outside printable ASCII (0x{:02X} at column {})",
            n + 1,
            bytes[pos],
            pos + 1
        );
        if strict {
            return Err(Error::Fits { hdu, reason });
        }
        warnings.push(Warning::new("non_ascii_card", Some(hdu), format!("HDU {}: {}; replaced with '?'", hdu, reason)));
        return Ok(bytes
            .iter()
            .map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { '?' })
            .collect());
    }
    Ok(bytes.iter().map(|&b| b as char).collect())
}

fn check_keyword(keyword: &str, hdu: usize, n: usize, strict: bool, warnings: &mut Vec<Warning>) -> Result<(), Error> {
    if is_standard_keyword(keyword) {
        return Ok(());
    }
    let reason = format!(
        "card {}: keyword '{}' has characters outside A-Z 0-9 - _",
        n + 1,
        keyword
    );
    if strict {
        return Err(Error::Fits { hdu, reason });
    }
    warnings.push(Warning::new("invalid_keyword", Some(hdu), format!("HDU {}: {}", hdu, reason)));
    Ok(())
}

fn commentary(line: &str) -> Card {
    Card {
        keyword: line.get(..8).unwrap_or(line).trim_end().to_string(),
        kind: CardKind::Commentary,
        value: None,
        comment: Some(line.get(8..).unwrap_or("").trim().to_string()),
        raw: vec![line.to_string()],
    }
}

/// `HIERARCH ESO DET CHIP NAME = 'CCD-44' / comment`.
fn hierarch(line: &str) -> Option<Card> {
    let rest = &line[9..];
    let eq = rest.find('=')?;
    let keyword = rest[..eq].split_whitespace().collect::<Vec<_>>().join(" ");
    if keyword.is_empty() || keyword.contains('\'') {
        return None;
    }
    let (value, comment) = parse_value(&rest[eq + 1..]);
    Some(Card {
        keyword,
        kind: CardKind::Hierarch,
        value: Some(value),
        comment,
        raw: vec![line.to_string()],
    })
}

/// Value and comment of a value field (the text after `= `).
pub(crate) fn parse_value(field: &str) -> (Value, Option<String>) {
    let trimmed = field.trim_start();
    if trimmed.starts_with('\'') {
        return match quoted(trimmed) {
            Some((s, comment)) => (Value::String(s.trim_end().to_string()), comment),
            None => (Value::Undefined, None),
        };
    }
    let (text, comment) = match trimmed.find('/') {
        Some(pos) => (&trimmed[..pos], Some(trimmed[pos + 1..].trim().to_string())),
        None => (trimmed, None),
    };
    (parse_scalar(text.trim()), comment)
}

/// A quoted string at the start of `text` (`''` unescaped, an unterminated
/// string runs to the end of the card), and the comment after it. Trailing
/// blanks are kept: `CONTINUE` joining needs them.
fn quoted(text: &str) -> Option<(String, Option<String>)> {
    let mut chars = text.char_indices();
    if chars.next()?.1 != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut end = text.len();
    let mut chars = chars.peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\'' {
            if chars.peek().map(|&(_, c)| c) == Some('\'') {
                out.push('\'');
                chars.next();
                continue;
            }
            end = i + 1;
            break;
        }
        out.push(c);
    }
    let after = &text[end..];
    let comment = after.find('/').map(|p| after[p + 1..].trim().to_string());
    Some((out, comment))
}

fn parse_scalar(text: &str) -> Value {
    if text.is_empty() {
        return Value::Undefined;
    }
    match text {
        "T" => return Value::Bool(true),
        "F" => return Value::Bool(false),
        _ => {}
    }
    if let Ok(v) = text.parse::<i64>() {
        return Value::Int(v);
    }
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return Value::BigInt(text.strip_prefix('+').unwrap_or(text).to_string());
    }
    if let Some(v) = parse_real(text) {
        return Value::Float(v);
    }
    if let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        let mut parts = inner.split(',');
        if let (Some(re), Some(im), None) = (parts.next(), parts.next(), parts.next()) {
            if let (Some(re), Some(im)) = (parse_real(re.trim()), parse_real(im.trim())) {
                return Value::Complex(re, im);
            }
        }
    }
    // Not a FITS value; kept as text, as fixi always did.
    Value::String(text.to_string())
}

fn parse_real(text: &str) -> Option<f64> {
    if let Ok(v) = text.parse::<i64>() {
        return Some(v as f64);
    }
    text.replace(['D', 'd'], "E").parse::<f64>().ok()
}

// ------------------------------------------------------------- formatting

/// The 80-character line(s) of a value card in fixed format.
fn format_card(keyword: &str, value: &Value, comment: Option<&str>, hierarch: bool) -> Vec<String> {
    let prefix = if hierarch {
        format!("HIERARCH {} = ", keyword)
    } else {
        format!("{:<8}= ", keyword)
    };
    let comment = comment.filter(|c| !c.is_empty());
    let text = match value {
        Value::String(s) => return format_string(&prefix, s, comment),
        Value::Bool(v) => (if *v { "T" } else { "F" }).to_string(),
        Value::Int(v) => v.to_string(),
        Value::BigInt(v) => v.clone(),
        Value::Float(v) => format_real(*v),
        Value::Complex(re, im) => format!("({}, {})", format_real(*re), format_real(*im)),
        Value::Undefined => String::new(),
    };
    let mut line = if hierarch || text.len() > 20 {
        format!("{}{}", prefix, text)
    } else {
        format!("{}{:>20}", prefix, text)
    };
    if let Some(c) = comment {
        line.push_str(" / ");
        line.push_str(c);
    }
    vec![pad80(&line)]
}

/// Shortest text that reads back as the same `f64`, with a `.` or `E`.
pub(crate) fn format_real(v: f64) -> String {
    if !v.is_finite() {
        return format!("{}", v).to_ascii_uppercase();
    }
    let s = format!("{:?}", v).replace('e', "E");
    match s.find('E') {
        Some(e) if !s[..e].contains('.') => format!("{}.0{}", &s[..e], &s[e..]),
        _ => s,
    }
}

/// A string value, split over `CONTINUE` cards when it does not fit.
fn format_string(prefix: &str, s: &str, comment: Option<&str>) -> Vec<String> {
    let escaped: Vec<String> = s.chars().map(|c| if c == '\'' { "''".into() } else { c.to_string() }).collect();
    let fits_one = prefix.len() + 2 + escaped.iter().map(String::len).sum::<usize>().max(8) <= 80;
    if fits_one {
        let body: String = escaped.concat();
        let mut line = format!("{}'{:<8}'", prefix, body);
        if let Some(c) = comment {
            if line.len() + 3 < 80 {
                line.push_str(" / ");
                line.push_str(c);
            }
        }
        return vec![pad80(&line)];
    }
    let mut lines = Vec::new();
    let mut units = escaped.iter().peekable();
    let mut head = prefix.to_string();
    loop {
        // Room for the quotes and the '&'.
        let room = 80 - head.len() - 3;
        let mut chunk = String::new();
        while let Some(u) = units.peek() {
            if chunk.len() + u.len() > room {
                break;
            }
            chunk.push_str(u);
            units.next();
        }
        if units.peek().is_some() {
            lines.push(pad80(&format!("{}'{}&'", head, chunk)));
            head = "CONTINUE  ".to_string();
        } else {
            let mut line = format!("{}'{}'", head, chunk);
            if let Some(c) = comment {
                if line.len() + 3 < 80 {
                    line.push_str(" / ");
                    line.push_str(c);
                }
            }
            lines.push(pad80(&line));
            break;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lines: &[&str], strict: bool) -> Result<(Vec<Card>, Vec<Warning>), Error> {
        let padded: Vec<String> = lines.iter().map(|l| pad80(l)).collect();
        let bytes: Vec<&[u8]> = padded.iter().map(|l| l.as_bytes()).collect();
        parse_cards(&bytes, 0, strict)
    }

    fn header(lines: &[&str]) -> Header {
        let (cards, _) = parse(lines, true).unwrap();
        Header::from_cards(cards, lines.iter().map(|l| pad80(l)).collect())
    }

    #[test]
    fn values_of_every_type() {
        let h = header(&[
            "SIMPLE  =                    T / conforms",
            "BITPIX  =                   16",
            "BZERO   =  9223372036854775808",
            "BSCALE  =               1.5D-2 / Fortran exponent",
            "NEG     =                -1E+3",
            "CPLX    = (1.5, -2.0)          / complex",
            "ICPLX   =             (3, 4)",
            "UNDEF   =                      / nothing",
            "UNDEF2  =",
            "FREE    =   42",
            "PLUS    = +7",
            "END",
        ]);
        assert_eq!(h.get("SIMPLE"), Some(&Value::Bool(true)));
        assert_eq!(h.get("BITPIX"), Some(&Value::Int(16)));
        assert_eq!(h.get("BZERO"), Some(&Value::BigInt("9223372036854775808".into())));
        assert_eq!(h.get_f64("BZERO"), Some(9223372036854775808.0));
        assert_eq!(h.get("BSCALE"), Some(&Value::Float(0.015)));
        assert_eq!(h.get("NEG"), Some(&Value::Float(-1000.0)));
        assert_eq!(h.get("CPLX"), Some(&Value::Complex(1.5, -2.0)));
        assert_eq!(h.get("ICPLX"), Some(&Value::Complex(3.0, 4.0)));
        assert_eq!(h.get("UNDEF"), None);
        assert_eq!(h.get_all("UNDEF").next().unwrap().value, Some(Value::Undefined));
        assert_eq!(h.get_all("UNDEF").next().unwrap().comment.as_deref(), Some("nothing"));
        assert_eq!(h.get_all("UNDEF2").next().unwrap().value, Some(Value::Undefined));
        assert_eq!(h.get("FREE"), Some(&Value::Int(42)));
        assert_eq!(h.get("PLUS"), Some(&Value::Int(7)));
        assert_eq!(h.cards()[0].comment.as_deref(), Some("conforms"));
        assert_eq!(h.cards().last().unwrap().kind, CardKind::End);
    }

    #[test]
    fn strings_with_quotes_and_slashes() {
        let h = header(&[
            "OBJECT  = 'O''Brien / field' / the target",
            "EMPTY   = ''",
            "BLANKS  = '        '",
            "SPACED  = '  lead  '",
            "UNTERM  = 'no end",
            "END",
        ]);
        assert_eq!(h.get_str("OBJECT"), Some("O'Brien / field"));
        assert_eq!(h.get_all("OBJECT").next().unwrap().comment.as_deref(), Some("the target"));
        assert_eq!(h.get_str("EMPTY"), Some(""));
        assert_eq!(h.get_str("BLANKS"), Some(""));
        assert_eq!(h.get_str("SPACED"), Some("  lead"));
        assert_eq!(h.get_str("UNTERM"), Some("no end"));
    }

    #[test]
    fn continue_over_three_cards() {
        let h = header(&[
            "LONGSTRN= 'OGIP 1.0'",
            "LONG    = 'first part, &'",
            "CONTINUE  'second ''quoted'' part &'",
            "CONTINUE  'and the end' / last comment",
            "NEXT    = 1",
            "END",
        ]);
        assert_eq!(h.get_str("LONG"), Some("first part, second 'quoted' part and the end"));
        let card = h.get_all("LONG").next().unwrap();
        assert_eq!(card.raw.len(), 3);
        assert_eq!(card.comment.as_deref(), Some("last comment"));
        assert_eq!(h.get("NEXT"), Some(&Value::Int(1)));
        assert_eq!(h.cards().len(), 4);
    }

    #[test]
    fn continue_without_open_string_is_commentary() {
        let (cards, warnings) = parse(&["A       = 'done'", "CONTINUE  'stray'", "END"], true).unwrap();
        assert_eq!(cards[1].kind, CardKind::Commentary);
        assert_eq!(warnings[0].code, "orphan_continue");
        // An `&` string with no CONTINUE keeps its `&`.
        let h = header(&["A       = 'open &'", "B       = 2", "END"]);
        assert_eq!(h.get_str("A"), Some("open &"));
    }

    #[test]
    fn hierarch_keywords() {
        let h = header(&[
            "HIERARCH ESO DET CHIP NAME = 'CCD-44' / chip",
            "HIERARCH ESO  TEL   AIRM START=1.234",
            "HIERARCH ESO DET WIN1 BINX = 2",
            "HIERARCH no value here",
            "END",
        ]);
        assert_eq!(h.get_str("ESO DET CHIP NAME"), Some("CCD-44"));
        assert_eq!(h.get_f64("ESO TEL AIRM START"), Some(1.234));
        assert_eq!(h.get_i64("eso det win1 binx"), Some(2));
        assert_eq!(h.cards()[0].kind, CardKind::Hierarch);
        assert_eq!(h.cards()[0].comment.as_deref(), Some("chip"));
        assert_eq!(h.cards()[3].kind, CardKind::Commentary);
    }

    #[test]
    fn duplicates_keep_the_first_value_and_warn() {
        let (cards, warnings) = parse(&["EXPTIME = 10", "EXPTIME = 20", "END"], true).unwrap();
        let h = Header::from_cards(cards, Vec::new());
        assert_eq!(h.get("EXPTIME"), Some(&Value::Int(10)));
        assert_eq!(h.get_all("EXPTIME").count(), 2);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "duplicate_keyword");
    }

    #[test]
    fn commentary_cards() {
        let h = header(&[
            "HISTORY   first step",
            "COMMENT a remark",
            "",
            "HISTORY second step",
            "NOVALUE  no indicator",
            "END",
        ]);
        assert_eq!(h.history().collect::<Vec<_>>(), ["first step", "second step"]);
        assert_eq!(h.comments().collect::<Vec<_>>(), ["a remark"]);
        assert_eq!(h.get_str("HISTORY__1"), Some("second step"));
        assert_eq!(h.cards()[2].keyword, "");
        assert_eq!(h.cards()[4].kind, CardKind::Commentary);
        assert_eq!(h.get("NOVALUE"), None);
    }

    #[test]
    fn invalid_keywords_and_bytes() {
        let err = parse(&["bad_kw  = 1", "END"], true).unwrap_err();
        assert!(err.to_string().contains("bad_kw"), "{}", err);
        let (cards, warnings) = parse(&["bad_kw  = 1", "END"], false).unwrap();
        assert_eq!(cards[0].value, Some(Value::Int(1)));
        assert_eq!(warnings[0].code, "invalid_keyword");

        let mut line = pad80("OBJECT  = 'caf\u{e9}'").into_bytes();
        line.truncate(80);
        let latin: Vec<u8> = line.iter().map(|&b| if b == 0xC3 { 0xE9 } else { b }).collect();
        let end = pad80("END");
        assert!(parse_cards(&[&latin, end.as_bytes()], 0, true).is_err());
        let (cards, warnings) = parse_cards(&[&latin, end.as_bytes()], 0, false).unwrap();
        assert_eq!(warnings[0].code, "non_ascii_card");
        assert!(cards[0].raw[0].is_ascii());
    }

    #[test]
    fn formatted_cards_parse_back() {
        let values = [
            ("A", Value::Bool(true)),
            ("B", Value::Int(-42)),
            ("C", Value::Float(1e-20)),
            ("D", Value::Float(0.1)),
            ("E", Value::Float(3.0)),
            ("F", Value::BigInt("9223372036854775808".into())),
            ("G", Value::Complex(1.5, -2.0)),
            ("H", Value::String("it's".into())),
            ("I", Value::String("x".repeat(200) + "'q'" + &"y".repeat(100))),
            ("J", Value::Undefined),
            ("ESO DET CHIP NAME", Value::String("CCD-44".into())),
        ];
        for (k, v) in values {
            let card = Card::new(k, v.clone(), Some("note"));
            for line in &card.raw {
                assert_eq!(line.len(), 80, "{:?}", line);
            }
            let bytes: Vec<&[u8]> = card.raw.iter().map(|l| l.as_bytes()).collect();
            let (parsed, w) = parse_cards(&bytes, 0, true).unwrap();
            assert!(w.is_empty(), "{:?}", w);
            assert_eq!(parsed.len(), 1, "{:?}", card.raw);
            assert_eq!(parsed[0].keyword, k);
            assert_eq!(parsed[0].value, Some(v), "{:?}", card.raw);
        }
        assert!(Card::new("I", Value::String("z".repeat(300)), None).raw.len() >= 4);
    }

    #[test]
    fn insert_and_remove_keep_cards_and_map_in_step() {
        let mut h = header(&["SIMPLE  =                    T", "BITPIX  =   16 / bits", "BZERO   = 32768", "END"]);
        h.insert("BITPIX", Value::Int(-32));
        h.insert("FIXI_ORIG_BITPIX", Value::Int(16));
        h.remove("BZERO");
        assert_eq!(h.get("BITPIX"), Some(&Value::Int(-32)));
        assert_eq!(h.cards()[1].comment.as_deref(), Some("bits"));
        assert_eq!(h.cards()[2].keyword, "FIXI_ORIG_BITPIX");
        assert_eq!(h.cards()[2].kind, CardKind::Hierarch);
        assert_eq!(h.cards().last().unwrap().kind, CardKind::End);
        assert_eq!(h.get("BZERO"), None);
        // The file's lines are left alone.
        assert!(h.raw_cards()[1].contains("16"));
        let blocks = h.to_blocks();
        assert_eq!(blocks.len(), 2880);
    }
}
