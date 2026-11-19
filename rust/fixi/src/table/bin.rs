//! Event binning: a table's X / Y columns -> a 2-D histogram (spec 5).
//!
//! A line-by-line port of `extractTableImage` from fixi's TypeScript
//! (0.1 - 0.14): the same column picking, range, bin edges, header and
//! cards, so JS9 sees exactly the image it did. `test/table-golden.test.js`
//! holds it to outputs recorded from that version.

use std::collections::BTreeMap;

use super::filter::Filter;
use super::{js_number, ColumnRef, Table, TableKind};
use crate::error::Error;
use crate::header::Value;

/// Options for [`bin_events`].
#[derive(Debug, Clone, PartialEq)]
pub struct BinOptions {
    /// Column names for X and Y, separated by commas or blanks (JS9's
    /// `columns`). Missing ones fall back to `X` / `Y`, then to the first
    /// numeric columns.
    pub columns: Option<String>,
    /// Bin factor (> 0): output pixels per input unit is 1 / bin.
    pub bin: f64,
    /// Width and height of the binned region, in input units.
    pub dims: (f64, f64),
    /// Centre of the binned region; `None` (or 0) centres on the column's
    /// range.
    pub center: (Option<f64>, Option<f64>),
    /// Row filter ([`Filter`] syntax).
    pub filter: Option<String>,
}

impl Default for BinOptions {
    fn default() -> Self {
        Self {
            columns: None,
            bin: 1.0,
            dims: (4096.0, 4096.0),
            center: (None, None),
            filter: None,
        }
    }
}

/// The binned image and everything JS9 shows about it.
#[derive(Debug, Clone, PartialEq)]
pub struct BinnedImage {
    /// Counts, row-major, `nx` fastest.
    pub data: Vec<i32>,
    /// Width in pixels.
    pub nx: usize,
    /// Height in pixels.
    pub ny: usize,
    /// Smallest count.
    pub dmin: i32,
    /// Largest count.
    pub dmax: i32,
    /// Header: the table's keywords plus the image and WCS keywords.
    pub header: BTreeMap<String, Value>,
    /// The table's cards with those keywords set (JS9's `card`).
    pub cards: Vec<String>,
    /// Indices into the table's columns of X and Y.
    pub x: usize,
    /// See `x`.
    pub y: usize,
    /// Range of X used (TDMIN / TLMIN or the data).
    pub x_range: (f64, f64),
    /// Range of Y used.
    pub y_range: (f64, f64),
    /// Centre actually used.
    pub center: (f64, f64),
}

fn numeric_column(code: char, kind: TableKind) -> bool {
    match kind {
        TableKind::Binary => "LXBIJKAED".contains(code),
        TableKind::Ascii => "AIFED".contains(code),
    }
}

/// X and Y columns (`pickXYColumns`).
fn pick_columns(table: &Table, columns: Option<&str>) -> Result<(usize, usize), Error> {
    let names: Vec<&str> = columns
        .unwrap_or("")
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    let find = |name: &str| table.find(ColumnRef::Name(name)).ok();
    let mut x = names.first().and_then(|n| find(n));
    let mut y = names.get(1).and_then(|n| find(n));
    if x.is_none() {
        x = find("X").or_else(|| find("x"));
    }
    if y.is_none() {
        y = find("Y").or_else(|| find("y"));
    }
    if x.is_none() || y.is_none() {
        let numeric: Vec<usize> = (0..table.columns.len())
            .filter(|&i| numeric_column(table.columns[i].code, table.kind))
            .collect();
        if x.is_none() {
            x = numeric.first().copied();
        }
        if y.is_none() {
            y = numeric.get(1).copied();
        }
    }
    match (x, y) {
        (Some(x), Some(y)) => Ok((x, y)),
        _ => Err(Error::InvalidArgument(format!(
            "HDU {}: unable to resolve X/Y columns for FITS table binning",
            table.hdu
        ))),
    }
}

/// Range of a column over the rows (`computeColumnRange`): finite values
/// only, (0, 0) when there is none.
fn column_range(table: &Table, col: usize) -> (f64, f64) {
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    for row in 0..table.nrows {
        let v = table.numeric(row, col);
        if !v.is_finite() {
            continue;
        }
        if v < min {
            min = v;
        }
        if v > max {
            max = v;
        }
    }
    if !min.is_finite() || !max.is_finite() {
        (0.0, 0.0)
    } else {
        (min, max)
    }
}

