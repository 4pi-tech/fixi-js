//! FITS tables (spec 5): binary (`BINTABLE`) and ASCII (`TABLE`)
//! extensions, typed column reads, event binning, row filters, and rows
//! selected and sorted.

pub(crate) mod bin;
pub(crate) mod filter;
pub(crate) mod select;

use std::collections::BTreeMap;
use std::ops::Range;

use crate::error::{Error, Warning};
use crate::fits::heap::{self, TForm};
use crate::fits::ParsedHdu;
use crate::header::{Header, Value};

pub use bin::{bin_events, BinOptions, BinnedImage};
pub use filter::Filter;
pub use select::{select_rows, SelectOptions};

/// Whether a table is binary or ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum TableKind {
    /// `BINTABLE` (also the old `A3DTABLE` / `3DTABLE` names).
    Binary,
    /// `TABLE`.
    Ascii,
}

/// One column, as the header describes it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ColumnInfo {
    /// `TTYPEn` (`COLn` when absent).
    pub name: String,
    /// Field number n, from 1.
    pub index: usize,
    /// `TFORMn` as written.
    pub tform: String,
    /// Type code: `L X B I J K A E D C M P Q` (binary), `A I F E D` (ASCII).
    pub code: char,
    /// Element type of a `P` / `Q` (variable-length) column.
    pub element: Option<char>,
    /// Elements per row (characters for `A`, bits for `X`).
    pub repeat: usize,
    /// `TDIMn`, fastest axis first.
    pub dims: Option<Vec<usize>>,
    /// `TUNITn`.
    pub unit: Option<String>,
    /// `TSCALn` (1 when absent).
    pub tscal: f64,
    /// `TZEROn` (0 when absent).
    pub tzero: f64,
    /// `TNULLn` of an integer binary column.
    pub tnull: Option<i64>,
    /// `TNULLn` of an ASCII column (compared with the field, trimmed).
    pub tnull_text: Option<String>,
    /// `P` / `Q` column.
    pub variable_length: bool,
    /// Byte offset of the field in a row.
    pub offset: usize,
    /// Byte width of the field in a row.
    pub width: usize,
    /// `TDMINn` (or `TLMINn`).
    pub min: Option<f64>,
    /// `TDMAXn` (or `TLMAXn`).
    pub max: Option<f64>,
}

/// Values of a column over a range of rows. Multi-element columns
/// (`repeat` > 1, `TDIM`) are flattened row after row.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum ColumnData {
    /// `L`: `T`, `F`, or undefined (any other byte).
    Bool(Vec<Option<bool>>),
    /// `X`: one 0 / 1 per bit.
    Bit(Vec<u8>),
    /// `B`.
    U8(Vec<u8>),
    /// `B` with `TZERO = -128` (signed bytes).
    I8(Vec<i8>),
    /// `I`.
    I16(Vec<i16>),
    /// `I` with `TZERO = 32768`.
    U16(Vec<u16>),
    /// `J`.
    I32(Vec<i32>),
    /// `J` with `TZERO = 2147483648`.
    U32(Vec<u32>),
    /// `K`.
    I64(Vec<i64>),
    /// `K` with `TZERO = 9223372036854775808`.
    U64(Vec<u64>),
    /// `E`.
    F32(Vec<f32>),
    /// `D`; any scaled column; ASCII numbers (NaN for nulls).
    F64(Vec<f64>),
    /// `C`: (real, imaginary).
    C32(Vec<(f32, f32)>),
    /// `M`: (real, imaginary).
    C64(Vec<(f64, f64)>),
    /// `A`: one string per row, trailing blanks and anything after a NUL
    /// removed.
    Str(Vec<String>),
    /// `P` / `Q`: one array per row.
    VarLen(Vec<ColumnData>),
}

