//! Writing FITS (spec 8): round trips through the reader, checksums,
//! encodings and edge cases.

use crate::header::{Card, CardKind};
use crate::{
    Document, Error, FitsWriter, Header, OutputType, ParseOptions, PixelData, ReadOptions, Value, WriteImageOptions,
};

fn data_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data")
}

fn fixtures() -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if [".fits", ".fts", ".fz", ".xisf"].iter().any(|e| name.ends_with(e)) {
                    out.push(path);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&data_dir(), &mut out);
    out.sort();
    out
}

fn read_back(bytes: Vec<u8>) -> Document {
    let options = ParseOptions {
        verify_checksums: true,
        ..ParseOptions::default()
    };
    let doc = Document::from_bytes(bytes, &options).expect("written file parses in strict mode");
    assert!(doc.warnings().is_empty(), "{:?}", doc.warnings());
    doc
}

/// Keywords whose value the writer sets itself.
fn owned(key: &str) -> bool {
    matches!(
        key,
        "SIMPLE" | "XTENSION" | "BITPIX" | "NAXIS" | "EXTEND" | "PCOUNT" | "GCOUNT" | "BZERO" | "BSCALE" | "BLANK"
            | "CHECKSUM" | "DATASUM"
    ) || key.strip_prefix("NAXIS").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

#[test]
fn fixture_checksums_verify() {
    let mut checked = 0;
    for path in fixtures() {
        let bytes = std::fs::read(&path).unwrap();
        let doc = Document::from_bytes(bytes.clone(), &ParseOptions::default()).unwrap();
        let found: Vec<&str> = doc.verify_checksums().unwrap().iter().map(|w| w.code).collect();
        // This one had ZVAL2 patched by hand after fpack wrote its CHECKSUM
        // (test/data/README.md): DATASUM still holds, CHECKSUM does not.
        // arc001.fts's CHECKSUM is stale too (fitsverify agrees).
        let expected: &[&str] = if path.ends_with("int16.hcomp.s4.smooth.fits.fz") || path.ends_with("arc001.fts") {
            &["checksum_mismatch"]
        } else {
            &[]
        };
        assert_eq!(found, expected, "{}", path.display());
        checked += doc.hdus().iter().filter(|h| h.header.get("CHECKSUM").is_some()).count();
    }
    // fpack writes CHECKSUM / DATASUM on every HDU of the .fz fixtures.
    assert!(checked > 20, "{} HDUs with CHECKSUM", checked);

    // One flipped data byte breaks both.
    let path = data_dir().join("compressed/tiles/int16.rice.fits.fz");
    let mut bytes = std::fs::read(path).unwrap();
    let doc = Document::from_bytes(bytes.clone(), &ParseOptions::default()).unwrap();
    let at = doc.hdus()[1].data_offset + 10;
    bytes[at] ^= 0x40;
    let doc = Document::from_bytes(bytes, &ParseOptions::default()).unwrap();
    let codes: Vec<&str> = doc.verify_checksums().unwrap().iter().map(|w| w.code).collect();
    assert_eq!(codes, ["checksum_mismatch", "datasum_mismatch"]);
}

#[test]
fn every_image_fixture_round_trips() {
    let mut images = 0;
    for path in fixtures() {
        let doc = Document::from_bytes(std::fs::read(&path).unwrap(), &ParseOptions::default()).unwrap();
        for hdu in doc.hdus() {
            let Ok(image) = doc.read_image(hdu.index, &ReadOptions::output(OutputType::Native)) else {
                continue;
            };
            let what = format!("{} HDU {}", path.display(), hdu.index);
            let mut writer = FitsWriter::new();
            // Shape from the header's NAXISn; stored integers with their
            // BZERO / BSCALE / BLANK declared again.
            let options = WriteImageOptions {
                scaling: image.scaling.map(|s| (s.bzero, s.bscale)),
                blank: image.scaling.and_then(|s| s.blank),
                ..Default::default()
            };
            writer.add_image(&image.header, &image.data, &options).unwrap();
            assert!(writer.warnings().is_empty(), "{what}: {:?}", writer.warnings());
            let back = read_back(writer.finish().unwrap());
            let again = back.read_image(0, &ReadOptions::output(OutputType::Native)).unwrap();
            assert_eq!(again.shape, image.shape, "{what}");
            assert_eq!(back.hdus()[0].shape, hdu.shape, "{what}");
            // Bit-identical pixels (NaN included).
            match (&again.data, &image.data) {
                (PixelData::F32(a), PixelData::F32(b)) => {
                    assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()), "{what}")
                }
                (PixelData::F64(a), PixelData::F64(b)) => {
                    assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()), "{what}")
                }
                (a, b) => assert_eq!(a, b, "{what}"),
            }
            assert_eq!(again.scaling, image.scaling, "{what}");
            // Every other keyword keeps its value, in the same order.
            let kept: Vec<(&String, &Value)> = image.header.values().iter().filter(|(k, _)| !owned(k)).collect();
            for (k, v) in &kept {
                assert_eq!(again.header.get(k), Some(*v), "{what}: {k}");
            }
            let order = |h: &Header| -> Vec<String> {
                h.iter()
                    .filter(|c| c.kind != CardKind::End && !(c.has_value() && owned(&c.keyword)))
                    .map(|c| c.keyword.clone())
                    .collect()
            };
            if image.format == crate::Format::Fits {
                assert_eq!(order(&again.header), order(&image.header), "{what}: card order");
            }
            images += 1;
        }
    }
    assert!(images > 30, "{} images", images);
}