/// Bins the rows of `table` that pass the filter.
pub fn bin_events(table: &Table, opts: &BinOptions) -> Result<BinnedImage, Error> {
    let bin = opts.bin;
    if !(bin.is_finite() && bin > 0.0) {
        return Err(Error::InvalidArgument(format!(
            "bin factor must be positive, got {}",
            bin
        )));
    }
    let (xdim, ydim) = opts.dims;
    let nx = ((xdim / bin + 0.5).floor()).max(1.0);
    let ny = ((ydim / bin + 0.5).floor()).max(1.0);
    #[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN must fail too
    if !(nx * ny <= (1u64 << 28) as f64) {
        return Err(Error::InvalidArgument(format!(
            "binned image {} x {} is too large (xdim / ydim / bin)",
            nx, ny
        )));
    }
    let (nx, ny) = (nx as usize, ny as usize);

    let (x, y) = pick_columns(table, opts.columns.as_deref())?;
    let range = |col: usize| {
        let c = &table.columns[col];
        match (c.min, c.max) {
            (Some(lo), Some(hi)) => (lo, hi),
            _ => column_range(table, col),
        }
    };
    let (x_range, y_range) = (range(x), range(y));
    let auto = |given: Option<f64>, r: (f64, f64)| match given {
        Some(c) if c != 0.0 && c.is_finite() => c,
        _ => (r.0 + r.1) / 2.0,
    };
    let (xcen, ycen) = (auto(opts.center.0, x_range), auto(opts.center.1, y_range));
    let (x_start, y_start) = (xcen - xdim / 2.0, ycen - ydim / 2.0);

    let filter = match opts.filter.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => Some(Filter::parse(text, table)?),
        _ => None,
    };

    let mut data = vec![0i32; nx * ny];
    for row in 0..table.nrows {
        if let Some(f) = &filter {
            if !f.matches(table, row) {
                continue;
            }
        }
        let (xv, yv) = (table.numeric(row, x), table.numeric(row, y));
        if !xv.is_finite() || !yv.is_finite() {
            continue;
        }
        let px = ((xv - x_start) / bin).floor();
        let py = ((yv - y_start) / bin).floor();
        if px < 0.0 || px >= nx as f64 || py < 0.0 || py >= ny as f64 {
            continue;
        }
        let i = py as usize * nx + px as usize;
        data[i] = data[i].wrapping_add(1);
    }
    let dmin = data.iter().copied().min().unwrap_or(0);
    let dmax = data.iter().copied().max().unwrap_or(0);

    let mut header = table.header.values().clone();
    header.insert("SIMPLE".into(), Value::Bool(true));
    header.insert("BITPIX".into(), Value::Int(32));
    header.insert("NAXIS".into(), Value::Int(2));
    header.insert("NAXIS1".into(), Value::Int(nx as i64));
    header.insert("NAXIS2".into(), Value::Int(ny as i64));
    header.insert("TABMIN1".into(), Value::Float(x_range.0));
    header.insert("TABMIN2".into(), Value::Float(y_range.0));
    copy_wcs(
        &mut header,
        table.columns[x].index,
        table.columns[y].index,
        (xcen, ycen),
        (nx, ny),
        bin,
    );

    let mut cards = table.header.raw_cards().to_vec();
    let num = |v: f64| CardValue::Number(v);
    set_card(
        &mut cards,
        "SIMPLE",
        &CardValue::Bool(true),
        "Standard FITS Image",
    );
    set_card(&mut cards, "BITPIX", &num(32.0), "FITS Data type");
    set_card(&mut cards, "NAXIS", &num(2.0), "Number of Axes");
    set_card(&mut cards, "NAXIS1", &num(nx as f64), "Axis Dimension");
    set_card(&mut cards, "NAXIS2", &num(ny as f64), "Axis Dimension");
    set_card(&mut cards, "TABMIN1", &num(x_range.0), "");
    set_card(&mut cards, "TABMIN2", &num(y_range.0), "");
    for key in ["LTV1", "LTV2", "LTM1_1", "LTM1_2", "LTM2_1", "LTM2_2"] {
        set_card(&mut cards, key, &CardValue::from(&header[key]), "");
    }
    for key in [
        "CTYPE1", "CTYPE2", "CRVAL1", "CRVAL2", "CRPIX1", "CRPIX2", "CDELT1", "CDELT2",
    ] {
        if let Some(v) = header.get(key) {
            set_card(&mut cards, key, &CardValue::from(v), "");
        }
    }

    Ok(BinnedImage {
        data,
        nx,
        ny,
        dmin,
        dmax,
        header,
        cards,
        x,
        y,
        x_range,
        y_range,
        center: (xcen, ycen),
    })
}

