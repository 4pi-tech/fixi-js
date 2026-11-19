//! Binary-table layout and variable-length arrays (the heap).
//!
//! Used by tiled image compression; the table reader of spec 5 reuses it.

use std::collections::BTreeMap;

use crate::error::Error;
use crate::header::Value;

/// A `TFORMn` value: `rT` for fixed columns, `rPt(max)` / `rQt(max)` for
/// variable-length arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TForm {
    pub(crate) repeat: usize,
    /// Type code: `L X B I J K A E D C M P Q`.
    pub(crate) code: u8,
    /// Element type of a `P` / `Q` column.
    pub(crate) element: Option<u8>,
}

/// Size in bytes of one element of type `code` (X is per byte, see width).
pub(crate) fn element_size(code: u8) -> Option<usize> {
    Some(match code {
        b'L' | b'B' | b'A' | b'X' => 1,
        b'I' => 2,
        b'J' | b'E' => 4,
        b'K' | b'D' | b'C' | b'P' => 8,
        b'M' | b'Q' => 16,
        _ => return None,
    })
}

impl TForm {
    pub(crate) fn parse(text: &str) -> Option<TForm> {
        let text = text.trim().to_ascii_uppercase();
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        let repeat = if digits == 0 {
            1
        } else {
            text[..digits].parse().ok()?
        };
        let rest = &text.as_bytes()[digits..];
        let code = *rest.first()?;
        element_size(code)?;
        let element = if code == b'P' || code == b'Q' {
            let e = *rest.get(1)?;
            element_size(e)?;
            Some(e)
        } else {
            None
        };
        Some(TForm {
            repeat,
            code,
            element,
        })
    }

    /// Bytes this column takes in a row.
    pub(crate) fn width(&self) -> Option<usize> {
        if self.code == b'X' {
            return Some(self.repeat.div_ceil(8));
        }
        self.repeat.checked_mul(element_size(self.code)?)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Column {
    pub(crate) name: String,
    pub(crate) form: TForm,
    pub(crate) offset: usize,
}

/// Row layout and heap of one BINTABLE HDU.
#[derive(Debug)]
pub(crate) struct Table<'a> {
    pub(crate) hdu: usize,
    pub(crate) columns: Vec<Column>,
    pub(crate) row_width: usize,
    pub(crate) rows: usize,
    rows_bytes: &'a [u8],
    heap: &'a [u8],
}

fn int(header: &BTreeMap<String, Value>, key: &str) -> Option<i64> {
    header.get(key).and_then(Value::as_i64)
}

fn invalid(hdu: usize, key: &str, reason: impl Into<String>) -> Error {
    Error::InvalidKeyword {
        hdu,
        key: key.to_string(),
        reason: reason.into(),
    }
}

impl<'a> Table<'a> {
    /// `data` is the HDU's whole data section (rows, gap, heap).
    pub(crate) fn new(
        hdu: usize,
        header: &BTreeMap<String, Value>,
        data: &'a [u8],
    ) -> Result<Self, Error> {
        let get_usize = |key: &str| -> Result<usize, Error> {
            let v = int(header, key).ok_or_else(|| Error::MissingKeyword {
                hdu,
                key: key.to_string(),
            })?;
            usize::try_from(v).map_err(|_| invalid(hdu, key, format!("negative value {}", v)))
        };
        let row_width = get_usize("NAXIS1")?;
        let rows = get_usize("NAXIS2")?;
        let pcount = int(header, "PCOUNT").unwrap_or(0);
        let pcount = usize::try_from(pcount).map_err(|_| invalid(hdu, "PCOUNT", "negative"))?;
        let tfields = get_usize("TFIELDS")?;
        if tfields > 999 {
            return Err(invalid(
                hdu,
                "TFIELDS",
                format!("value {} is above 999", tfields),
            ));
        }

        let table_len = row_width
            .checked_mul(rows)
            .ok_or_else(|| invalid(hdu, "NAXIS2", "table size overflow"))?;
        let total = table_len
            .checked_add(pcount)
            .ok_or_else(|| invalid(hdu, "PCOUNT", "data size overflow"))?;
        if total > data.len() {
            return Err(Error::Truncated {
                hdu,
                needed: total,
                available: data.len(),
            });
        }
        let theap = match int(header, "THEAP") {
            Some(v) => usize::try_from(v).map_err(|_| invalid(hdu, "THEAP", "negative"))?,
            None => table_len,
        };
        if theap < table_len || theap > total {
            return Err(invalid(
                hdu,
                "THEAP",
                format!("value {} outside the data section", theap),
            ));
        }

        let mut columns = Vec::with_capacity(tfields);
        let mut offset = 0usize;
        for i in 1..=tfields {
            let key = format!("TFORM{}", i);
            let text =
                header
                    .get(&key)
                    .map(Value::to_text)
                    .ok_or_else(|| Error::MissingKeyword {
                        hdu,
                        key: key.clone(),
                    })?;
            let form = TForm::parse(&text)
                .ok_or_else(|| invalid(hdu, &key, format!("cannot parse '{}'", text)))?;
            let width = form
                .width()
                .ok_or_else(|| invalid(hdu, &key, "width overflow"))?;
            let name = header
                .get(&format!("TTYPE{}", i))
                .map(Value::to_text)
                .unwrap_or_default()
                .to_ascii_uppercase();
            columns.push(Column { name, form, offset });
            offset = offset
                .checked_add(width)
                .ok_or_else(|| invalid(hdu, &key, "row width overflow"))?;
        }
        if offset > row_width {
            return Err(invalid(
                hdu,
                "NAXIS1",
                format!(
                    "columns need {} bytes per row, rows have {}",
                    offset, row_width
                ),
            ));
        }

        Ok(Table {
            hdu,
            columns,
            row_width,
            rows,
            rows_bytes: &data[..table_len],
            heap: &data[theap..total],
        })
    }

