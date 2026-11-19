//! Writing FITS (spec 8): a primary HDU (empty or an image) followed by any
//! number of image extensions, with full control of the headers.
//!
//! ```
//! use fixi::{FitsWriter, Header, PixelData, Value, WriteImageOptions};
//! let mut header = Header::default();
//! header.insert("OBJECT", Value::String("M57".into()));
//! let mut writer = FitsWriter::new();
//! let options = WriteImageOptions { shape: Some(vec![3, 2]), ..Default::default() };
//! writer.add_image(&header, &PixelData::U16(vec![1, 2, 3, 4, 5, 65535]), &options)?;
//! let bytes = writer.finish()?;
//! assert_eq!(bytes.len(), 2 * 2880);
//! # Ok::<(), fixi::Error>(())
//! ```

use crate::error::{Error, Warning};
use crate::fits::checksum;
use crate::header::{Card, CardKind, Header, Value};
use crate::image::PixelData;
use crate::{FITS_BLOCK_SIZE, FITS_CARD_SIZE, VALID_BITPIX};

/// How [`FitsWriter::add_image`] encodes an image.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteImageOptions {
    /// `BITPIX` to write. Default: the type of the data (`U16` is
    /// `BITPIX = 16` with `BZERO = 32768`, `F32` is -32, ...). Another value
    /// converts the physical values (64-bit integers through `f64`).
    pub bitpix: Option<i32>,
    /// `(BZERO, BSCALE)` of an integer `BITPIX`. Data converted to that
    /// `BITPIX` (floats, or integers of another type) are physical values:
    /// stored = round((value - BZERO) / BSCALE), half away from zero, as
    /// cfitsio; out-of-range values are an error. Integer data written with
    /// their own `BITPIX` are stored values: the scaling is only declared
    /// (how a [`crate::OutputType::Native`] read is written back).
    pub scaling: Option<(f64, f64)>,
    /// Undefined pixels (`BLANK`). Integer data written with their own
    /// `BITPIX`: the value in the data that marks them, a value of the data's
    /// type (for `U16`, 0 is stored as -32768; as
    /// [`crate::Scaling::blank`] reports it), only declared. Data converted
    /// to an integer `BITPIX`: the stored value NaN pixels get (required if
    /// there are any).
    pub blank: Option<i64>,
    /// Write `CHECKSUM` / `DATASUM` (default `true`).
    pub checksum: bool,
    /// `NAXIS1..n` (axis 1 fastest). Default: the header's `NAXISn` if they
    /// match the number of pixels, otherwise one axis.
    pub shape: Option<Vec<usize>>,
}

impl Default for WriteImageOptions {
    fn default() -> Self {
        Self {
            bitpix: None,
            scaling: None,
            blank: None,
            checksum: true,
            shape: None,
        }
    }
}

/// Builds a FITS file in memory.
///
/// The writer owns the structural keywords (`SIMPLE` / `XTENSION`,
/// `BITPIX`, `NAXIS`, `NAXISn`, `EXTEND`, `PCOUNT`, `GCOUNT`), the encoding
/// keywords (`BZERO`, `BSCALE`, `BLANK`) and `CHECKSUM` / `DATASUM`: copies
/// in the given headers are dropped (with a warning when `BITPIX` or the
/// axes disagree with the data). Every other card is written as it is, in
/// order; cards without valid 80-character lines are formatted anew.
#[derive(Debug, Default)]
pub struct FitsWriter {
    out: Vec<u8>,
    hdus: usize,
    warnings: Vec<Warning>,
}

/// What the data encoding contributes to the header.
struct Encoded {
    bitpix: i32,
    bzero: Option<Value>,
    bscale: Option<Value>,
    blank: Option<i64>,
    bytes: Vec<u8>,
}

impl FitsWriter {
    /// An empty file.
    pub fn new() -> Self {
        Self::default()
    }

    /// Warnings so far (replaced structural keywords).
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// A primary HDU without data (`NAXIS = 0`), to be followed by image
    /// extensions. Must come first.
    pub fn add_empty_primary(&mut self, header: &Header) -> Result<(), Error> {
        if self.hdus > 0 {
            return Err(Error::InvalidArgument("the primary HDU is already written".into()));
        }
        let encoded = Encoded {
            bitpix: 8,
            bzero: None,
            bscale: None,
            blank: None,
            bytes: Vec::new(),
        };
        self.push(header, encoded, &[], true)
    }

