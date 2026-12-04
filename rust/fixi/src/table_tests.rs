//! Tables (spec 5) on the fixtures in test/data/tables, whose contents are
//! known from test/data/scripts/make-table-fixtures.js.

use crate::table::{
    bin_events, select_rows, BinOptions, ColumnData, ColumnReadOptions, ColumnRef, SelectOptions,
    TableKind,
};
use crate::{Document, ParseOptions};

fn fixture(name: &str) -> Document {
    let path = format!(
        "{}/../../test/data/tables/{}",
        env!("CARGO_MANIFEST_DIR"),
        name
    );
    Document::from_bytes(std::fs::read(&path).unwrap(), &ParseOptions::default()).unwrap()
}

fn read(doc: &Document, col: &str, apply_scaling: bool) -> ColumnData {
    let t = doc.read_table(1).unwrap();
    t.column(
        ColumnRef::Name(col),
        0..t.nrows,
        &ColumnReadOptions { apply_scaling },
    )
    .unwrap()
}

#[test]
fn every_binary_column_type() {
    let doc = fixture("columns.fits");
    let t = doc.read_table(1).unwrap();
    assert_eq!(
        (t.kind, t.nrows, t.columns.len()),
        (TableKind::Binary, 30, 15)
    );
    let info = |n: &str| t.columns[t.find(ColumnRef::Name(n)).unwrap()].clone();
    assert_eq!(info("matrix").dims, Some(vec![3, 2]));
    assert_eq!(info("FLT").unit.as_deref(), Some("m/s"));
    assert!(info("VARJ").variable_length);
    assert_eq!(info("VARD").element, Some('D'));

    let ColumnData::Bool(v) = read(&doc, "FLAG", true) else {
        panic!()
    };
    assert_eq!(&v[..3], &[Some(true), Some(false), None]);
    let ColumnData::Bit(v) = read(&doc, "BITS", true) else {
        panic!()
    };
    assert_eq!(v.len(), 30 * 12);
    let first: u16 = 0xabc0 & 0xfff0;
    let bits: Vec<u8> = (0..12).map(|k| ((first >> (15 - k)) & 1) as u8).collect();
    assert_eq!(&v[..12], &bits[..]);
    let ColumnData::U8(v) = read(&doc, "BYTE", true) else {
        panic!()
    };
    assert_eq!(v[3], 27);
    // TZERO = 32768: unsigned, exact.
    let ColumnData::U16(v) = read(&doc, "USHORT", true) else {
        panic!()
    };
    assert_eq!(&v[..3], &[0, 2000, 4000]);
    let ColumnData::I16(raw) = read(&doc, "USHORT", false) else {
        panic!()
    };
    assert_eq!(raw[0], -32768);
    // TSCAL 0.5, TZERO 10, TNULL -999 -> NaN.
    let ColumnData::F64(v) = read(&doc, "SCALED", true) else {
        panic!()
    };
    assert!(v[0].is_nan() && v[7].is_nan());
    assert_eq!(v[1], 10.0 + 0.5 * (3.0 - 40.0));
    let ColumnData::I32(raw) = read(&doc, "SCALED", false) else {
        panic!()
    };
    assert_eq!(raw[0], -999);
    // 64-bit integers stay exact.
    let ColumnData::I64(v) = read(&doc, "BIG", true) else {
        panic!()
    };
    assert_eq!(v[1], 9007199254740993 + 1);
    assert_eq!(v[2], -2 * 123456789012);
    let ColumnData::F32(v) = read(&doc, "FLT", true) else {
        panic!()
    };
    assert!(v[4].is_nan());
    assert_eq!(v[3], 1.0);
    let ColumnData::F64(v) = read(&doc, "DBL", true) else {
        panic!()
    };
    assert_eq!(v[2], std::f64::consts::PI * 2.0 + 1e-12);
    let ColumnData::C32(v) = read(&doc, "CPX", true) else {
        panic!()
    };
    assert_eq!(v[6], (6.0, -3.0));
    let ColumnData::C64(v) = read(&doc, "DCPX", true) else {
        panic!()
    };
    assert_eq!(v[7], (1.0, -7e10));
    let ColumnData::Str(v) = read(&doc, "TEXT", true) else {
        panic!()
    };
    assert_eq!(&v[..4], &["ab", "cd e", "", "xyz!"]);
    // Repeat counts and TDIM: flattened row after row.
    let ColumnData::I32(v) = read(&doc, "TRIPLE", true) else {
        panic!()
    };
    assert_eq!(&v[3..6], &[10, 11, 12]);
    let ColumnData::F32(v) = read(&doc, "MATRIX", true) else {
        panic!()
    };
    assert_eq!(v.len(), 30 * 6);
    assert_eq!(v[6 * 2 + 5], 2.5);
    // Variable-length arrays, P and Q.
    let ColumnData::VarLen(rows) = read(&doc, "VARJ", true) else {
        panic!()
    };
    assert_eq!(rows[0], ColumnData::I32(vec![]));
    assert_eq!(rows[3], ColumnData::I32(vec![300, 301, 302]));
    assert_eq!(
        rows[11],
        ColumnData::I32(vec![1100, 1101, 1102, 1103, 1104])
    );
    let ColumnData::VarLen(rows) = read(&doc, "vard", true) else {
        panic!()
    };
    assert_eq!(rows[4], ColumnData::F64(vec![4.0, 4.25, 4.5, 4.75]));

    // Row ranges, cells, lookups.
    let part = t
        .column(ColumnRef::Index(3), 10..12, &ColumnReadOptions::default())
        .unwrap();
    assert_eq!(part, ColumnData::U8(vec![90, 99]));
    assert_eq!(
        t.cell(ColumnRef::Name("byte"), 2).unwrap(),
        ColumnData::U8(vec![18])
    );
    assert!(t
        .column(ColumnRef::Name("nope"), 0..1, &ColumnReadOptions::default())
        .is_err());
    assert!(t
        .column(ColumnRef::Index(1), 29..31, &ColumnReadOptions::default())
        .is_err());
}