    /// Index of the column named `name` (case-insensitive), if any.
    pub(crate) fn column(&self, name: &str) -> Option<usize> {
        let name = name.to_ascii_uppercase();
        self.columns.iter().position(|c| c.name == name)
    }

    pub(crate) fn cell(&self, row: usize, col: usize) -> Result<&'a [u8], Error> {
        let column = &self.columns[col];
        let width = column.form.width().unwrap_or(0);
        if row >= self.rows {
            return Err(Error::Fits {
                hdu: self.hdu,
                reason: format!("row {} out of range ({} rows)", row + 1, self.rows),
            });
        }
        let start = row * self.row_width + column.offset;
        Ok(&self.rows_bytes[start..start + width])
    }

    /// Bytes of the variable-length array in (`row`, `col`), 0-based, and
    /// its element type. Every descriptor is checked against the heap.
    pub(crate) fn array(&self, row: usize, col: usize) -> Result<(&'a [u8], u8), Error> {
        let column = &self.columns[col];
        let element = column.form.element.ok_or_else(|| Error::Fits {
            hdu: self.hdu,
            reason: format!("column {} is not a variable-length array", column.name),
        })?;
        let cell = self.cell(row, col)?;
        let (count, offset) = match column.form.code {
            b'P' => (
                i32::from_be_bytes([cell[0], cell[1], cell[2], cell[3]]) as i64,
                i32::from_be_bytes([cell[4], cell[5], cell[6], cell[7]]) as i64,
            ),
            _ => (
                i64::from_be_bytes(cell[0..8].try_into().expect("8 bytes")),
                i64::from_be_bytes(cell[8..16].try_into().expect("8 bytes")),
            ),
        };
        let bad = |what: &str| Error::Fits {
            hdu: self.hdu,
            reason: format!(
                "invalid heap descriptor in row {} ({}; heap has {} bytes)",
                row + 1,
                what,
                self.heap.len()
            ),
        };
        let count = usize::try_from(count).map_err(|_| bad("negative element count"))?;
        let offset = usize::try_from(offset).map_err(|_| bad("negative heap offset"))?;
        let size = if element == b'X' {
            count.div_ceil(8)
        } else {
            count
                .checked_mul(element_size(element).unwrap_or(1))
                .ok_or_else(|| bad("array size overflow"))?
        };
        let end = offset
            .checked_add(size)
            .ok_or_else(|| bad("heap offset overflow"))?;
        if end > self.heap.len() {
            return Err(Error::Truncated {
                hdu: self.hdu,
                needed: end,
                available: self.heap.len(),
            });
        }
        Ok((&self.heap[offset..end], element))
    }

    /// First element of a fixed numeric column, as f64.
    pub(crate) fn scalar(&self, row: usize, col: usize) -> Result<f64, Error> {
        let cell = self.cell(row, col)?;
        let form = self.columns[col].form;
        Ok(match form.code {
            b'B' => cell[0] as f64,
            b'I' => i16::from_be_bytes([cell[0], cell[1]]) as f64,
            b'J' => i32::from_be_bytes(cell[0..4].try_into().expect("4 bytes")) as f64,
            b'K' => i64::from_be_bytes(cell[0..8].try_into().expect("8 bytes")) as f64,
            b'E' => f32::from_be_bytes(cell[0..4].try_into().expect("4 bytes")) as f64,
            b'D' => f64::from_be_bytes(cell[0..8].try_into().expect("8 bytes")),
            _ => {
                return Err(Error::Fits {
                    hdu: self.hdu,
                    reason: format!("column {} is not numeric", self.columns[col].name),
                })
            }
        })
    }