    /// An image: the primary HDU if nothing was written yet, an `IMAGE`
    /// extension otherwise.
    pub fn add_image(&mut self, header: &Header, data: &PixelData, options: &WriteImageOptions) -> Result<(), Error> {
        let shape = resolve_shape(header, data.len(), options.shape.as_deref())?;
        let encoded = encode(data, options)?;
        self.push(header, encoded, &shape, options.checksum)
    }

    /// The file.
    pub fn finish(self) -> Result<Vec<u8>, Error> {
        if self.hdus == 0 {
            return Err(Error::InvalidArgument("no HDU to write".into()));
        }
        Ok(self.out)
    }

    fn push(&mut self, user: &Header, encoded: Encoded, shape: &[usize], with_checksum: bool) -> Result<(), Error> {
        let index = self.hdus;
        let primary = index == 0;
        let mut cards: Vec<Card> = Vec::new();
        if primary {
            cards.push(Card::new("SIMPLE", Value::Bool(true), Some("conforms to FITS standard")));
        } else {
            cards.push(Card::new("XTENSION", Value::String("IMAGE".into()), Some("image extension")));
        }
        cards.push(Card::new("BITPIX", Value::Int(encoded.bitpix as i64), Some(bitpix_comment(encoded.bitpix))));
        cards.push(Card::new("NAXIS", Value::Int(shape.len() as i64), Some("number of axes")));
        for (i, n) in shape.iter().enumerate() {
            cards.push(Card::new(&format!("NAXIS{}", i + 1), Value::Int(*n as i64), None));
        }
        if primary {
            cards.push(Card::new("EXTEND", Value::Bool(true), Some("extensions may follow")));
        } else {
            cards.push(Card::new("PCOUNT", Value::Int(0), None));
            cards.push(Card::new("GCOUNT", Value::Int(1), None));
        }
        if let Some(v) = encoded.bzero {
            cards.push(Card::new("BZERO", v, Some("physical = BZERO + BSCALE * stored")));
        }
        if let Some(v) = encoded.bscale {
            cards.push(Card::new("BSCALE", v, None));
        }
        if let Some(b) = encoded.blank {
            cards.push(Card::new("BLANK", Value::Int(b), Some("stored value of undefined pixels")));
        }

        self.check_conflicts(user, index, encoded.bitpix, shape);
        let user_start = cards.len();
        let mut replaced = Vec::new();
        for card in user.iter() {
            if card.kind == CardKind::End || (card.has_value() && is_owned(&card.keyword)) {
                continue;
            }
            for c in normalised(card) {
                let (c, changed) = ascii_only(c);
                if changed {
                    replaced.push(c.keyword.clone());
                }
                cards.push(c);
            }
        }
        // CONTINUE cards: declare the convention, as cfitsio does.
        let continued = cards[user_start..].iter().any(|c| c.raw.len() > 1);
        if continued && !cards.iter().any(|c| c.has_value() && c.keyword == "LONGSTRN") {
            cards.insert(
                user_start,
                Card::new(
                    "LONGSTRN",
                    Value::String("OGIP 1.0".into()),
                    Some("The OGIP long string convention may be used"),
                ),
            );
        }
        if !replaced.is_empty() {
            self.warnings.push(Warning::new(
                "non_ascii_replaced",
                Some(index),
                format!(
                    "HDU {}: characters outside printable ASCII replaced with '?' in {}",
                    index,
                    replaced.join(", ")
                ),
            ));
        }

        let mut lines: Vec<String> = cards.into_iter().flat_map(|c| c.raw).collect();
        let mut checksum_line = None;
        let mut data = encoded.bytes;
        data.resize(padded(data.len()), 0);
        if with_checksum {
            let dsum = checksum::sum32(&data, 0);
            lines.extend(
                Card::new("DATASUM", Value::String(dsum.to_string()), Some("data unit checksum")).raw,
            );
            checksum_line = Some(lines.len());
            lines.extend(
                Card::new("CHECKSUM", Value::String("0".repeat(16)), Some("HDU checksum")).raw,
            );
        }
        lines.push(format!("{:<80}", "END"));
        let mut head: Vec<u8> = lines.concat().into_bytes();
        head.resize(padded(head.len()), b' ');
        if let Some(line) = checksum_line {
            let dsum = checksum::sum32(&data, 0);
            let code = checksum::encode(!checksum::sum32(&head, dsum));
            let at = line * FITS_CARD_SIZE + 11;
            head[at..at + 16].copy_from_slice(code.as_bytes());
        }
        self.out.extend_from_slice(&head);
        self.out.extend_from_slice(&data);
        self.hdus += 1;
        Ok(())
    }