fn header(cards: Vec<Card>) -> Header {
    Header::from_cards(cards, Vec::new())
}

#[test]
fn empty_primary_and_three_extensions() {
    let mut writer = FitsWriter::new();
    let primary = header(vec![Card::new("TELESCOP", Value::String("ESO-VLT-U1".into()), None)]);
    writer.add_empty_primary(&primary).unwrap();
    let datasets = [
        PixelData::U8(vec![7]),
        PixelData::U16(vec![0, 1, 32767, 32768, 65535, 12]),
        PixelData::U64(vec![0, 1, u64::MAX, 1 << 63]),
    ];
    for (i, data) in datasets.iter().enumerate() {
        let h = header(vec![Card::new("EXTNAME", Value::String(format!("SCI{}", i + 1)), None)]);
        writer.add_image(&h, data, &WriteImageOptions::default()).unwrap();
    }
    assert!(writer.add_empty_primary(&Header::default()).is_err());
    let doc = read_back(writer.finish().unwrap());
    assert_eq!(doc.hdus().len(), 4);
    assert_eq!(doc.hdus()[0].naxis, Some(0));
    assert_eq!(doc.hdus()[0].header.get_str("TELESCOP"), Some("ESO-VLT-U1"));
    for (i, data) in datasets.iter().enumerate() {
        let hdu = &doc.hdus()[i + 1];
        assert_eq!(hdu.xtension.as_deref(), Some("IMAGE"));
        assert_eq!(hdu.extname.as_deref(), Some(format!("SCI{}", i + 1).as_str()));
        let image = doc.read_image(i + 1, &ReadOptions::output(OutputType::Native)).unwrap();
        assert_eq!(&image.data, data);
        assert_eq!(hdu.shape, vec![data.len()]);
    }
    assert_eq!(
        doc.hdus()[3].header.get("BZERO"),
        Some(&Value::BigInt("9223372036854775808".into()))
    );
    assert!(FitsWriter::new().finish().is_err());
}

#[test]
fn one_by_one_image_and_every_native_type() {
    let all = [
        PixelData::U8(vec![200]),
        PixelData::I8(vec![-100]),
        PixelData::I16(vec![-12345]),
        PixelData::U16(vec![54321]),
        PixelData::I32(vec![-123456789]),
        PixelData::U32(vec![4_000_000_000]),
        PixelData::I64(vec![i64::MIN]),
        PixelData::U64(vec![u64::MAX - 1]),
        PixelData::F32(vec![f32::NAN]),
        PixelData::F64(vec![-0.0]),
    ];
    for data in all {
        let mut writer = FitsWriter::new();
        let options = WriteImageOptions {
            shape: Some(vec![1, 1]),
            ..Default::default()
        };
        writer.add_image(&Header::default(), &data, &options).unwrap();
        let bytes = writer.finish().unwrap();
        assert_eq!(bytes.len(), 2 * 2880, "{}", data.dtype());
        let doc = read_back(bytes);
        let image = doc.read_image(0, &ReadOptions::output(OutputType::Native)).unwrap();
        assert_eq!(image.shape, vec![1, 1]);
        match (&image.data, &data) {
            (PixelData::F32(a), PixelData::F32(b)) => assert_eq!(a[0].to_bits(), b[0].to_bits()),
            (PixelData::F64(a), PixelData::F64(b)) => assert_eq!(a[0].to_bits(), b[0].to_bits()),
            (a, b) => assert_eq!(a, b),
        }
    }
}