impl ColumnData {
    /// Number of values (rows for `Str` / `VarLen`).
    pub fn len(&self) -> usize {
        match self {
            ColumnData::Bool(v) => v.len(),
            ColumnData::Bit(v) | ColumnData::U8(v) => v.len(),
            ColumnData::I8(v) => v.len(),
            ColumnData::I16(v) => v.len(),
            ColumnData::U16(v) => v.len(),
            ColumnData::I32(v) => v.len(),
            ColumnData::U32(v) => v.len(),
            ColumnData::I64(v) => v.len(),
            ColumnData::U64(v) => v.len(),
            ColumnData::F32(v) => v.len(),
            ColumnData::F64(v) => v.len(),
            ColumnData::C32(v) => v.len(),
            ColumnData::C64(v) => v.len(),
            ColumnData::Str(v) => v.len(),
            ColumnData::VarLen(v) => v.len(),
        }
    }

    /// Whether there is no value.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Type name: `bool`, `bit`, `uint8`, `int8`, `int16`, `uint16`, `int32`,
    /// `uint32`, `int64`, `uint64`, `float32`, `float64`, `complex64`,
    /// `complex128`, `string`, `varlen`.
    pub fn dtype(&self) -> &'static str {
        match self {
            ColumnData::Bool(_) => "bool",
            ColumnData::Bit(_) => "bit",
            ColumnData::U8(_) => "uint8",
            ColumnData::I8(_) => "int8",
            ColumnData::I16(_) => "int16",
            ColumnData::U16(_) => "uint16",
            ColumnData::I32(_) => "int32",
            ColumnData::U32(_) => "uint32",
            ColumnData::I64(_) => "int64",
            ColumnData::U64(_) => "uint64",
            ColumnData::F32(_) => "float32",
            ColumnData::F64(_) => "float64",
            ColumnData::C32(_) => "complex64",
            ColumnData::C64(_) => "complex128",
            ColumnData::Str(_) => "string",
            ColumnData::VarLen(_) => "varlen",
        }
    }
}

/// A column, by name (case-insensitive) or by field number (from 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnRef<'r> {
    /// `TTYPEn`.
    Name(&'r str),
    /// Field number n, from 1.
    Index(usize),
}

impl<'r> From<&'r str> for ColumnRef<'r> {
    fn from(name: &'r str) -> Self {
        ColumnRef::Name(name)
    }
}

impl From<usize> for ColumnRef<'_> {
    fn from(index: usize) -> Self {
        ColumnRef::Index(index)
    }
}

/// Options for [`Table::column`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnReadOptions {
    /// Apply `TSCALn` / `TZEROn`: unsigned conventions give the unsigned
    /// type exactly; other scalings give `F64`, with `TNULLn` -> NaN. When
    /// false, stored values are returned and `TNULLn` stays a sentinel.
    pub apply_scaling: bool,
}

impl Default for ColumnReadOptions {
    fn default() -> Self {
        Self {
            apply_scaling: true,
        }
    }
}

/// A table HDU, read from a [`crate::Document`]: its layout and access to
/// its rows. Borrows the document's bytes.
#[derive(Debug)]
pub struct Table<'a> {
    /// HDU index.
    pub hdu: usize,
    /// Binary or ASCII.
    pub kind: TableKind,
    /// Number of rows (`NAXIS2`).
    pub nrows: usize,
    /// Bytes per row (`NAXIS1`).
    pub row_width: usize,
    /// Columns, in field order.
    pub columns: Vec<ColumnInfo>,
    /// Header keywords and cards.
    pub header: Header,
    /// Non-fatal anomalies (duplicate column names).
    pub warnings: Vec<Warning>,
    rows: &'a [u8],
    binary: Option<heap::Table<'a>>,
    /// Per column: TZEROn is exactly 2^63 (unsigned 64-bit convention).
    tzero_2p63: Vec<bool>,
}

fn int(header: &BTreeMap<String, Value>, key: &str) -> Option<i64> {
    header.get(key).and_then(Value::as_i64)
}

fn float(header: &BTreeMap<String, Value>, key: &str) -> Option<f64> {
    header
        .get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
}

fn text(header: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    header.get(key).map(Value::to_text)
}

/// `(3,2)` -> [3, 2].
fn parse_tdim(text: &str) -> Option<Vec<usize>> {
    let inner = text.trim().strip_prefix('(')?.strip_suffix(')')?;
    inner.split(',').map(|v| v.trim().parse().ok()).collect()
}