    fn check_conflicts(&mut self, user: &Header, index: usize, bitpix: i32, shape: &[usize]) {
        let mut conflicts = Vec::new();
        if let Some(b) = user.get_i64("BITPIX") {
            if b != bitpix as i64 {
                conflicts.push(format!("BITPIX {} -> {}", b, bitpix));
            }
        }
        if let Some(n) = user.get_i64("NAXIS") {
            if n != shape.len() as i64 {
                conflicts.push(format!("NAXIS {} -> {}", n, shape.len()));
            }
            for (i, axis) in shape.iter().enumerate() {
                let key = format!("NAXIS{}", i + 1);
                if let Some(v) = user.get_i64(&key) {
                    if v != *axis as i64 {
                        conflicts.push(format!("{} {} -> {}", key, v, axis));
                    }
                }
            }
        }
        if !conflicts.is_empty() {
            self.warnings.push(Warning::new(
                "structural_keyword_replaced",
                Some(index),
                format!(
                    "HDU {}: header keywords replaced to match the data: {}",
                    index,
                    conflicts.join(", ")
                ),
            ));
        }
    }
}

fn bitpix_comment(bitpix: i32) -> &'static str {
    match bitpix {
        8 => "8-bit unsigned integers",
        16 => "16-bit integers",
        32 => "32-bit integers",
        64 => "64-bit integers",
        -32 => "32-bit IEEE floats",
        _ => "64-bit IEEE floats",
    }
}

/// Keywords the writer sets itself.
fn is_owned(key: &str) -> bool {
    const OWNED: [&str; 12] = [
        "SIMPLE", "XTENSION", "BITPIX", "NAXIS", "EXTEND", "PCOUNT", "GCOUNT", "BZERO", "BSCALE", "BLANK", "CHECKSUM",
        "DATASUM",
    ];
    OWNED.contains(&key)
        || key
            .strip_prefix("NAXIS")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn padded(len: usize) -> usize {
    len.div_ceil(FITS_BLOCK_SIZE) * FITS_BLOCK_SIZE
}

/// The card as it will be written: its own lines when they are valid FITS
/// lines, otherwise formatted anew (commentary text over 72 characters is
/// split over several cards).
fn normalised(card: &Card) -> Vec<Card> {
    let valid = !card.raw.is_empty()
        && card
            .raw
            .iter()
            .all(|l| l.len() == FITS_CARD_SIZE && l.bytes().all(|b| (0x20..=0x7e).contains(&b)));
    if valid {
        return vec![card.clone()];
    }
    match (&card.kind, &card.value) {
        (CardKind::Value | CardKind::Hierarch, Some(v)) => {
            vec![Card::new(&card.keyword, v.clone(), card.comment.as_deref())]
        }
        _ => {
            let text: Vec<char> = card.comment.as_deref().unwrap_or("").chars().collect();
            if text.is_empty() {
                return vec![Card::commentary(&card.keyword, "")];
            }
            text.chunks(72)
                .map(|c| Card::commentary(&card.keyword, &c.iter().collect::<String>()))
                .collect()
        }
    }
}

/// FITS headers are printable ASCII: other characters become `?`.
fn ascii_only(card: Card) -> (Card, bool) {
    if card.raw.iter().all(|l| l.bytes().all(|b| (0x20..=0x7e).contains(&b))) {
        return (card, false);
    }
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
            .collect()
    };
    let keyword = clean(&card.keyword);
    let comment = card.comment.as_deref().map(clean);
    let fixed = match card.value {
        Some(Value::String(v)) if card.has_value() => Card::new(&keyword, Value::String(clean(&v)), comment.as_deref()),
        Some(v) if card.has_value() => Card::new(&keyword, v, comment.as_deref()),
        _ => Card::commentary(&keyword, comment.as_deref().unwrap_or("")),
    };
    (fixed, true)
}

fn resolve_shape(header: &Header, len: usize, given: Option<&[usize]>) -> Result<Vec<usize>, Error> {
    if let Some(shape) = given {
        let n = shape.iter().try_fold(1usize, |a, &b| a.checked_mul(b));
        if shape.is_empty() || shape.len() > 999 || n != Some(len) {
            return Err(Error::InvalidArgument(format!(
                "shape {:?} does not hold {} pixels",
                shape, len
            )));
        }
        return Ok(shape.to_vec());
    }
    if let Some(naxis) = header.get_i64("NAXIS").filter(|n| (1..=999).contains(n)) {
        let axes: Option<Vec<usize>> = (1..=naxis)
            .map(|i| header.get_i64(&format!("NAXIS{}", i)).and_then(|v| usize::try_from(v).ok()))
            .collect();
        if let Some(axes) = axes {
            if axes.iter().try_fold(1usize, |a, &b| a.checked_mul(b)) == Some(len) {
                return Ok(axes);
            }
        }
    }
    Ok(vec![len])
}

