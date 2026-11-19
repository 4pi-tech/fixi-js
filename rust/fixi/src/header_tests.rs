//! The ordered header model (spec 4) on the fixtures in test/data.

use crate::header::CardKind;
use crate::{Document, OutputType, ParseOptions, PixelData, ReadOptions, Value};

fn data_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data")
}

/// Every uncompressed-on-disk FITS file under test/data.
fn fits_fixtures() -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.ends_with(".fits") || name.ends_with(".fts") || name.ends_with(".fz") {
                    out.push(path);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&data_dir(), &mut out);
    out.sort();
    assert!(out.len() > 30, "{} fixtures", out.len());
    out
}

#[test]
fn headers_round_trip_byte_for_byte() {
    let mut hdus = 0;
    for path in fits_fixtures() {
        let bytes = std::fs::read(&path).unwrap();
        let doc = Document::from_bytes(bytes.clone(), &ParseOptions::default())
            .unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
        for hdu in doc.hdus() {
            let blocks = hdu.header.to_blocks();
            let start = hdu.data_offset - blocks.len();
            assert!(
                bytes[start..hdu.data_offset] == blocks[..],
                "{} HDU {}: header blocks differ",
                path.display(),
                hdu.index
            );
            hdus += 1;
        }
    }
    assert!(hdus > 40, "{} HDUs", hdus);
}

#[test]
fn conventions_fixture() {
    let bytes = std::fs::read(data_dir().join("fits/header-conventions.fits")).unwrap();
    let doc = Document::from_bytes(bytes, &ParseOptions::default()).unwrap();
    assert!(doc.warnings().is_empty(), "{:?}", doc.warnings());
    let h = doc.header(0).unwrap();
    assert_eq!(h.get("BZERO"), Some(&Value::BigInt("9223372036854775808".into())));
    assert_eq!(
        h.get_str("LONGSTR"),
        Some(
            "This keyword value is longer than one card can hold, so it starts here, goes on with an \
             embedded quote: it's here and ends on the third card."
        )
    );
    let long = h.get_all("LONGSTR").next().unwrap();
    assert_eq!(long.raw.len(), 3);
    assert_eq!(long.comment.as_deref(), Some("comment of the last piece"));
    assert_eq!(h.get_str("OBJECT"), Some("O'Brien / field 7"));
    assert_eq!(h.get_str("EMPTY"), Some(""));
    assert_eq!(h.get("CPLX"), Some(&Value::Complex(1.5, -2.25)));
    assert_eq!(h.get("UNDEF"), None);
    assert_eq!(h.get_all("UNDEF").next().unwrap().value, Some(Value::Undefined));
    assert_eq!(h.get_f64("DEXP"), Some(1.25e-3));
    assert_eq!(h.get_i64("FREEINT"), Some(42));
    assert_eq!(h.get_str("ESO DET CHIP NAME"), Some("CCD-44"));
    assert_eq!(h.get_f64("ESO TEL AIRM START"), Some(1.234));
    assert_eq!(h.get_i64("ESO DET WIN1 BINX"), Some(2));
    assert_eq!(h.history().collect::<Vec<_>>(), ["first processing step", "second processing step"]);
    assert_eq!(h.comments().collect::<Vec<_>>(), ["a free comment"]);
    let kinds: Vec<CardKind> = h.iter().map(|c| c.kind).collect();
    assert_eq!(kinds.iter().filter(|k| **k == CardKind::Hierarch).count(), 3);
    assert_eq!(kinds.last(), Some(&CardKind::End));

    // BZERO beyond i64 still selects the unsigned 64-bit convention.
    let image = doc.read_image(0, &ReadOptions::output(OutputType::Native)).unwrap();
    assert_eq!(image.data, PixelData::U64(vec![0, 1, u64::MAX]));
    // And the float outputs add BZERO exactly, as cfitsio does.
    let image = doc.read_image(0, &ReadOptions::output(OutputType::F64)).unwrap();
    assert_eq!(image.data, PixelData::F64(vec![0.0, 1.0, u64::MAX as f64]));
    let image = doc.read_image(0, &ReadOptions::default()).unwrap();
    assert_eq!(image.data, PixelData::F32(vec![0.0, 1.0, u64::MAX as f32]));
}

#[test]
fn eso_fixture_hierarch_cards() {
    let bytes = std::fs::read(data_dir().join("fits/arc001.fts")).unwrap();
    let doc = Document::from_bytes(bytes, &ParseOptions::default()).unwrap();
    let h = doc.header(0).unwrap();
    let hierarch = h.iter().filter(|c| c.kind == CardKind::Hierarch).count();
    assert!(hierarch > 50, "{} HIERARCH cards", hierarch);
    assert_eq!(h.get_i64("ESO DET BITS"), Some(16));
    assert_eq!(h.get_str("ESO DET CHIP1 NAME"), Some("TK1024EB4"));
    // The flat map (JS9 header) has them too.
    assert_eq!(h.values().get("ESO DET CHIP1 NX"), Some(&Value::Int(1124)));
}

#[test]
fn compressed_image_header_is_the_image_header() {
    let bytes = std::fs::read(data_dir().join("compressed/tiles/int16.rice.fits.fz")).unwrap();
    let doc = Document::from_bytes(bytes, &ParseOptions::default()).unwrap();
    let h = doc.header(1).unwrap();
    assert_eq!(h.get_i64("BITPIX"), Some(16));
    // fpack packed a primary array: ZSIMPLE becomes SIMPLE.
    assert_eq!(h.get_bool("SIMPLE"), Some(true));
    assert!(h.get("ZCMPTYPE").is_none());
    assert_eq!(doc.hdus()[1].header.get_str("ZCMPTYPE"), Some("RICE_1"));
}