/// JavaScript's `Number(v)` of a header value.
fn js_value_number(v: &Value) -> f64 {
    match v {
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        Value::String(s) => js_number(s),
        // Before spec 4 these were a number and strings.
        Value::BigInt(_) => v.as_f64().unwrap_or(f64::NAN),
        Value::Complex(..) => js_number(&v.to_text()),
        Value::Undefined => f64::NAN,
    }
}

/// WCS of the binned image from the columns' TC* keywords (`copyWcs`).
fn copy_wcs(
    head: &mut BTreeMap<String, Value>,
    xi: usize,
    yi: usize,
    (xcen, ycen): (f64, f64),
    (nx, ny): (usize, usize),
    bin: f64,
) {
    for (from, to) in [
        (format!("TCTYP{}", xi), "CTYPE1"),
        (format!("TCRVL{}", xi), "CRVAL1"),
        (format!("TCROT{}", xi), "CROTA1"),
        (format!("TCTYP{}", yi), "CTYPE2"),
        (format!("TCRVL{}", yi), "CRVAL2"),
        (format!("TCROT{}", yi), "CROTA2"),
    ] {
        if let Some(v) = head.get(&from).cloned() {
            head.insert(to.into(), v);
        }
    }
    let (nx, ny) = (nx as f64, ny as f64);
    if let Some(v) = head.get(&format!("TCDLT{}", xi)).map(js_value_number) {
        head.insert("CDELT1".into(), Value::Float(v * bin));
    }
    if let Some(v) = head.get(&format!("TCDLT{}", yi)).map(js_value_number) {
        head.insert("CDELT2".into(), Value::Float(v * bin));
    }
    if let Some(v) = head.get(&format!("TCRPX{}", xi)).map(js_value_number) {
        head.insert("CRPIX1".into(), Value::Float(v - (xcen - nx / 2.0) - 0.5));
    }
    if let Some(v) = head.get(&format!("TCRPX{}", yi)).map(js_value_number) {
        head.insert("CRPIX2".into(), Value::Float(v - (ycen - ny / 2.0) - 0.5));
    }
    let finite = |head: &BTreeMap<String, Value>, k: &str| {
        head.get(k).map(js_value_number).filter(|v| v.is_finite())
    };
    let ltm11 = finite(head, "LTM1_1").unwrap_or(1.0);
    let ltm12 = finite(head, "LTM1_2").unwrap_or(0.0);
    let ltm21 = finite(head, "LTM2_1").unwrap_or(0.0);
    let ltm22 = finite(head, "LTM2_2").unwrap_or(1.0);
    head.insert("LTM1_1".into(), Value::Float(ltm11 / bin));
    head.insert("LTM1_2".into(), Value::Float(ltm12 / bin));
    head.insert("LTM2_1".into(), Value::Float(ltm21 / bin));
    head.insert("LTM2_2".into(), Value::Float(ltm22 / bin));
    head.insert("LTV1".into(), Value::Float(nx / 2.0 - xcen / bin));
    head.insert("LTV2".into(), Value::Float(ny / 2.0 - ycen / bin));
}

/// A value as `formatCardValue` saw it: JavaScript has one number type.
enum CardValue {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl From<&Value> for CardValue {
    fn from(v: &Value) -> Self {
        match v {
            Value::Bool(b) => CardValue::Bool(*b),
            Value::Int(i) => CardValue::Number(*i as f64),
            Value::Float(f) => CardValue::Number(*f),
            Value::String(s) => CardValue::Text(s.clone()),
            Value::BigInt(_) => CardValue::Number(v.as_f64().unwrap_or(f64::NAN)),
            Value::Complex(..) | Value::Undefined => CardValue::Text(v.to_text()),
        }
    }
}

/// `formatCardValue`.
fn format_card_value(v: &CardValue) -> String {
    match v {
        CardValue::Bool(true) => "T".into(),
        CardValue::Bool(false) => "F".into(),
        CardValue::Text(s) => format!("'{}'", s.replace('\'', "''")),
        CardValue::Number(n) if !n.is_finite() => "0".into(),
        CardValue::Number(n) if n.fract() == 0.0 => js_integer_string(*n),
        CardValue::Number(n) => js_to_precision_15(*n),
    }
}

/// `String(n)` for an integral number.
fn js_integer_string(n: f64) -> String {
    if n.abs() < 1e21 {
        format!("{:.0}", n)
    } else {
        // Shortest round-trip digits, as JavaScript prints them: 1e+21.
        let s = format!("{:e}", n);
        match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{}e+{}", m, e),
            _ => s,
        }
    }
}