fn number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        Value::Int(v as i64)
    } else {
        Value::Float(v)
    }
}

fn natural_bitpix(data: &PixelData) -> i32 {
    match data {
        PixelData::U8(_) | PixelData::I8(_) => 8,
        PixelData::I16(_) | PixelData::U16(_) => 16,
        PixelData::I32(_) | PixelData::U32(_) => 32,
        PixelData::I64(_) | PixelData::U64(_) => 64,
        PixelData::F32(_) => -32,
        PixelData::F64(_) => -64,
    }
}

fn stored_range(bitpix: i32) -> (i64, i64) {
    match bitpix {
        8 => (0, u8::MAX as i64),
        16 => (i16::MIN as i64, i16::MAX as i64),
        32 => (i32::MIN as i64, i32::MAX as i64),
        _ => (i64::MIN, i64::MAX),
    }
}

fn encode(data: &PixelData, options: &WriteImageOptions) -> Result<Encoded, Error> {
    let natural = natural_bitpix(data);
    let bitpix = options.bitpix.unwrap_or(natural);
    if !VALID_BITPIX.contains(&bitpix) {
        return Err(Error::InvalidArgument(format!("invalid BITPIX {}", bitpix)));
    }
    if bitpix < 0 {
        if options.scaling.is_some() {
            return Err(Error::InvalidArgument("scaling applies to integer BITPIX only".into()));
        }
        if options.blank.is_some() {
            return Err(Error::InvalidArgument(
                "BLANK applies to integer BITPIX only (floats store NaN)".into(),
            ));
        }
    }
    if bitpix != natural || (bitpix < 0 && options.scaling.is_some()) {
        if let Some(b) = options.blank {
            let (lo, hi) = stored_range(bitpix);
            if b < lo || b > hi {
                return Err(Error::InvalidArgument(format!("BLANK {} is outside BITPIX {}", b, bitpix)));
            }
        }
        return encode_converted(data, bitpix, options);
    }
    let blank = match options.blank {
        Some(b) => Some(stored_blank(data, b).ok_or_else(|| {
            Error::InvalidArgument(format!("BLANK {} is not a {} value", b, data.dtype()))
        })?),
        None => None,
    };
    let mut encoded = encode_natural(data, blank);
    if let Some((zero, scale)) = options.scaling.filter(|&s| s != (0.0, 1.0)) {
        if encoded.bzero.is_some() {
            return Err(Error::InvalidArgument(format!(
                "{} data already use BZERO for their offset; write them as f64 with a scaling instead",
                data.dtype()
            )));
        }
        if scale == 0.0 || !scale.is_finite() || !zero.is_finite() {
            return Err(Error::InvalidArgument(format!("unusable scaling ({}, {})", zero, scale)));
        }
        encoded.bzero = Some(number(zero));
        encoded.bscale = Some(number(scale));
    }
    Ok(encoded)
}

/// The stored integer of a value of the data's own type.
fn stored_blank(data: &PixelData, b: i64) -> Option<i64> {
    let fits = |lo: i64, hi: i64| (lo..=hi).contains(&b);
    match data {
        PixelData::U8(_) => fits(0, 255).then_some(b),
        PixelData::I8(_) => fits(-128, 127).then_some(b + 128),
        PixelData::I16(_) => fits(i16::MIN as i64, i16::MAX as i64).then_some(b),
        PixelData::U16(_) => fits(0, u16::MAX as i64).then_some(b - 32768),
        PixelData::I32(_) => fits(i32::MIN as i64, i32::MAX as i64).then_some(b),
        PixelData::U32(_) => fits(0, u32::MAX as i64).then_some(b - (1 << 31)),
        PixelData::I64(_) => Some(b),
        // An i64 holds the u64 values up to 2^63 - 1.
        PixelData::U64(_) => (b >= 0).then_some(b ^ i64::MIN),
        PixelData::F32(_) | PixelData::F64(_) => None,
    }
}