#[test]
fn floats_to_integers_with_scaling_and_blank() {
    let data = PixelData::F64(vec![100.0, 100.5, f64::NAN, 16483.5, 99.75]);
    let options = WriteImageOptions {
        bitpix: Some(16),
        scaling: Some((100.0, 0.5)),
        blank: Some(-32768),
        ..Default::default()
    };
    let mut writer = FitsWriter::new();
    writer.add_image(&Header::default(), &data, &options).unwrap();
    let doc = read_back(writer.finish().unwrap());
    let h = &doc.hdus()[0].header;
    assert_eq!(
        (h.get("BZERO"), h.get("BSCALE"), h.get("BLANK")),
        (Some(&Value::Int(100)), Some(&Value::Float(0.5)), Some(&Value::Int(-32768)))
    );
    let image = doc.read_image(0, &ReadOptions::output(OutputType::F64)).unwrap();
    let PixelData::F64(v) = image.data else { panic!() };
    assert_eq!((v[0], v[1], v[3]), (100.0, 100.5, 16483.5));
    assert!(v[2].is_nan());
    // (99.75 - 100) / 0.5 = -0.5, rounded half away from zero to -1.
    assert_eq!(v[4], 99.5);
    assert_eq!(image.blank_count, 1);

    // NaN without BLANK, values out of range, BLANK on floats: errors.
    let nan = PixelData::F32(vec![1.0, f32::NAN]);
    let to_i16 = WriteImageOptions {
        bitpix: Some(16),
        ..Default::default()
    };
    let err = FitsWriter::new().add_image(&Header::default(), &nan, &to_i16).unwrap_err();
    assert!(matches!(err, Error::InvalidArgument(ref m) if m.contains("BLANK")), "{err}");
    let big = PixelData::F32(vec![40000.0]);
    assert!(FitsWriter::new().add_image(&Header::default(), &big, &to_i16).is_err());
    let float_blank = WriteImageOptions {
        blank: Some(0),
        ..Default::default()
    };
    assert!(FitsWriter::new().add_image(&Header::default(), &nan, &float_blank).is_err());
    let bad_shape = WriteImageOptions {
        shape: Some(vec![3]),
        ..Default::default()
    };
    assert!(FitsWriter::new().add_image(&Header::default(), &nan, &bad_shape).is_err());

    // NaN in float data is written as IEEE NaN.
    let mut writer = FitsWriter::new();
    writer.add_image(&Header::default(), &nan, &WriteImageOptions::default()).unwrap();
    let doc = read_back(writer.finish().unwrap());
    let image = doc.read_image(0, &ReadOptions::default()).unwrap();
    assert_eq!(image.nan_count, 1);
}

#[test]
fn long_strings_hierarch_and_replaced_keywords() {
    let long = "a long value: ".to_string() + &"0123456789".repeat(19) + " (it's 204 chars)";
    let mut h = header(vec![
        Card::new("BITPIX", Value::Int(-32), None),
        Card::new("NAXIS", Value::Int(2), None),
        Card::new("NAXIS1", Value::Int(10), None),
        Card::new("NAXIS2", Value::Int(10), None),
        Card::new("BZERO", Value::Int(32768), None),
        Card::new("LONGSTR", Value::String(long.clone()), Some("over CONTINUE cards")),
        Card::new("ESO DET CHIP NAME", Value::String("CCD-44".into()), Some("chip")),
        Card::commentary("HISTORY", "written by fixi"),
    ]);
    h.insert("OBSERVER", Value::String("Ana Ñúñez".into()));
    let mut writer = FitsWriter::new();
    let options = WriteImageOptions {
        shape: Some(vec![2, 2]),
        ..Default::default()
    };
    writer.add_image(&h, &PixelData::I16(vec![1, 2, 3, 4]), &options).unwrap();
    let codes: Vec<&str> = writer.warnings().iter().map(|w| w.code).collect();
    assert_eq!(codes, ["structural_keyword_replaced", "non_ascii_replaced"]);
    assert!(writer.warnings()[0].message.contains("BITPIX -32 -> 16"), "{:?}", writer.warnings());
    let doc = read_back(writer.finish().unwrap());
    let back = doc.header(0).unwrap();
    assert_eq!(back.get_str("LONGSTR"), Some(long.as_str()));
    assert!(back.get_all("LONGSTR").next().unwrap().raw.len() >= 3);
    assert_eq!(back.get_str("ESO DET CHIP NAME"), Some("CCD-44"));
    assert_eq!(back.get_all("ESO DET CHIP NAME").next().unwrap().kind, CardKind::Hierarch);
    assert_eq!(back.get_str("OBSERVER"), Some("Ana ???ez"));
    assert_eq!(back.get_i64("BITPIX"), Some(16));
    assert_eq!(back.get("BZERO"), None);
    assert_eq!(back.history().collect::<Vec<_>>(), ["written by fixi"]);
    // Mandatory keywords come first, in order.
    let first: Vec<&str> = back.iter().take(5).map(|c| c.keyword.as_str()).collect();
    assert_eq!(first, ["SIMPLE", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2"]);
}

#[test]
fn checksum_can_be_left_out() {
    let mut writer = FitsWriter::new();
    let options = WriteImageOptions {
        checksum: false,
        ..Default::default()
    };
    writer.add_image(&Header::default(), &PixelData::U8(vec![1, 2, 3]), &options).unwrap();
    let doc = read_back(writer.finish().unwrap());
    assert!(doc.hdus()[0].header.get("CHECKSUM").is_none());
    assert!(doc.hdus()[0].header.get("DATASUM").is_none());
}
