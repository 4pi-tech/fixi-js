//! fixi against cfitsio (through the `fitsio` crate) on every FITS fixture:
//! HDU count, kinds, shapes, BITPIX, and every pixel of every image HDU,
//! NaN mask included. Needs libcfitsio: `cargo test -p fixi-crosscheck`.

use std::io::Read;
use std::path::{Path, PathBuf};

use fitsio::hdu::HduInfo;
use fitsio::FitsFile;
use fixi::{Compliance, Document, HduKind, ParseOptions, ReadOptions};

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data")
}

/// Every FITS fixture cfitsio can open directly (it inflates .gz itself).
/// bzip2 is skipped: cfitsio has no bzip2 reader.
fn fixtures() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in ["fits", "compressed"] {
        for entry in std::fs::read_dir(data_dir().join(dir)).expect("fixture dir") {
            let path = entry.expect("entry").path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.ends_with(".fits") || name.ends_with(".fts") || name.ends_with(".fits.gz") {
                out.push(path);
            }
        }
    }
    out.sort();
    assert!(out.len() >= 6, "fixtures missing: {out:?}");
    out
}

fn fixi_bytes(path: &Path) -> Vec<u8> {
    let raw = std::fs::read(path).expect("read fixture");
    if path.extension().and_then(|e| e.to_str()) == Some("gz") {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&raw[..])
            .read_to_end(&mut out)
            .expect("gunzip");
        out
    } else {
        raw
    }
}

/// Physical pixels of HDU `index` (0-based) as cfitsio reads them, with
/// undefined (BLANK) pixels as NaN.
fn cfitsio_pixels(file: &mut FitsFile, index: usize, count: usize) -> Vec<f64> {
    let mut out = vec![0f64; count];
    let mut status = 0;
    let mut hdutype = 0;
    let mut anynul = 0;
    // SAFETY: test-only FFI into cfitsio with a buffer of `count` doubles.
    unsafe {
        let raw = file.as_raw();
        fitsio::sys::ffmahd(raw, index as i32 + 1, &mut hdutype, &mut status);
        fitsio::sys::ffgpvd(
            raw,
            1,
            1,
            count as i64,
            f64::NAN,
            out.as_mut_ptr(),
            &mut anynul,
            &mut status,
        );
    }
    assert_eq!(
        status, 0,
        "cfitsio read of HDU {index} failed with status {status}"
    );
    out
}

#[test]
fn every_fixture_matches_cfitsio() {
    let mut images = 0;
    for path in fixtures() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let doc = Document::from_bytes(fixi_bytes(&path), &ParseOptions::new(Compliance::Compat))
            .unwrap_or_else(|e| panic!("{name}: fixi: {e}"));
        let mut file = FitsFile::open(&path).unwrap_or_else(|e| panic!("{name}: cfitsio: {e}"));
        let count = file.iter().count();
        assert_eq!(doc.hdus().len(), count, "{name}: HDU count");

        for hdu in doc.hdus() {
            let at = format!("{name} HDU {}", hdu.index);
            let theirs = file.hdu(hdu.index).unwrap_or_else(|e| panic!("{at}: {e}"));
            let bitpix: i64 = theirs
                .read_key(&mut file, "BITPIX")
                .unwrap_or_else(|e| panic!("{at}: {e}"));
            assert_eq!(hdu.bitpix, Some(bitpix as i32), "{at}: BITPIX");

            match (&theirs.info, hdu.kind) {
                (HduInfo::ImageInfo { shape, .. }, HduKind::Image) => {
                    // fitsio reports the shape slowest axis first.
                    let mut reversed = shape.clone();
                    reversed.reverse();
                    assert_eq!(reversed, hdu.shape, "{at}: shape");
                }
                (HduInfo::ImageInfo { shape, .. }, HduKind::Other) => {
                    assert!(
                        shape.iter().product::<usize>() == 0 || shape.is_empty(),
                        "{at}: data-less image"
                    );
                    continue;
                }
                (HduInfo::TableInfo { .. }, HduKind::BinTable | HduKind::AsciiTable) => continue,
                (info, kind) => panic!("{at}: cfitsio says {info:?}, fixi says {kind:?}"),
            }

            let image = doc
                .read_image(hdu.index, &ReadOptions::default())
                .unwrap_or_else(|e| panic!("{at}: {e}"));
            let reference = cfitsio_pixels(&mut file, hdu.index, image.data.len());
            // Both scale in f64 (BZERO + BSCALE * stored), fixi then rounds
            // to f32: the results must be bit-identical.
            for (i, (&ours, &ref64)) in image.data.iter().zip(reference.iter()).enumerate() {
                if ref64.is_nan() {
                    assert!(
                        ours.is_nan(),
                        "{at}: pixel {i}: cfitsio undefined, fixi {ours}"
                    );
                } else {
                    assert_eq!(ours.to_bits(), (ref64 as f32).to_bits(), "{at}: pixel {i}");
                }
            }
            let nan_ref = reference.iter().filter(|v| v.is_nan()).count();
            assert_eq!(image.nan_count, nan_ref, "{at}: NaN count");
            images += 1;
        }
    }
    assert!(images >= 5, "only {images} images compared");
    eprintln!("cfitsio cross-check: {images} image HDUs identical");
}