/// Written as stored: the type's own `BITPIX`, unsigned offsets as `BZERO`.
fn encode_natural(data: &PixelData, blank: Option<i64>) -> Encoded {
    fn be<T, const N: usize>(v: &[T], f: impl Fn(&T) -> [u8; N]) -> Vec<u8> {
        let mut out = Vec::with_capacity(v.len() * N);
        for x in v {
            out.extend_from_slice(&f(x));
        }
        out
    }
    let (bzero, bytes) = match data {
        PixelData::U8(v) => (None, v.clone()),
        PixelData::I8(v) => (Some(Value::Int(-128)), v.iter().map(|&x| (x as u8) ^ 0x80).collect()),
        PixelData::I16(v) => (None, be(v, |x| x.to_be_bytes())),
        PixelData::U16(v) => (Some(Value::Int(32768)), be(v, |x| (x ^ 0x8000).to_be_bytes())),
        PixelData::I32(v) => (None, be(v, |x| x.to_be_bytes())),
        PixelData::U32(v) => (Some(Value::Int(2147483648)), be(v, |x| (x ^ 0x8000_0000).to_be_bytes())),
        PixelData::I64(v) => (None, be(v, |x| x.to_be_bytes())),
        PixelData::U64(v) => (
            Some(Value::BigInt("9223372036854775808".into())),
            be(v, |x| (x ^ (1 << 63)).to_be_bytes()),
        ),
        PixelData::F32(v) => (None, be(v, |x| x.to_be_bytes())),
        PixelData::F64(v) => (None, be(v, |x| x.to_be_bytes())),
    };
    let bitpix = natural_bitpix(data);
    Encoded {
        bitpix,
        bscale: bzero.as_ref().map(|_| Value::Int(1)),
        bzero,
        blank: if bitpix > 0 { blank } else { None },
        bytes,
    }
}

/// Physical values, converted to another `BITPIX`.
fn encode_converted(data: &PixelData, bitpix: i32, options: &WriteImageOptions) -> Result<Encoded, Error> {
    let values: Box<dyn Iterator<Item = f64>> = match data {
        PixelData::U8(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::I8(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::I16(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::U16(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::I32(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::U32(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::I64(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::U64(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::F32(v) => Box::new(v.iter().map(|&x| x as f64)),
        PixelData::F64(v) => Box::new(v.iter().copied()),
    };
    let size = (bitpix.unsigned_abs() / 8) as usize;
    let mut bytes = Vec::with_capacity(data.len() * size);
    match bitpix {
        -32 => values.for_each(|v| bytes.extend_from_slice(&(v as f32).to_be_bytes())),
        -64 => values.for_each(|v| bytes.extend_from_slice(&v.to_be_bytes())),
        _ => {
            let (zero, scale) = options.scaling.unwrap_or((0.0, 1.0));
            if scale == 0.0 || !scale.is_finite() || !zero.is_finite() {
                return Err(Error::InvalidArgument(format!("unusable scaling ({}, {})", zero, scale)));
            }
            let (lo, hi) = stored_range(bitpix);
            for (i, v) in values.enumerate() {
                let stored = if v.is_nan() {
                    options.blank.ok_or_else(|| {
                        Error::InvalidArgument(format!(
                            "pixel {} is NaN: writing to BITPIX {} needs a BLANK value",
                            i, bitpix
                        ))
                    })?
                } else {
                    let s = ((v - zero) / scale).round();
                    // `as` saturates; compare in f64 first (i64::MAX is not an f64).
                    if !(s >= lo as f64 && s < (hi as f64) + 1.0) {
                        return Err(Error::InvalidArgument(format!(
                            "pixel {} = {} does not fit BITPIX {} with BZERO {} / BSCALE {}",
                            i, v, bitpix, zero, scale
                        )));
                    }
                    s as i64
                };
                match bitpix {
                    8 => bytes.push(stored as u8),
                    16 => bytes.extend_from_slice(&(stored as i16).to_be_bytes()),
                    32 => bytes.extend_from_slice(&(stored as i32).to_be_bytes()),
                    _ => bytes.extend_from_slice(&stored.to_be_bytes()),
                }
            }
        }
    }
    let (bzero, bscale) = match options.scaling {
        Some((z, s)) if bitpix > 0 && (z, s) != (0.0, 1.0) => (Some(number(z)), Some(number(s))),
        _ => (None, None),
    };
    Ok(Encoded {
        bitpix,
        bzero,
        bscale,
        blank: if bitpix > 0 { options.blank } else { None },
        bytes,
    })
}