/// An ASCII `TFORMn`: `Aw`, `Iw`, `Fw.d`, `Ew.d`, `Dw.d`.
fn parse_ascii_tform(text: &str) -> Option<(char, usize, usize)> {
    let text = text.trim().to_ascii_uppercase();
    let code = text.chars().next()?;
    if !"AIFED".contains(code) {
        return None;
    }
    let rest = &text[1..];
    let (w, d) = match rest.split_once('.') {
        Some((w, d)) => (w.parse().ok()?, d.parse().ok()?),
        None => (rest.parse().ok()?, 0),
    };
    (w > 0).then_some((code, w, d))
}

/// Whether TZEROn's card says exactly 9223372036854775808 (2^63 - 1 parses
/// to the same f64).
fn tzero_is_two_pow_63(cards: &[String], index: usize) -> bool {
    let key = format!("TZERO{}", index);
    cards
        .iter()
        .find(|c| c.get(..8).map(str::trim_end) == Some(key.as_str()) && c.get(8..10) == Some("= "))
        .and_then(|c| c.get(10..))
        .map(|v| {
            let v = v.split('/').next().unwrap_or("").trim();
            let v = v.strip_prefix('+').unwrap_or(v);
            v.strip_suffix(".0")
                .or_else(|| v.strip_suffix('.'))
                .unwrap_or(v)
                == "9223372036854775808"
        })
        .unwrap_or(false)
}

pub(crate) fn is_table_xtension(xtension: Option<&str>) -> Option<TableKind> {
    match xtension {
        Some("BINTABLE") | Some("A3DTABLE") | Some("3DTABLE") => Some(TableKind::Binary),
        Some("TABLE") => Some(TableKind::Ascii),
        _ => None,
    }
}

impl<'a> Table<'a> {
    /// The table kind of an HDU, if it is a table.
    pub(crate) fn kind_of(hdu: &ParsedHdu) -> Option<TableKind> {
        is_table_xtension(hdu.xtension.as_deref())
    }

