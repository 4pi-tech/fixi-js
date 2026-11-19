//! Tables (spec 5): every column of every table fixture against cfitsio's
//! own column readers (values, nulls, scaling, variable-length rows).

use std::os::raw::{c_char, c_int, c_long};

use fitsio::FitsFile;
use fixi::table::{ColumnData, ColumnReadOptions, ColumnRef};
use fixi::{Compliance, Document, ParseOptions};

fn path(name: &str) -> String {
    format!(
        "{}/../../test/data/tables/{}",
        env!("CARGO_MANIFEST_DIR"),
        name
    )
}

fn as_f64(data: &ColumnData) -> Vec<f64> {
    match data {
        ColumnData::Bit(v) | ColumnData::U8(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::I8(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::I16(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::U16(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::I32(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::U32(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::I64(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::U64(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::F32(v) => v.iter().map(|&x| x as f64).collect(),
        ColumnData::F64(v) => v.clone(),
        other => panic!("not numeric: {}", other.dtype()),
    }
}

fn same(a: &[f64], b: &[f64], what: &str) {
    close(a, b, 0, what)
}

/// Equal, or within `ulps` units in the last place.
fn close(a: &[f64], b: &[f64], ulps: i64, what: &str) {
    assert_eq!(a.len(), b.len(), "{what}: length");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let off = (x.to_bits() as i64 - y.to_bits() as i64).abs();
        assert!(
            (x.is_nan() && y.is_nan()) || off <= ulps,
            "{what}: value {i}: fixi {x}, cfitsio {y}"
        );
    }
}

#[test]
fn every_column_matches_cfitsio() {
    let mut compared = 0;
    for name in ["events.fits", "columns.fits", "ascii.fits"] {
        let doc = Document::from_bytes(
            std::fs::read(path(name)).unwrap(),
            &ParseOptions::new(Compliance::Strict),
        )
        .unwrap();
        let table = doc.read_table(1).unwrap();
        let mut file = FitsFile::open(path(name)).unwrap();
        // SAFETY: test-only FFI into cfitsio; every buffer is sized for the
        // values asked for.
        let raw = unsafe { file.as_raw() };
        let (mut status, mut hdutype, mut anynul) = (0 as c_int, 0, 0);
        unsafe { fitsio::sys::ffmahd(raw, 2, &mut hdutype, &mut status) };
        let n = table.nrows;
        for c in &table.columns {
            let what = format!("{name} {}", c.name);
            let colnum = c.index as c_int;
            let ours = table
                .column(
                    ColumnRef::Index(c.index),
                    0..n,
                    &ColumnReadOptions::default(),
                )
                .unwrap();
            let total = (n * c.repeat) as i64;
            match (c.code, &ours) {
                ('L', ColumnData::Bool(v)) => {
                    let mut out = vec![0 as c_char; total as usize];
                    unsafe {
                        fitsio::sys::ffgcvl(
                            raw,
                            colnum,
                            1,
                            1,
                            total,
                            2,
                            out.as_mut_ptr(),
                            &mut anynul,
                            &mut status,
                        )
                    };
                    let want: Vec<c_char> = v
                        .iter()
                        .map(|b| match b {
                            Some(true) => 1,
                            Some(false) => 0,
                            None => 2,
                        })
                        .collect();
                    assert_eq!(want, out, "{what}");
                }
                ('X', ColumnData::Bit(v)) => {
                    for row in 0..n {
                        let mut out = vec![0 as c_char; c.repeat];
                        unsafe {
                            fitsio::sys::ffgcx(
                                raw,
                                colnum,
                                row as i64 + 1,
                                1,
                                c.repeat as i64,
                                out.as_mut_ptr(),
                                &mut status,
                            )
                        };
                        let want: Vec<c_char> = v[row * c.repeat..(row + 1) * c.repeat]
                            .iter()
                            .map(|&b| b as c_char)
                            .collect();
                        assert_eq!(want, out, "{what} row {row}");
                    }
                }
                ('A', ColumnData::Str(v)) => {
                    for (row, ours) in v.iter().enumerate() {
                        let mut buf = vec![0 as c_char; c.width + 1];
                        let mut ptrs = [buf.as_mut_ptr()];
                        let mut nul = [0 as c_char];
                        unsafe {
                            fitsio::sys::ffgcvs(
                                raw,
                                colnum,
                                row as i64 + 1,
                                1,
                                1,
                                nul.as_mut_ptr(),
                                ptrs.as_mut_ptr(),
                                &mut anynul,
                                &mut status,
                            )
                        };
                        let theirs = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
                            .to_string_lossy()
                            .trim_end()
                            .to_string();
                        assert_eq!(ours, &theirs, "{what} row {row}");
                    }
                }
                ('C', ColumnData::C32(v)) => {
                    let mut out = vec![0f32; 2 * total as usize];
                    unsafe {
                        fitsio::sys::ffgcvc(
                            raw,
                            colnum,
                            1,
                            1,
                            total,
                            0.0,
                            out.as_mut_ptr(),
                            &mut anynul,
                            &mut status,
                        )
                    };
                    let want: Vec<f32> = v.iter().flat_map(|&(a, b)| [a, b]).collect();
                    assert_eq!(want, out, "{what}");
                }
                ('M', ColumnData::C64(v)) => {
                    let mut out = vec![0f64; 2 * total as usize];
                    unsafe {
                        fitsio::sys::ffgcvm(
                            raw,
                            colnum,
                            1,
                            1,
                            total,
                            0.0,
                            out.as_mut_ptr(),
                            &mut anynul,
                            &mut status,
                        )
                    };
                    let want: Vec<f64> = v.iter().flat_map(|&(a, b)| [a, b]).collect();
                    same(&want, &out, &what);
                }
                ('P' | 'Q', ColumnData::VarLen(rows)) => {
                    for (row, ours) in rows.iter().enumerate() {
                        let (mut length, mut addr) = (0 as c_long, 0 as c_long);
                        unsafe {
                            fitsio::sys::ffgdes(
                                raw,
                                colnum,
                                row as i64 + 1,
                                &mut length,
                                &mut addr,
                                &mut status,
                            )
                        };
                        assert_eq!(ours.len(), length as usize, "{what} row {row}: length");
                        if length > 0 {
                            let mut out = vec![0f64; length as usize];
                            unsafe {
                                fitsio::sys::ffgcvd(
                                    raw,
                                    colnum,
                                    row as i64 + 1,
                                    1,
                                    length,
                                    f64::NAN,
                                    out.as_mut_ptr(),
                                    &mut anynul,
                                    &mut status,
                                )
                            };
                            same(&as_f64(ours), &out, &format!("{what} row {row}"));
                        }
                    }
                }
                (_, numeric) => {
                    let mut out = vec![0f64; total as usize];
                    unsafe {
                        fitsio::sys::ffgcvd(
                            raw,
                            colnum,
                            1,
                            1,
                            total,
                            f64::NAN,
                            out.as_mut_ptr(),
                            &mut anynul,
                            &mut status,
                        )
                    };
                    // ASCII numbers: fixi parses the text correctly rounded;
                    // cfitsio scales by powers of ten and can land 1 ulp off
                    // ("1.5000E-13" -> 1.5000000000000002e-13).
                    let ulps = if table.kind == fixi::TableKind::Ascii {
                        1
                    } else {
                        0
                    };
                    close(&as_f64(numeric), &out, ulps, &what);
                }
            }
            assert_eq!(status, 0, "{what}: cfitsio status {status}");
            compared += 1;
        }
    }
    assert_eq!(compared, 10 + 15 + 5);
    eprintln!("cfitsio tables: {compared} columns identical");
}