/// `n.toPrecision(15)` (`n` finite, not integral).
pub(crate) fn js_to_precision_15(n: f64) -> String {
    const P: i32 = 15;
    if n == 0.0 {
        return format!("0.{}", "0".repeat(P as usize - 1));
    }
    let s = format!("{:.*e}", (P - 1) as usize, n.abs());
    let (mantissa, exp) = s.split_once('e').expect("exponent");
    let e: i32 = exp.parse().expect("exponent digits");
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if n < 0.0 { "-" } else { "" };
    let body = if !(-6..P).contains(&e) {
        format!(
            "{}.{}e{}{}",
            &digits[..1],
            &digits[1..],
            if e >= 0 { "+" } else { "-" },
            e.abs()
        )
    } else if e >= 0 {
        let point = e as usize + 1;
        if point < digits.len() {
            format!("{}.{}", &digits[..point], &digits[point..])
        } else {
            digits
        }
    } else {
        format!("0.{}{}", "0".repeat((-e - 1) as usize), digits)
    };
    format!("{}{}", sign, body)
}

/// `makeCard`: `KEY     = value /comment`, padded to 80 columns.
fn make_card(name: &str, value: &CardValue, comment: &str) -> String {
    let key: String = format!("{:<8}", name).chars().take(8).collect();
    let comment = if comment.is_empty() {
        String::new()
    } else {
        format!(" /{}", comment)
    };
    let text = format!("{}= {}{}", key, format_card_value(value), comment);
    format!("{:<80}", text).chars().take(80).collect()
}

fn card_key(card: &str) -> &str {
    card.get(..8).unwrap_or(card).trim()
}

/// `setCard`: replaces the card for `key`, or inserts it before END.
fn set_card(cards: &mut Vec<String>, key: &str, value: &CardValue, comment: &str) {
    let next = make_card(key, value, comment);
    if let Some(i) = cards.iter().position(|c| card_key(c) == key) {
        cards[i] = next;
        return;
    }
    let end = cards
        .iter()
        .position(|c| card_key(c) == "END")
        .unwrap_or(cards.len());
    cards.insert(end, next);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_precision_matches_javascript() {
        // Values from JavaScript's Number.prototype.toPrecision(15).
        for (n, js) in [
            (0.5, "0.500000000000000"),
            (4096.5, "4096.50000000000"),
            (-0.001093336, "-0.00109333600000000"),
            (1.5e-7, "1.50000000000000e-7"),
            (123456789012345.6, "123456789012346"),
            (1.0e15 + 0.5, "1.00000000000000e+15"),
            (-2.25, "-2.25000000000000"),
            (0.1 + 0.2, "0.300000000000000"),
            (83.6331, "83.6331000000000"),
            (1e-6 * 3.0, "0.00000300000000000000"),
        ] {
            assert_eq!(js_to_precision_15(n), js, "{n}");
        }
        assert_eq!(js_integer_string(4096.0), "4096");
        assert_eq!(js_integer_string(-3.0), "-3");
        assert_eq!(js_integer_string(1e21), "1e+21");
    }

    #[test]
    fn cards_are_set_like_set_card() {
        let mut cards = vec![
            format!("{:<80}", "XTENSION= 'BINTABLE'"),
            format!("{:<80}", "END"),
        ];
        set_card(
            &mut cards,
            "NAXIS1",
            &CardValue::Number(512.0),
            "Axis Dimension",
        );
        set_card(&mut cards, "XTENSION", &CardValue::Text("IT'S".into()), "");
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[0].trim_end(), "XTENSION= 'IT''S'");
        assert_eq!(cards[1].trim_end(), "NAXIS1  = 512 /Axis Dimension");
        assert_eq!(cards[2].trim_end(), "END");
        assert!(cards.iter().all(|c| c.len() == 80));
    }
}
