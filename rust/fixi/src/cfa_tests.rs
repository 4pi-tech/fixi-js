//! Bayer frames through `Document::read_image` (spec 10): detection,
//! debayering, header and WCS, regions, XISF, refusals.

use crate::xisf::tests::{build_xisf, ImageSpec};
use crate::{CfaPattern, CfaSource, Debayer, Document, OutputType, ParseOptions, ReadOptions, Region};

/// An unsigned 16-bit FITS image (BZERO 32768) with extra header cards.
fn fits_u16(w: usize, h: usize, pixels: &[u16], extra: &[(&str, &str)]) -> Vec<u8> {
    let mut cards = vec![
        ("SIMPLE".to_string(), "T".to_string()),
        ("BITPIX".into(), "16".into()),
        ("NAXIS".into(), "2".into()),
        ("NAXIS1".into(), w.to_string()),
        ("NAXIS2".into(), h.to_string()),
        ("BZERO".into(), "32768".into()),
        ("BSCALE".into(), "1".into()),
    ];
    cards.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let mut header: String = cards.iter().map(|(k, v)| format!("{:<8}= {:>20}", k, v)).map(|c| format!("{:<80}", c)).collect();
    header.push_str(&format!("{:<80}", "END"));
    while header.len() % 2880 != 0 {
        header.push(' ');
    }
    let mut out = header.into_bytes();
    for &p in pixels {
        out.extend_from_slice(&((p as i32 - 32768) as i16).to_be_bytes());
    }
    while out.len() % 2880 != 0 {
        out.push(0);
    }
    out
}

/// R = 1000, G = 2000, B = 3000 behind `pattern`.
fn flat_mosaic(w: usize, h: usize, pattern: CfaPattern) -> Vec<u16> {
    let cell = pattern.cell();
    (0..w * h).map(|i| [1000, 2000, 3000][cell[(i % w % 2) + 2 * (i / w % 2)] as usize]).collect()
}

fn doc(bytes: Vec<u8>) -> Document {
    Document::from_bytes(bytes, &ParseOptions::default()).expect("parse")
}

fn planes(image: &crate::Image) -> [Vec<f32>; 3] {
    let data = image.data.as_f32().expect("f32");
    let n = data.len() / 3;
    std::array::from_fn(|c| data[c * n..(c + 1) * n].to_vec())
}

#[test]
fn raw_read_reports_the_cfa_and_keeps_the_mosaic() {
    let d = doc(fits_u16(4, 4, &flat_mosaic(4, 4, CfaPattern::Rggb), &[("BAYERPAT", "'RGGB    '"), ("ROWORDER", "'TOP-DOWN'")]));
    let image = d.read_image(0, &ReadOptions::default()).unwrap();
    let cfa = image.cfa.expect("cfa");
    assert_eq!((cfa.pattern, cfa.x_offset, cfa.y_offset, cfa.source), (CfaPattern::Rggb, 0, 0, CfaSource::Header));
    assert_eq!(cfa.row_order.as_deref(), Some("TOP-DOWN"));
    assert_eq!(image.shape, vec![4, 4]);
    assert_eq!(image.naxis, 2);
}

#[test]
fn bilinear_and_superpixel_recover_the_planes() {
    for p in [CfaPattern::Rggb, CfaPattern::Bggr, CfaPattern::Grbg, CfaPattern::Gbrg] {
        let bayerpat = format!("'{}'", p.as_str());
        let d = doc(fits_u16(6, 4, &flat_mosaic(6, 4, p), &[("BAYERPAT", &bayerpat)]));
        for (method, shape) in [(Debayer::Bilinear, vec![6, 4, 3]), (Debayer::Superpixel, vec![3, 2, 3])] {
            let image = d.read_image(0, &ReadOptions::default().with_debayer(method)).unwrap();
            assert_eq!(image.shape, shape, "{p} {method:?}");
            assert_eq!(image.naxis, 3);
            for (c, want) in planes(&image).iter().zip([1000.0, 2000.0, 3000.0]) {
                assert!(c.iter().all(|&v| v == want), "{p} {method:?}");
            }
            assert_eq!((image.min, image.max), (1000.0, 3000.0));
            let h = &image.header;
            assert_eq!(h.get_i64("NAXIS"), Some(3));
            assert_eq!(h.get_i64("NAXIS3"), Some(3));
            assert_eq!(h.get_str("CTYPE3"), Some("RGB"));
            assert_eq!(h.get_str("FIXI_CFA"), Some(p.as_str()));
            assert_eq!(h.get_str("FIXI_DEBAYER"), Some(method.as_str()));
            assert!(h.get("BAYERPAT").is_none());
        }
    }
}

