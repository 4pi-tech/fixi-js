//! Rows of a table chosen and ordered (spec 14): a row filter, in the
//! binning filter's language ([`Filter`]), then a sort on one column.
//! What a table view needs to show a filtered, sorted table without
//! reading it all on the JavaScript side.

use std::cmp::Ordering;

use super::{ColumnData, ColumnReadOptions, ColumnRef, Filter, Table};
use crate::error::Error;

/// Which rows, in which order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelectOptions {
    /// Row filter ([`Filter`] syntax); `None` or blank keeps every row.
    pub filter: Option<String>,
    /// Column to sort on (name, case-insensitive, or field number from 1);
    /// `None` keeps the table's order.
    pub sort: Option<String>,
    /// Largest first.
    pub descending: bool,
}

/// A sort key: numbers (NaN for nulls and undefined logicals), or strings.
enum Keys {
    Numbers(Vec<f64>),
    Strings(Vec<String>),
}

/// The rows of `table` that pass the filter, sorted as asked (a stable
/// sort; NaN and empty strings last in both directions). Columns of more
/// than one value per row, and variable-length ones, cannot be sorted on.
pub fn select_rows(table: &Table, opts: &SelectOptions) -> Result<Vec<u32>, Error> {
    if table.nrows > u32::MAX as usize {
        return Err(Error::InvalidArgument(format!(
            "HDU {}: {} rows, more than can be listed",
            table.hdu, table.nrows
        )));
    }
    let filter = match opts.filter.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => Some(Filter::parse(text, table)?),
        _ => None,
    };
    let mut rows: Vec<u32> = (0..table.nrows)
        .filter(|&r| filter.as_ref().is_none_or(|f| f.matches(table, r)))
        .map(|r| r as u32)
        .collect();

    let Some(sort) = opts.sort.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(rows);
    };
    let column = match sort.parse::<usize>() {
        Ok(n) => ColumnRef::Index(n),
        Err(_) => ColumnRef::Name(sort),
    };
    let col = table.find(column)?;
    let info = &table.columns[col];
    let keys = if info.code == 'A' && !info.variable_length {
        match table.column(ColumnRef::Index(col + 1), 0..table.nrows, &ColumnReadOptions::default())? {
            ColumnData::Str(v) => Keys::Strings(v),
            _ => unreachable!("an A column reads as strings"),
        }
    } else if info.repeat == 1 && !info.variable_length && info.code != 'C' && info.code != 'M' {
        Keys::Numbers((0..table.nrows).map(|r| table.numeric(r, col)).collect())
    } else {
        return Err(Error::InvalidArgument(format!(
            "HDU {}: column {} holds {} values per row, it cannot be sorted on",
            table.hdu,
            info.name,
            if info.variable_length { "a variable number of".to_string() } else { info.repeat.to_string() }
        )));
    };

    let order = |a: Ordering| if opts.descending { a.reverse() } else { a };
    match keys {
        Keys::Numbers(v) => rows.sort_by(|&a, &b| {
            let (x, y) = (v[a as usize], v[b as usize]);
            match (x.is_nan(), y.is_nan()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => order(x.partial_cmp(&y).unwrap_or(Ordering::Equal)),
            }
        }),
        Keys::Strings(v) => rows.sort_by(|&a, &b| {
            let (x, y) = (&v[a as usize], &v[b as usize]);
            match (x.is_empty(), y.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => order(x.cmp(y)),
            }
        }),
    }
    Ok(rows)
}