    pub(crate) fn open(bytes: &'a [u8], hdu: &ParsedHdu) -> Result<Table<'a>, Error> {
        let kind = is_table_xtension(hdu.xtension.as_deref())
            .ok_or(Error::NotATable { hdu: hdu.index })?;
        let h = &hdu.header;
        let data = &bytes[hdu.data_offset..hdu.data_offset + hdu.data_length];
        let binary = match kind {
            TableKind::Binary => Some(heap::Table::new(hdu.index, h, data)?),
            TableKind::Ascii => None,
        };
        let row_width = int(h, "NAXIS1").unwrap_or(0).max(0) as usize;
        let nrows = int(h, "NAXIS2").unwrap_or(0).max(0) as usize;
        let table_len = row_width
            .checked_mul(nrows)
            .filter(|&n| n <= data.len())
            .ok_or(Error::Truncated {
                hdu: hdu.index,
                needed: row_width.saturating_mul(nrows),
                available: data.len(),
            })?;
        let tfields = int(h, "TFIELDS").unwrap_or(0).clamp(0, 999) as usize;

        let mut columns = Vec::with_capacity(tfields);
        let mut warnings = Vec::new();
        for i in 1..=tfields {
            let key = |k: &str| format!("{}{}", k, i);
            let tform = text(h, &key("TFORM")).unwrap_or_default();
            let invalid = |reason: String| Error::InvalidKeyword {
                hdu: hdu.index,
                key: key("TFORM"),
                reason,
            };
            let (code, element, repeat, offset, width) = match &binary {
                Some(b) => {
                    let col = &b.columns[i - 1];
                    let form: TForm = col.form;
                    let width = form.width().unwrap_or(0);
                    (
                        form.code as char,
                        form.element.map(|e| e as char),
                        form.repeat,
                        col.offset,
                        width,
                    )
                }
                None => {
                    let (code, w, _) = parse_ascii_tform(&tform)
                        .ok_or_else(|| invalid(format!("cannot parse '{}'", tform)))?;
                    let tbcol = int(h, &key("TBCOL")).ok_or_else(|| Error::MissingKeyword {
                        hdu: hdu.index,
                        key: key("TBCOL"),
                    })?;
                    let start = usize::try_from(tbcol - 1)
                        .map_err(|_| invalid(format!("TBCOL{} = {}", i, tbcol)))?;
                    if start + w > row_width {
                        return Err(invalid(format!(
                            "field {}..{} beyond the {}-byte rows",
                            start,
                            start + w,
                            row_width
                        )));
                    }
                    (code, None, if code == 'A' { w } else { 1 }, start, w)
                }
            };
            let name = text(h, &key("TTYPE"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("COL{}", i));
            if columns
                .iter()
                .any(|c: &ColumnInfo| c.name.eq_ignore_ascii_case(&name))
            {
                warnings.push(Warning::new(
                    "duplicate_column",
                    Some(hdu.index),
                    format!(
                        "HDU {}: column name {} used twice; lookups find the first",
                        hdu.index, name
                    ),
                ));
            }
            let (tnull, tnull_text) = match kind {
                TableKind::Binary => (int(h, &key("TNULL")), None),
                TableKind::Ascii => (None, text(h, &key("TNULL"))),
            };
            columns.push(ColumnInfo {
                name,
                index: i,
                tform,
                code,
                element,
                repeat,
                dims: text(h, &key("TDIM")).and_then(|t| parse_tdim(&t)),
                unit: text(h, &key("TUNIT")),
                tscal: float(h, &key("TSCAL")).unwrap_or(1.0),
                tzero: float(h, &key("TZERO")).unwrap_or(0.0),
                tnull,
                tnull_text,
                variable_length: matches!(code, 'P' | 'Q'),
                offset,
                width,
                min: float(h, &key("TDMIN")).or_else(|| float(h, &key("TLMIN"))),
                max: float(h, &key("TDMAX")).or_else(|| float(h, &key("TLMAX"))),
            });
        }

        Ok(Table {
            hdu: hdu.index,
            kind,
            nrows,
            row_width,
            columns,
            header: hdu.full_header(),
            warnings,
            rows: &data[..table_len],
            binary,
            tzero_2p63: (1..=tfields)
                .map(|i| tzero_is_two_pow_63(&hdu.cards, i))
                .collect(),
        })
    }

    /// Index into `columns` of a column: exact name first, then
    /// case-insensitive (first match), or field number.
    pub fn find(&self, column: ColumnRef) -> Result<usize, Error> {
        let found = match column {
            ColumnRef::Index(n) => (n >= 1 && n <= self.columns.len()).then(|| n - 1),
            ColumnRef::Name(name) => {
                self.columns
                    .iter()
                    .position(|c| c.name == name)
                    .or_else(|| {
                        self.columns
                            .iter()
                            .position(|c| c.name.eq_ignore_ascii_case(name))
                    })
            }
        };
        found.ok_or_else(|| {
            Error::InvalidArgument(match column {
                ColumnRef::Index(n) => format!(
                    "HDU {}: no column {} ({} columns)",
                    self.hdu,
                    n,
                    self.columns.len()
                ),
                ColumnRef::Name(name) => format!("HDU {}: no column named {}", self.hdu, name),
            })
        })
    }

    fn field(&self, row: usize, col: usize) -> &'a [u8] {
        let c = &self.columns[col];
        let start = row * self.row_width + c.offset;
        &self.rows[start..start + c.width]
    }

    /// Values of `column` for `rows`.
    pub fn column(
        &self,
        column: ColumnRef,
        rows: Range<usize>,
        opts: &ColumnReadOptions,
    ) -> Result<ColumnData, Error> {
        let col = self.find(column)?;
        if rows.start > rows.end || rows.end > self.nrows {
            return Err(Error::InvalidArgument(format!(
                "HDU {}: rows {}..{} outside 0..{}",
                self.hdu, rows.start, rows.end, self.nrows
            )));
        }
        match self.kind {
            TableKind::Ascii => Ok(self.ascii_column(col, rows, opts)),
            TableKind::Binary => self.binary_column(col, rows, opts),
        }
    }

    /// Value(s) of one cell.
    pub fn cell(&self, column: ColumnRef, row: usize) -> Result<ColumnData, Error> {
        self.column(column, row..row + 1, &ColumnReadOptions::default())
    }

    fn ascii_column(&self, col: usize, rows: Range<usize>, opts: &ColumnReadOptions) -> ColumnData {
        let c = &self.columns[col];
        if c.code == 'A' {
            return ColumnData::Str(rows.map(|r| fits_string(self.field(r, col))).collect());
        }
        let decimals = parse_ascii_tform(&c.tform).map_or(0, |t| t.2);
        let null = c.tnull_text.as_deref().map(str::trim);
        let scaled = opts.apply_scaling && (c.tscal != 1.0 || c.tzero != 0.0);
        ColumnData::F64(
            rows.map(|r| {
                let field = String::from_utf8_lossy(self.field(r, col)).into_owned();
                let field = field.trim();
                if null == Some(field) {
                    return f64::NAN;
                }
                let v = parse_ascii_number(field, c.code, decimals);
                if scaled {
                    c.tzero + c.tscal * v
                } else {
                    v
                }
            })
            .collect(),
        )
    }

    fn binary_column(
        &self,
        col: usize,
        rows: Range<usize>,
        opts: &ColumnReadOptions,
    ) -> Result<ColumnData, Error> {
        let c = &self.columns[col];
        if c.variable_length {
            let binary = self.binary.as_ref().expect("binary table");
            let element = c.element.unwrap_or('B');
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                let (bytes, _) = binary.array(r, col)?;
                // For X the descriptor counts bits.
                let count = match element {
                    'X' => {
                        let cell = binary.cell(r, col)?;
                        match c.code {
                            'P' => i32::from_be_bytes(cell[0..4].try_into().expect("4 bytes"))
                                .max(0) as usize,
                            _ => i64::from_be_bytes(cell[0..8].try_into().expect("8 bytes")).max(0)
                                as usize,
                        }
                    }
                    _ => bytes.len() / heap::element_size(element as u8).unwrap_or(1).max(1),
                };
                out.push(decode(
                    c,
                    self.tzero_2p63[col],
                    element,
                    bytes,
                    count,
                    1,
                    opts,
                ));
            }
            return Ok(ColumnData::VarLen(out));
        }
        let mut buf = Vec::with_capacity(rows.len() * c.width);
        let n = rows.len();
        for r in rows {
            buf.extend_from_slice(self.field(r, col));
        }
        Ok(decode(
            c,
            self.tzero_2p63[col],
            c.code,
            &buf,
            c.repeat,
            n,
            opts,
        ))
    }