#[test]
fn offsets_shift_the_pattern() {
    // Stored as GRBG, described as RGGB shifted by one column.
    let d = doc(fits_u16(4, 4, &flat_mosaic(4, 4, CfaPattern::Grbg), &[("BAYERPAT", "'RGGB'"), ("XBAYROFF", "1")]));
    let image = d.read_image(0, &ReadOptions::default().with_debayer(Debayer::Superpixel)).unwrap();
    assert_eq!(image.header.get_str("FIXI_CFA"), Some("GRBG"));
    assert_eq!(planes(&image)[0], vec![1000.0; 4]);
}

#[test]
fn an_override_replaces_the_header() {
    let d = doc(fits_u16(4, 4, &flat_mosaic(4, 4, CfaPattern::Bggr), &[("BAYERPAT", "'RGGB'")]));
    let options = ReadOptions::default().with_debayer(Debayer::Bilinear).with_cfa_pattern(CfaPattern::Bggr);
    let image = d.read_image(0, &options).unwrap();
    assert_eq!(image.cfa.as_ref().unwrap().source, CfaSource::Override);
    assert_eq!(planes(&image)[2], vec![3000.0; 16]);
}

#[test]
fn superpixel_rescales_the_wcs() {
    let d = doc(fits_u16(
        8,
        8,
        &flat_mosaic(8, 8, CfaPattern::Rggb),
        &[("BAYERPAT", "'RGGB'"), ("CRPIX1", "4.5"), ("CRPIX2", "2.0"), ("CDELT1", "-0.001"), ("CDELT2", "0.001")],
    ));
    let image = d.read_image(0, &ReadOptions::default().with_debayer(Debayer::Superpixel)).unwrap();
    let h = &image.header;
    // Original pixels 1 and 2 merge into binned pixel 1 (centre 1.5).
    assert_eq!(h.get_f64("CRPIX1"), Some(2.5));
    assert_eq!(h.get_f64("CRPIX2"), Some(1.25));
    assert_eq!(h.get_f64("CDELT1"), Some(-0.002));
    assert_eq!(h.get_f64("NAXIS1"), Some(4.0));
}

#[test]
fn a_region_keeps_the_pattern_aligned() {
    let d = doc(fits_u16(8, 6, &flat_mosaic(8, 6, CfaPattern::Rggb), &[("BAYERPAT", "'RGGB'")]));
    // Starts on a G pixel (odd column): bilinear must still find R where it is.
    let options = ReadOptions::default().with_debayer(Debayer::Bilinear).with_region(Region::new(vec![1, 1], vec![6, 5]));
    let image = d.read_image(0, &options).unwrap();
    assert_eq!(image.shape, vec![5, 4, 3]);
    for (c, want) in planes(&image).iter().zip([1000.0, 2000.0, 3000.0]) {
        assert!(c.iter().all(|&v| v == want));
    }
    // Superpixel rounds the box out to whole cells: [0, 6) x [0, 6) -> 3 x 3.
    let options = ReadOptions::default().with_debayer(Debayer::Superpixel).with_region(Region::new(vec![1, 1], vec![6, 5]));
    let image = d.read_image(0, &options).unwrap();
    assert_eq!(image.shape, vec![3, 3, 3]);
    assert_eq!(planes(&image)[2], vec![3000.0; 9]);
}