#[test]
fn ascii_table() {
    let doc = fixture("ascii.fits");
    let t = doc.read_table(1).unwrap();
    assert_eq!((t.kind, t.nrows), (TableKind::Ascii, 20));
    let ColumnData::Str(v) = read(&doc, "NAME", true) else {
        panic!()
    };
    assert_eq!(&v[..5], &["alpha", "beta", "gamma", "", "delta eps"]);
    let ColumnData::F64(v) = read(&doc, "COUNT", true) else {
        panic!()
    };
    assert!(v[0].is_nan() && v[6].is_nan(), "TNULL '******'");
    assert_eq!(v[1], -23.0);
    let ColumnData::F64(v) = read(&doc, "RATE", true) else {
        panic!()
    };
    assert_eq!(v[2], 2.0 * 1.125 - 3.0);
    let ColumnData::F64(v) = read(&doc, "FLUX", true) else {
        panic!()
    };
    assert_eq!(v[2], 3e-13);
    let ColumnData::F64(v) = read(&doc, "MASS", true) else {
        panic!()
    };
    assert_eq!(v[3], 6.75e30);
}

#[test]
fn binning_picks_and_counts() {
    let doc = fixture("events.fits");
    let t = doc.read_table(1).unwrap();
    let all = bin_events(
        &t,
        &BinOptions {
            bin: 8.0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((all.nx, all.ny), (512, 512));
    assert_eq!(all.data.iter().map(|&v| v as i64).sum::<i64>(), 5000);
    assert_eq!(
        (
            t.columns[all.x].name.as_str(),
            t.columns[all.y].name.as_str()
        ),
        ("X", "Y")
    );
    let filtered = bin_events(
        &t,
        &BinOptions {
            bin: 8.0,
            filter: Some("PHA=100:200".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(filtered.data.iter().map(|&v| v as i64).sum::<i64>(), 1283);
    let err = bin_events(
        &t,
        &BinOptions {
            filter: Some("bogus > 1".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("unknown column 'bogus'"), "{err}");
    assert!(bin_events(
        &t,
        &BinOptions {
            bin: 0.0,
            ..Default::default()
        }
    )
    .is_err());
    assert!(bin_events(
        &t,
        &BinOptions {
            dims: (1e9, 1e9),
            ..Default::default()
        }
    )
    .is_err());
    // Images are not tables.
    assert!(doc.read_table(0).is_err());
}

#[test]
fn rows_selected_and_sorted() {
    let doc = fixture("events.fits");
    let t = doc.read_table(1).unwrap();
    let ColumnData::I32(pha) = read(&doc, "PHA", true) else {
        panic!()
    };
    let select = |filter: Option<&str>, sort: Option<&str>, descending: bool| {
        select_rows(
            &t,
            &SelectOptions {
                filter: filter.map(String::from),
                sort: sort.map(String::from),
                descending,
            },
        )
    };

    // Everything, in the table's order.
    let all = select(None, None, false).unwrap();
    assert_eq!(all, (0..5000u32).collect::<Vec<_>>());
    assert_eq!(select(Some("   "), None, false).unwrap().len(), 5000);

    // The filter: the rows the binning filter keeps, in order.
    let rows = select(Some("PHA=100:200 && FLAG"), None, false).unwrap();
    let expected: Vec<u32> = (0..5000u32)
        .filter(|&r| (100..=200).contains(&pha[r as usize]) && r % 5 == 0)
        .collect();
    assert_eq!(rows, expected);

    // Sorted on a number, both ways, ties in the table's order (stable).
    let up = select(None, Some("pha"), false).unwrap();
    assert!(up.windows(2).all(|w| {
        let (a, b) = (pha[w[0] as usize], pha[w[1] as usize]);
        a < b || (a == b && w[0] < w[1])
    }));
    let down = select(Some("PHA > 300"), Some("4"), true).unwrap();
    assert!(down.iter().all(|&r| pha[r as usize] > 300));
    assert!(down.windows(2).all(|w| {
        let (a, b) = (pha[w[0] as usize], pha[w[1] as usize]);
        a > b || (a == b && w[0] < w[1])
    }));

    // Sorted on strings: blanks last, whichever way.
    let ColumnData::Str(names) = read(&doc, "NAME", true) else {
        panic!()
    };
    for descending in [false, true] {
        let by_name = select(None, Some("NAME"), descending).unwrap();
        let sorted: Vec<&str> = by_name.iter().map(|&r| names[r as usize].as_str()).collect();
        let filled = sorted.iter().take_while(|s| !s.is_empty()).count();
        assert_eq!(filled, names.iter().filter(|s| !s.is_empty()).count());
        assert!(sorted[filled..].iter().all(|s| s.is_empty()));
        assert!(sorted[..filled].windows(2).all(|w| if descending { w[0] >= w[1] } else { w[0] <= w[1] }));
    }

    // 64-bit integers sort as numbers.
    let by_grade = select(None, Some("GRADE"), false).unwrap();
    assert_eq!(by_grade[0], 0);

    // Not sortable, unknown, broken: errors that say so.
    let err = select(None, Some("STATUS"), false).unwrap_err().to_string();
    assert!(err.contains("8 values per row"), "{err}");
    let err = select(None, Some("NOPE"), false).unwrap_err().to_string();
    assert!(err.contains("no column named NOPE"), "{err}");
    let err = select(Some("PHA >"), None, false).unwrap_err().to_string();
    assert!(!err.is_empty());
}