    /// The first value of `col` in `row` as a number, exactly as fixi's
    /// TypeScript binning read it (no TSCAL / TZERO; `L` is 1 for `T` / `t`;
    /// `X` and `B` the first byte; `A` parsed like JavaScript's `Number()`).
    pub(crate) fn numeric(&self, row: usize, col: usize) -> f64 {
        let c = &self.columns[col];
        let f = self.field(row, col);
        if self.kind == TableKind::Ascii {
            if c.code == 'A' {
                return js_number(&String::from_utf8_lossy(f));
            }
            let field = String::from_utf8_lossy(f);
            let field = field.trim();
            if c.tnull_text.as_deref().map(str::trim) == Some(field) {
                return f64::NAN;
            }
            let decimals = parse_ascii_tform(&c.tform).map_or(0, |t| t.2);
            return parse_ascii_number(field, c.code, decimals);
        }
        match c.code {
            'L' => {
                if f.first().is_some_and(|&b| b == b'T' || b == b't') {
                    1.0
                } else {
                    0.0
                }
            }
            'X' | 'B' => f.first().map_or(f64::NAN, |&b| b as f64),
            'I' if f.len() >= 2 => i16::from_be_bytes([f[0], f[1]]) as f64,
            'J' if f.len() >= 4 => i32::from_be_bytes(f[..4].try_into().expect("4")) as f64,
            'K' if f.len() >= 8 => i64::from_be_bytes(f[..8].try_into().expect("8")) as f64,
            'E' if f.len() >= 4 => f32::from_be_bytes(f[..4].try_into().expect("4")) as f64,
            'D' if f.len() >= 8 => f64::from_be_bytes(f[..8].try_into().expect("8")),
            'A' => js_number(&f.iter().map(|&b| b as char).collect::<String>()),
            _ => f64::NAN,
        }
    }
}