#[test]
fn f64_output_is_kept() {
    let d = doc(fits_u16(4, 4, &flat_mosaic(4, 4, CfaPattern::Rggb), &[("BAYERPAT", "'RGGB'")]));
    let image = d.read_image(0, &ReadOptions::output(OutputType::F64).with_debayer(Debayer::Bilinear)).unwrap();
    assert_eq!(image.data.dtype(), "float64");
}

#[test]
fn frames_without_cfa_are_left_alone() {
    let d = doc(fits_u16(4, 4, &[7; 16], &[]));
    let image = d.read_image(0, &ReadOptions::default().with_debayer(Debayer::Bilinear)).unwrap();
    assert!(image.cfa.is_none());
    assert_eq!(image.shape, vec![4, 4]);
    assert!(image.warnings.is_empty());
}

#[test]
fn unsupported_patterns_warn_and_read_raw() {
    let d = doc(fits_u16(4, 4, &[7; 16], &[("BAYERPAT", "'CYGM'")]));
    let image = d.read_image(0, &ReadOptions::default().with_debayer(Debayer::Bilinear)).unwrap();
    assert!(image.cfa.is_none());
    assert_eq!(image.shape, vec![4, 4]);
    assert_eq!(image.warnings.iter().map(|w| w.code).collect::<Vec<_>>(), vec!["cfa-unsupported"]);
}

#[test]
fn native_output_and_stride_are_refused() {
    let d = doc(fits_u16(4, 4, &flat_mosaic(4, 4, CfaPattern::Rggb), &[("BAYERPAT", "'RGGB'")]));
    assert!(d.read_image(0, &ReadOptions::output(OutputType::Native).with_debayer(Debayer::Bilinear)).is_err());
    assert!(d.read_image(0, &ReadOptions::default().with_debayer(Debayer::Bilinear).with_stride(vec![2, 2])).is_err());
}

fn xisf_u16(pattern_xml: &str, keywords: &[(&str, &str, &str)], geometry: &str, pixels: &[u16]) -> Document {
    let raw: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
    let mut spec = ImageSpec::gray(geometry, "UInt16", &raw);
    spec.inner_xml = pattern_xml;
    spec.fits_keywords = keywords;
    doc(build_xisf(&[spec]))
}

#[test]
fn xisf_color_filter_array_is_read() {
    let d = xisf_u16(r#"<ColorFilterArray pattern="BGGR" width="2" height="2"/>"#, &[], "4:4:1", &flat_mosaic(4, 4, CfaPattern::Bggr));
    let image = d.read_image(0, &ReadOptions::default().with_debayer(Debayer::Superpixel)).unwrap();
    let cfa = image.cfa.clone().unwrap();
    assert_eq!((cfa.pattern, cfa.source), (CfaPattern::Bggr, CfaSource::Xisf));
    assert_eq!(planes(&image)[0], vec![1000.0; 4]);
}

#[test]
fn xisf_falls_back_to_a_bayerpat_keyword() {
    let d = xisf_u16("", &[("BAYERPAT", "'GBRG'", "")], "4:4:1", &flat_mosaic(4, 4, CfaPattern::Gbrg));
    let image = d.read_image(0, &ReadOptions::default()).unwrap();
    assert_eq!(image.cfa.unwrap().source, CfaSource::Header);
}

#[test]
fn xisf_non_bayer_arrays_warn() {
    let d = xisf_u16(r#"<ColorFilterArray pattern="GRBGBRGBRGRBBGRGRBGRBGRGRBGBRGBRGRBBGRGRBGRBGRGRBGBRGB" width="6" height="6"/>"#, &[], "6:6:1", &[5; 36]);
    let image = d.read_image(0, &ReadOptions::default()).unwrap();
    assert!(image.cfa.is_none());
    assert_eq!(image.warnings[0].code, "cfa-unsupported");
}