    /// First element of a fixed integer column, exactly.
    pub(crate) fn integer(&self, row: usize, col: usize) -> Result<i64, Error> {
        let cell = self.cell(row, col)?;
        Ok(match self.columns[col].form.code {
            b'B' => cell[0] as i64,
            b'I' => i16::from_be_bytes([cell[0], cell[1]]) as i64,
            b'J' => i32::from_be_bytes(cell[0..4].try_into().expect("4 bytes")) as i64,
            b'K' => i64::from_be_bytes(cell[0..8].try_into().expect("8 bytes")),
            _ => self.scalar(row, col)? as i64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    /// Two rows, one `P` (or `Q`) column of bytes, heap after the rows.
    fn table_bytes(q: bool, descriptors: &[(i64, i64)], heap: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        for &(n, off) in descriptors {
            if q {
                data.extend(n.to_be_bytes());
                data.extend(off.to_be_bytes());
            } else {
                data.extend((n as i32).to_be_bytes());
                data.extend((off as i32).to_be_bytes());
            }
        }
        data.extend_from_slice(heap);
        data
    }

    fn hdr(q: bool, rows: usize, heap: usize) -> BTreeMap<String, Value> {
        header(&[
            ("NAXIS1", Value::Int(if q { 16 } else { 8 })),
            ("NAXIS2", Value::Int(rows as i64)),
            ("PCOUNT", Value::Int(heap as i64)),
            ("TFIELDS", Value::Int(1)),
            ("TTYPE1", Value::String("COMPRESSED_DATA".into())),
            (
                "TFORM1",
                Value::String(if q { "1QB(4)" } else { "1PB(4)" }.into()),
            ),
        ])
    }

    #[test]
    fn tform_parsing() {
        assert_eq!(
            TForm::parse("1PB(390)"),
            Some(TForm {
                repeat: 1,
                code: b'P',
                element: Some(b'B')
            })
        );
        assert_eq!(
            TForm::parse("QI"),
            Some(TForm {
                repeat: 1,
                code: b'Q',
                element: Some(b'I')
            })
        );
        assert_eq!(TForm::parse("3D").unwrap().width(), Some(24));
        assert_eq!(TForm::parse("12X").unwrap().width(), Some(2));
        assert_eq!(TForm::parse("1P").map(|_| ()), None);
        assert_eq!(TForm::parse("2Z"), None);
    }

    #[test]
    fn descriptors_p_and_q_within_bounds() {
        for q in [false, true] {
            let heap = [1u8, 2, 3, 4, 5, 6];
            let data = table_bytes(q, &[(2, 0), (4, 2)], &heap);
            let table = Table::new(0, &hdr(q, 2, heap.len()), &data).unwrap();
            assert_eq!(table.array(0, 0).unwrap(), (&[1u8, 2][..], b'B'));
            assert_eq!(table.array(1, 0).unwrap().0, &[3u8, 4, 5, 6]);
        }
    }

    #[test]
    fn descriptors_out_of_bounds_are_errors() {
        for q in [false, true] {
            let heap = [1u8, 2, 3, 4];
            for bad in [
                (5, 0),
                (1, 4),
                (-1, 0),
                (2, -3),
                (i32::MAX as i64, i32::MAX as i64),
            ] {
                let data = table_bytes(q, &[bad, (1, 0)], &heap);
                let table = Table::new(0, &hdr(q, 2, heap.len()), &data).unwrap();
                assert!(table.array(0, 0).is_err(), "q={q} {bad:?}");
                assert!(table.array(1, 0).is_ok());
            }
        }
    }

    #[test]
    fn heap_larger_than_data_is_truncated() {
        let data = table_bytes(false, &[(1, 0)], &[9]);
        let err = Table::new(3, &hdr(false, 1, 10), &data).unwrap_err();
        assert!(matches!(err, Error::Truncated { hdu: 3, .. }), "{err}");
    }

    #[test]
    fn theap_moves_the_heap() {
        let mut data = table_bytes(false, &[(2, 0)], &[0, 0, 7, 8]);
        data.truncate(12);
        let mut h = hdr(false, 1, 4);
        h.insert("THEAP".into(), Value::Int(10));
        let table = Table::new(0, &h, &data).unwrap();
        assert_eq!(table.array(0, 0).unwrap().0, &[7u8, 8]);
    }
}