/// Latin-1 text of an `A` field: up to the first NUL, trailing blanks off.
fn fits_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    bytes[..end]
        .iter()
        .map(|&b| b as char)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// An ASCII-table number: `D` exponents accepted; `F` without a decimal
/// point has `decimals` implied ones (FITS 4.0 §7.2.5). Blank or
/// unreadable -> NaN.
fn parse_ascii_number(field: &str, code: char, decimals: usize) -> f64 {
    if field.is_empty() {
        return f64::NAN;
    }
    let normalized = field.replace(['D', 'd'], "E");
    let Ok(v) = normalized.parse::<f64>() else {
        return f64::NAN;
    };
    let implied = matches!(code, 'F' | 'E' | 'D')
        && decimals > 0
        && !field.contains('.')
        && !normalized.contains('E');
    if implied {
        v / 10f64.powi(decimals as i32)
    } else {
        v
    }
}

/// JavaScript's `Number(text)`, which fixi's TypeScript binning used on `A`
/// cells: blank -> 0; decimal, hex (`0x`), octal (`0o`), binary (`0b`) and
/// `Infinity` literals; anything else NaN.
pub(crate) fn js_number(text: &str) -> f64 {
    let s = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        return 0.0;
    }
    let radix = |digits: &str, radix: u32| -> f64 {
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return f64::NAN;
        }
        digits.chars().fold(0.0, |acc, c| {
            acc * radix as f64 + c.to_digit(radix).unwrap_or(0) as f64
        })
    };
    if let Some(prefix) = s.get(..2) {
        match prefix {
            "0x" | "0X" => return radix(&s[2..], 16),
            "0o" | "0O" => return radix(&s[2..], 8),
            "0b" | "0B" => return radix(&s[2..], 2),
            _ => {}
        }
    }
    match s {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // [+-]? (digits [. digits?] | . digits) ([eE] [+-]? digits)?
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let int_digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    i += int_digits;
    let mut frac_digits = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        frac_digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        i += frac_digits;
    }
    if int_digits + frac_digits == 0 {
        return f64::NAN;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let exp_digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if exp_digits == 0 {
            return f64::NAN;
        }
        i += exp_digits;
    }
    if i != b.len() {
        return f64::NAN;
    }
    s.parse::<f64>().unwrap_or(f64::NAN)
}

/// Decodes `count` elements of type `code` per row for `rows` rows.
fn decode(
    c: &ColumnInfo,
    tzero_2p63: bool,
    code: char,
    bytes: &[u8],
    count: usize,
    rows: usize,
    opts: &ColumnReadOptions,
) -> ColumnData {
    let scaled = opts.apply_scaling && (c.tscal != 1.0 || c.tzero != 0.0);
    let unsigned = opts.apply_scaling
        && c.tscal == 1.0
        && match code {
            'B' => c.tzero == -128.0,
            'I' => c.tzero == 32768.0,
            'J' => c.tzero == 2147483648.0,
            'K' => tzero_2p63,
            _ => false,
        };
    let row_bytes = bytes.len().checked_div(rows).unwrap_or(0);
    macro_rules! ints {
        ($t:ty, $n:expr, $native:ident, $unsigned:ident, $ut:ty, $flip:expr) => {{
            let values = bytes
                .as_chunks::<$n>()
                .0
                .iter()
                .map(|&b| <$t>::from_be_bytes(b));
            if unsigned {
                ColumnData::$unsigned(values.map(|v| (v as $ut) ^ $flip).collect())
            } else if scaled {
                ColumnData::F64(
                    values
                        .map(|v| {
                            if c.tnull == Some(v as i64) {
                                f64::NAN
                            } else {
                                c.tzero + c.tscal * v as f64
                            }
                        })
                        .collect(),
                )
            } else {
                ColumnData::$native(values.collect())
            }
        }};
    }
    match code {
        'L' => ColumnData::Bool(
            bytes
                .iter()
                .map(|&b| match b {
                    b'T' => Some(true),
                    b'F' => Some(false),
                    _ => None,
                })
                .collect(),
        ),
        'X' => {
            let mut bits = Vec::with_capacity(count * rows);
            for r in 0..rows {
                let row = &bytes[r * row_bytes..(r + 1) * row_bytes];
                for k in 0..count {
                    bits.push(row.get(k / 8).map_or(0, |&b| (b >> (7 - k % 8)) & 1));
                }
            }
            ColumnData::Bit(bits)
        }
        'B' if unsigned => ColumnData::I8(bytes.iter().map(|&b| (b ^ 0x80) as i8).collect()),
        'B' if scaled => ColumnData::F64(
            bytes
                .iter()
                .map(|&b| {
                    if c.tnull == Some(b as i64) {
                        f64::NAN
                    } else {
                        c.tzero + c.tscal * b as f64
                    }
                })
                .collect(),
        ),
        'B' => ColumnData::U8(bytes.to_vec()),
        'I' => ints!(i16, 2, I16, U16, u16, 0x8000),
        'J' => ints!(i32, 4, I32, U32, u32, 0x8000_0000),
        'K' => ints!(i64, 8, I64, U64, u64, 1 << 63),
        'E' => {
            let values = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&b| f32::from_be_bytes(b));
            if scaled {
                ColumnData::F64(values.map(|v| c.tzero + c.tscal * v as f64).collect())
            } else {
                ColumnData::F32(values.collect())
            }
        }
        'D' => {
            let values = bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|&b| f64::from_be_bytes(b));
            if scaled {
                ColumnData::F64(values.map(|v| c.tzero + c.tscal * v).collect())
            } else {
                ColumnData::F64(values.collect())
            }
        }
        'C' => ColumnData::C32(
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| {
                    (
                        f32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                        f32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                    )
                })
                .collect(),
        ),
        'M' => ColumnData::C64(
            bytes
                .as_chunks::<16>()
                .0
                .iter()
                .map(|b| {
                    (
                        f64::from_be_bytes(b[0..8].try_into().expect("8")),
                        f64::from_be_bytes(b[8..16].try_into().expect("8")),
                    )
                })
                .collect(),
        ),
        'A' => ColumnData::Str(
            (0..rows)
                .map(|r| fits_string(&bytes[r * row_bytes..(r + 1) * row_bytes]))
                .collect(),
        ),
        _ => ColumnData::U8(bytes.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_number_matches_javascript() {
        let cases: [(&str, f64); 16] = [
            ("", 0.0),
            ("   ", 0.0),
            (" 12.5 ", 12.5),
            ("+3", 3.0),
            ("-.5", -0.5),
            ("5.", 5.0),
            ("1e3", 1000.0),
            ("1E-2", 0.01),
            ("0x1F", 31.0),
            ("0b101", 5.0),
            ("0o17", 15.0),
            ("Infinity", f64::INFINITY),
            ("-Infinity", f64::NEG_INFINITY),
            ("007", 7.0),
            ("\t42\n", 42.0),
            ("1_000", f64::NAN),
        ];
        for (text, want) in cases {
            let got = js_number(text);
            assert!(
                got == want || (got.is_nan() && want.is_nan()),
                "{text:?}: {got}"
            );
        }
        for bad in [
            "n/a", "1e", "e3", ".", "+", "-0x10", "0x", "1.2.3", "inf", "NaN", "12abc",
        ] {
            assert!(js_number(bad).is_nan(), "{bad:?}");
        }
    }

    #[test]
    fn ascii_numbers() {
        assert_eq!(parse_ascii_number("1.5D3", 'D', 7), 1500.0);
        assert_eq!(parse_ascii_number("12345", 'F', 2), 123.45);
        assert_eq!(parse_ascii_number("123.4", 'F', 2), 123.4);
        assert!(parse_ascii_number("", 'I', 0).is_nan());
        assert_eq!(parse_tdim("(3, 2)"), Some(vec![3, 2]));
        assert_eq!(parse_ascii_tform("F8.3"), Some(('F', 8, 3)));
        assert_eq!(parse_ascii_tform("A10"), Some(('A', 10, 0)));
        assert_eq!(parse_ascii_tform("Q8"), None);
    }
}
